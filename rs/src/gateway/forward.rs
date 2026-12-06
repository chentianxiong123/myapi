//! gateway 转发（精确拆分）

//! forward（从 gateway.rs 精确拆分）
use super::*;

/// 记录一条失败请求（fatal/整流失败等错误路径都要记，方便排障）。
/// 失败请求没有 usage，token 字段留空；error 写错误原因 + 响应体前 200 字节。
/// 同步函数（内部 spawn 异步写，不阻塞调用方）——async 与同步闭包都能调。
#[allow(clippy::too_many_arguments)]
fn log_failed_request(
    root: &std::path::Path,
    selected: &SelectedChannel,
    requested_model: &str,
    app_type: Option<&str>,
    session_id: Option<&str>,
    is_stream: bool,
    dkey: Option<&str>,
    status: u16,
    ttft_ms: u64,
    latency_ms: u64,
    error: String,
) {
    let root = root.to_path_buf();
    let entry = crate::gateway_logs::LogEntry {
        model: selected.upstream_model.clone(),
        request_model: Some(requested_model.to_string()),
        app_type: app_type.map(|s| s.to_string()),
        session_id: session_id.map(|s| s.to_string()),
        is_stream,
        provider: selected.provider.name.clone(),
        channel: selected.channel.name.clone(),
        status,
        latency_ms,
        ttft_ms,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        downstream_key: dkey.map(|s| s.to_string()),
        error: Some(error),
    };
    tokio::spawn(async move { crate::gateway_logs::log_request(root, entry).await });
}

pub async fn forward_generic(
    root: &std::path::Path,
    health: &HealthMap,
    pins: &PinStore,
    rates: &RateStore,
    auth_header: Option<&str>,
    payload: serde_json::Value,
    upstream_path: &str,
    cache: &ResponseCacheStore,
    app_type: Option<&str>,
    downstream_headers: Option<&axum::http::HeaderMap>,
) -> axum::response::Response {
    forward_generic_with_protocol(
        root,
        health,
        pins,
        rates,
        auth_header,
        payload,
        upstream_path,
        cache,
        app_type,
        downstream_headers,
        super::protocol_path::ClientProtocol::Chat,
    )
    .await
}

/// 带客户端协议声明的通用转发（多路协议路径）。
///
/// `client_proto` 决定「客户端说的方言」；每个候选的上游方言由 `SelectedChannel.protocol`
/// 决定，两者在 `protocol_path::decide` 里合成路径：
/// - Native：两边同方言 → 原样发、原样收（零损耗）
/// - Direct：两边不同方言但有直接转换 → 转换后发，转回后收
///
/// 为什么要有这个：早期是“入口无条件转 chat”，代价是 Responses/Anthropic 独有语义被降级
/// （`previous_response_id`、内置工具、加密 reasoning、签名块）。转换开销实测可忽略
/// （占比 0.001%~0.01%），**真正的代价是语义损耗**——所以要按上游原生能力选路。
#[allow(clippy::too_many_arguments)]
pub async fn forward_generic_with_protocol(
    root: &std::path::Path,
    health: &HealthMap,
    pins: &PinStore,
    rates: &RateStore,
    auth_header: Option<&str>,
    payload: serde_json::Value,
    upstream_path: &str,
    cache: &ResponseCacheStore,
    app_type: Option<&str>,
    downstream_headers: Option<&axum::http::HeaderMap>,
    client_proto: super::protocol_path::ClientProtocol,
) -> axum::response::Response {
    super::debug_log::log_request(root, downstream_headers, &payload);
    let config = load_config(root);
    // 下游鉴权：校验 Bearer key（api_keys 配了才校验，空=内网不鉴权）。
    // 成功时返回设备名（多设备身份区分：Named→name，日志/统计按设备聚合）。
    let device_name = match validate_auth(&config.auth, auth_header) {
        Ok(n) => n,
        Err(e) => {
            return (
                axum::http::StatusCode::UNAUTHORIZED,
                axum::Json(
                    serde_json::json!({"error": {"message": e, "type": "authentication_error"}}),
                ),
            )
                .into_response();
        }
    };
    // 用量限额：配了 daily_token_budget → 查今日该 key 已用 token，超限返 429
    if let Some(budget) = config.auth.daily_token_budget {
        if budget > 0 {
            if let Some(dkey) = downstream_key(&config.auth, auth_header) {
                let used = crate::gateway_logs::today_tokens_for_key(root, &dkey).unwrap_or(0);
                if used >= budget {
                    return (
                        axum::http::StatusCode::TOO_MANY_REQUESTS,
                        axum::Json(serde_json::json!({"error": {
                            "message": format!("每日 token 预算已用尽（{used}/{budget}），明日重置", ),
                            "type": "budget_exceeded_error"
                        }})),
                    ).into_response();
                }
            }
        }
    }
    let requested_model = payload
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 剥离 [1M]/[1m] 后缀（Claude Code 内置的 1M 上下文标记，大小写不敏感）
    // 客户端发 model=auto[1M]，网关剥离后识别档位 auto（黑盒调度），真实模型名由网关选
    let requested_model = strip_1m_suffix(&requested_model);
    let granularity = config
        .sticky_cfg()
        .granularity
        .as_deref()
        .unwrap_or("session");
    let pin_key = session_key(&payload, auth_header, granularity);
    let dkey = downstream_key(&config.auth, auth_header); // 日志/记账/预算统一按密钥编号（#1 主密钥 / #2+ 分享）

    if let Some((route_name, route)) = model_route_for(&config, &requested_model) {
        // 响应缓存查询：非流式 + 启用缓存 → 命中直接返回
        if config.response_cache.enabled
            && !payload
                .get("stream")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            let ck = cache_key(&requested_model, &payload);
            if let Some(c) = cache_get(cache, &ck, config.response_cache.ttl_seconds).await {
                let mut r = axum::response::Response::builder().status(c.status);
                if let Some(ct) = c.content_type {
                    r = r.header("content-type", ct);
                }
                r = r.header("x-cache", "HIT");
                return r
                    .body(axum::body::Body::from(c.body))
                    .unwrap_or_else(|_| error_response(500, "缓存回放失败"));
            }
        }
        return forward_model_route(
            root,
            &config,
            health,
            pins,
            rates,
            cache,
            &requested_model,
            route_name,
            route,
            &payload,
            upstream_path,
            dkey.as_deref(),
            pin_key.as_deref(),
            app_type,
            downstream_headers,
            client_proto,
        )
        .await;
    }

    // 非链名：下游只能通过命名模型链使用模型。任何非链名（含上游模型名）不再直接转发，
    // 避免绕过链的健康路由/退化换模型/优先级边界。
    return (
        axum::http::StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({
            "error": {"message": format!("未知模型名 '{requested_model}'：下游只能使用命名模型链（model_routes）配置的链名"),
                      "type": "invalid_request_error"}
        })),
    ).into_response();
}
/// 命名模型链执行器：每个候选模型内部仍走现有通道选择/熔断，跨模型严格沿 Route Profile 继续。
async fn forward_model_route(
    root: &std::path::Path,
    config: &GatewayConfig,
    health: &HealthMap,
    pins: &PinStore,
    rates: &RateStore,
    cache: &ResponseCacheStore,
    public_model: &str,
    route_name: &str,
    route: &ModelRouteConfig,
    payload: &serde_json::Value,
    upstream_path: &str,
    dkey: Option<&str>,
    session_id: Option<&str>,
    app_type: Option<&str>,
    downstream_headers: Option<&axum::http::HeaderMap>,
    client_proto: super::protocol_path::ClientProtocol,
) -> axum::response::Response {
    // 测试台选了具体模型（非链名）→ 锁定单点测这一个，不 failover
    let lock = if *public_model != *route_name { Some(public_model) } else { None };
    let targets = model_route_targets(config, public_model, payload, health, lock)
        .await
        .unwrap_or_default();
    if targets.is_empty() {
        let required = detect_required_caps(payload);
        if !required.is_empty() {
            return (axum::http::StatusCode::CONFLICT, axum::Json(serde_json::json!({
                "error": {"type": "capability_unavailable", "message": format!("模型链 {} 无满足硬能力的模型（需要 {}）", route_name, required.join("/")), "required": required}
            }))).into_response();
        }
        return error_response(404, &format!("模型链 {} 没有可用节点", route_name));
    }
    let max_models = if route.max_attempts == 0 {
        targets.len()
    } else {
        route.max_attempts.min(targets.len())
    };
    let mut required = detect_required_caps(payload);
    for cap in &route.requirements.capabilities {
        if !required.iter().any(|item| item == cap) {
            required.push(cap.clone());
        }
    }
    let input_tokens = estimate_input_tokens(payload);
    // 黏性：同一 session 优先复用上次成功的通道，失败再 failover。
    let pinned_id = match (config.sticky_cfg().enabled, session_id) {
        (true, Some(k)) => pins.read().await.get(k).map(|e| e.channel_id.clone()),
        _ => None,
    };
    let mut degenerate_models = std::collections::HashSet::new();
    let mut last_error = String::new();
    let mut last_context = None;
    let mut attempts = 0usize;

    for target in targets.iter().take(max_models) {
        let candidates = ordered_candidates(
            config,
            &target.model,
            health,
            pinned_id.as_deref(),
            input_tokens,
            &required,
        );
        let mut model_attempts = 0usize;
        for (channel_index, candidate) in candidates
            .iter()
            .take(config.retry.max_retries.max(1))
            .enumerate()
        {
            if degenerate_models.contains(&candidate.upstream_model) {
                continue;
            }
            if let Some(rpm) = candidate.channel.rpm {
                if is_rate_limited(rates, &candidate.channel.id, rpm) {
                    continue;
                }
            }
            let policy = resolve_retry_policy(&config.retry, candidate.channel.retry.as_ref());
            attempts += 1;
            model_attempts += 1;
            match forward_one(
                root,
                config,
                health,
                candidate,
                public_model,
                payload,
                upstream_path,
                dkey,
                &policy,
                session_id,
                app_type,
                downstream_headers,
                client_proto,
            )
            .await
            {
                Ok(resp) => {
                    let succeeded = resp.status().is_success();
                    // 成功：更新黏性 pin 到这条通道（供同 session 后续复用）
                    if let Some(k) = session_id {
                        if config.sticky_cfg().enabled {
                            pins.write().await.insert(
                                k.to_string(),
                                PinEntry {
                                    channel_id: candidate.channel.id.clone(),
                                    pinned_at: now_secs(),
                                    last_used: now_ms(),
                                },
                            );
                        }
                    }
                    record_model_route_decision(
                        &candidate.upstream_model,
                        &candidate.channel.name,
                        format!(
                            "链路 {route_name} / {:?} / priority {} / 同模型通道候选 {}",
                            route.strategy,
                            target.priority,
                            channel_index + 1
                        ),
                        None,
                        succeeded,
                    );
                    // 响应缓存存储：非流式 + 启用缓存 → 存 body
                    if config.response_cache.enabled
                        && !payload
                            .get("stream")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    {
                        let (parts, body) = resp.into_parts();
                        let ct = parts
                            .headers
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .map(|s| s.to_string());
                        let bytes = http_body_util::BodyExt::collect(body)
                            .await
                            .map(|b| b.to_bytes().to_vec())
                            .unwrap_or_default();
                        let ck = cache_key(public_model, payload);
                        cache_put(
                            cache,
                            ck,
                            CachedResponse {
                                status: parts.status.as_u16(),
                                content_type: ct,
                                body: bytes.clone(),
                                cached_at: std::time::Instant::now(),
                            },
                            config.response_cache.max_entries,
                        )
                        .await;
                        let mut r =
                            axum::response::Response::from_parts(parts, axum::body::Body::empty());
                        *r.body_mut() = axum::body::Body::from(bytes);
                        return r;
                    }
                    return resp;
                }
                Err(error) => {
                    record_model_route_decision(
                        &candidate.upstream_model,
                        &candidate.channel.name,
                        format!(
                            "链路 {route_name} / {:?} / priority {} / 失败后继续",
                            route.strategy, target.priority
                        ),
                        None,
                        false,
                    );
                    if let Some(model) = error.degenerate_model() {
                        degenerate_models.insert(model.to_string());
                    }
                    if error.is_context() {
                        last_context = Some(error.message());
                        continue;
                    }
                    if !error.is_retryable() {
                        return error_response(error.status().unwrap_or(502), &error.message());
                    }
                    last_error = error.message();
                    if error.is_degenerate() {
                        continue;
                    }
                    if model_attempts < config.retry.max_retries.max(1) {
                        tokio::time::sleep(retry_delay(
                            &policy,
                            model_attempts.saturating_sub(1) as u32,
                            error.retry_after(),
                        ))
                        .await;
                    }
                }
            }
        }
    }
    if let Some(context) = last_context {
        return error_response(
            502,
            &format!("模型链所有可用节点都无法容纳上下文: {context}"),
        );
    }
    if !degenerate_models.is_empty() {
        return error_response(
            502,
            &format!(
                "模型链执行失败: {last_error}；已拒绝重复尝试退化模型 {}",
                degenerate_models.into_iter().collect::<Vec<_>>().join(", ")
            ),
        );
    }
    error_response(
        502,
        &format!(
            "模型链 {} 执行失败（尝试 {attempts} 次）: {last_error}",
            route_name
        ),
    )
}

pub(crate) async fn forward_one(
    root: &std::path::Path,
    config: &GatewayConfig,
    health: &HealthMap,
    selected: &SelectedChannel,
    requested_model: &str,
    payload: &serde_json::Value,
    upstream_path: &str,
    dkey: Option<&str>,
    policy: &RetryConfig,
    session_id: Option<&str>,
    app_type: Option<&str>,
    downstream_headers: Option<&axum::http::HeaderMap>,
    client_proto: super::protocol_path::ClientProtocol,
) -> Result<axum::response::Response, ForwardError> {
    forward_one_inner(root, config, health, selected, requested_model, payload, upstream_path, dkey, policy, session_id, app_type, downstream_headers, 0, client_proto).await
}

/// 整流重试上限（防死循环）；开关默认开。
const RECTIFY_MAX_RETRIES: usize = 2;

#[allow(clippy::too_many_arguments)]
async fn forward_one_inner(
    root: &std::path::Path,
    config: &GatewayConfig,
    health: &HealthMap,
    selected: &SelectedChannel,
    requested_model: &str,
    payload: &serde_json::Value,
    upstream_path: &str,
    dkey: Option<&str>,
    policy: &RetryConfig,
    session_id: Option<&str>,
    app_type: Option<&str>,
    downstream_headers: Option<&axum::http::HeaderMap>,
    rectify_depth: usize,
    client_proto: super::protocol_path::ClientProtocol,
) -> Result<axum::response::Response, ForwardError> {
    // 把请求里的模型名换成上游真实名
    let mut upstream_payload = payload.clone();
    if let Some(obj) = upstream_payload.as_object_mut() {
        obj.insert(
            "model".into(),
            serde_json::Value::String(selected.upstream_model.clone()),
        );
        // 历史轮媒体降级：上游模型不支持 vision → 历史轮的图换占位符（当前轮不动）
        if let Some(msgs) = obj.get_mut("messages").and_then(|v| v.as_array_mut()) {
            let supports_vision = upstream_caps_of(config, selected)
                .iter()
                .any(|c| c == "vision");
            if !supports_vision {
                strip_history_media(msgs, "vision");
            }
        }
    }
    // 输出上限 clamp（网关职责）：下游发多大都接受，按上游模型能力压下来。
    // dsh 默认 max_completion_tokens=128000，agnes/sensenova 上限 65536，不压就 400。
    super::usage::clamp_output_tokens(
        &mut upstream_payload,
        config.output_token_limits.get(&selected.upstream_model).copied(),
    );
    let is_stream = payload
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    // ===== 协议路径决策（多路：Native 直通 / Direct 直接转换 / ChatFallback 兜底） =====
    // 客户端方言由入口决定（client_proto），上游方言由候选通道的 protocol 字段决定。
    // 两边同方言 → 原样发原样收（零损耗）；不同方言 → 有直接转换实现就直转，没有才兜底转 chat。
    let upstream_proto = super::protocol_path::UpstreamProtocol::from_model_protocol(
        selected.protocol.as_deref(),
    );
    let decision = super::protocol_path::decide(client_proto, upstream_proto);
    let base = selected.provider.base_url.trim_end_matches('/');
    let plan = super::protocol_path_exec::plan_request(
        &decision,
        client_proto,
        upstream_proto,
        &upstream_payload,
        upstream_path,
        &selected.upstream_model,
        is_stream,
    );
    let plan = match plan {
        Ok(p) => p,
        Err(e) => {
            log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
                0, 0, 0, format!("协议转换失败: {}", e));
            return Err(ForwardError::Retryable {
                status: None,
                retry_after: None,
                msg: format!("协议转换失败: {}", e),
            });
        }
    };
    let url = if upstream_proto == super::protocol_path::UpstreamProtocol::Gemini {
        // Gemini 端点含模型名，且 base_url 可能已含 /v1beta → 用去重拼装
        crate::protocol::build_gemini_url(base, &plan.upstream_path)
    } else {
        format!("{}{}", base, plan.upstream_path)
    };
    let send_payload = plan.request_body;
    // 响应是否需要转回客户端方言（Native 时原样透传）
    let transform_response = plan.transform_response;
    let transform_stream = plan.transform_stream;
    // 上游方言（决定响应体解析与 usage 提取方式）
    let is_anthropic = upstream_proto == super::protocol_path::UpstreamProtocol::Anthropic;
    let is_responses_upstream = upstream_proto == super::protocol_path::UpstreamProtocol::Responses;

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(
            config.timeout_cfg().streaming_first_byte,
        ))
        .timeout(std::time::Duration::from_secs(
            config.timeout_cfg().non_streaming,
        ))
        .build()
        .map_err(|e| {
            log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
                0, 0, 0, format!("client 构造失败: {}", e));
            ForwardError::Retryable {
                status: None,
                retry_after: None,
                msg: format!("client 构造失败: {}", e),
            }
        })?;
    // 上游请求头管道（headers.rs）：认证 + 标准头 + 供应商固定改写头 + 透传特殊层。
    let mut req = crate::gateway::headers::apply_auth(
        client.post(&url),
        if is_anthropic {
            crate::gateway::headers::AuthStyle::Anthropic
        } else if upstream_proto == super::protocol_path::UpstreamProtocol::Gemini {
            crate::gateway::headers::AuthStyle::Gemini
        } else {
            crate::gateway::headers::AuthStyle::Bearer
        },
        &selected.api_key,
    );
    req = crate::gateway::headers::apply_fixed_headers(req, &selected.provider.headers);
    // 透传（特殊配置）：供应商规则 > 运行时全局兜底；默认关闭。skip 名单硬编码兜底。
    let global_rule = crate::runtime_settings::get(root, crate::runtime_settings::KEY_HEADER_PASSTHROUGH);
    let rule = selected.provider.header_passthrough.as_deref().or(global_rule.as_deref());
    req = crate::gateway::headers::apply_passthrough(
        req,
        downstream_headers.unwrap_or(&axum::http::HeaderMap::new()),
        rule,
    );

    let start = std::time::Instant::now();
    let cb = config.cb();
    let resp = match req.json(&send_payload).send().await {
        Ok(r) => r,
        Err(e) => {
            log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
                0, 0, 0, format!("上游请求失败: {}", e));
            record_outcome(health, &selected.channel.id, false, 0, cb, false, false).await;
            record_model_sample(
                health,
                &selected.channel.id,
                &selected.upstream_model,
                false,
                0,
                None,
                0,
            )
            .await;
            return Err(ForwardError::Retryable {
                status: None,
                retry_after: None,
                msg: format!("上游请求失败: {}", e),
            });
        }
    };
    let ttft = start.elapsed().as_millis() as u64;
    let status = resp.status();
    let ok = status.is_success();
    record_outcome(health, &selected.channel.id, ok, ttft, cb, false, false).await;

    // 错误分类：致命 4xx（鉴权/参数）直接透传；可重试状态码返 Err 触发 failover
    let code = status.as_u16();
    if !status.is_success() {
        // 失败路径：读 body 分类（move resp 后不再需要回传）
        let retry_after = parse_retry_after(&resp);
        let body_bytes = resp.bytes().await.unwrap_or_default().to_vec();
        // ===== 请求侧整流器：4xx 参数不兼容 → 改请求同通道重试，对下游无感 =====
        if (400..=499).contains(&code)
            && rectify_depth < RECTIFY_MAX_RETRIES
            && crate::runtime_settings::get_or(
                root,
                crate::runtime_settings::KEY_RECTIFIER_ENABLED,
                crate::runtime_settings::DEFAULT_RECTIFIER_ENABLED,
            ) == "true"
        {
            if let Some(action) = super::rectifier::detect(code, &body_bytes) {
                let mut rectified = payload.clone();
                if super::rectifier::apply(&mut rectified, &action) {
                    crate::gateway_logs::sys_log("info", "rectify", &format!(
                        "status={} action={} depth={} 同通道重试",
                        code, action.label(), rectify_depth + 1));
                    return Box::pin(forward_one_inner(
                        root, config, health, selected, requested_model, &rectified,
                        upstream_path, dkey, policy, session_id, app_type, downstream_headers,
                        rectify_depth + 1, client_proto,
                    )).await;
                }
            }
        }
        // context 不足检测（任何 fatal 判断前）：模型窗口装不下 → 可换更大窗口通道，豁免 max_retries
        if !policy.context_keywords.is_empty() {
            if let Some(kw) = hit_disable_keyword(&body_bytes, &policy.context_keywords) {
                crate::gateway_logs::log_request(
                    root.to_path_buf(),
                    crate::gateway_logs::LogEntry {
                        model: selected.upstream_model.clone(),
                        request_model: Some(requested_model.to_string()),
                        app_type: app_type.map(|s| s.to_string()),
                        session_id: session_id.map(|s| s.to_string()),
                        is_stream,
                        provider: selected.provider.name.clone(),
                        channel: selected.channel.name.clone(),
                        status: status.as_u16(),
                        latency_ms: start.elapsed().as_millis() as u64,
                        ttft_ms: ttft,
                        input_tokens: None,
                        output_tokens: None,
                        cache_read_tokens: None,
                        cache_creation_tokens: None,
                        downstream_key: dkey.map(|s| s.to_string()),
                        error: Some(format!(
                            "上下文不足 '{}'：{}",
                            kw,
                            String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(200)])
                        )),
                    },
                )
                .await;
                return Err(ForwardError::Context {
                    status: Some(code),
                    msg: format!("上下文不足：{}", kw),
                });
            }
        }
        if status.is_server_error() || matches!(code, 401 | 403 | 404 | 408 | 409 | 429) {
            record_model_sample(
                health,
                &selected.channel.id,
                &selected.upstream_model,
                false,
                ttft,
                None,
                start.elapsed().as_millis() as u64,
            )
            .await;
        }
        if status.is_server_error() && policy.is_fatal(code) {
            log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
                code, ttft, start.elapsed().as_millis() as u64,
                format!("上游错误（配置为致命）{}: {}", code, String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(200)])),
            );
            return Err(ForwardError::Fatal {
                status: Some(code),
                msg: format!("上游错误（配置为致命）{}", code),
            });
        }
        if status.is_client_error() && policy.is_fatal(code) {
            log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
                code, ttft, start.elapsed().as_millis() as u64,
                format!("上游客户端错误 {}: {}", code, String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(200)])),
            );
            return Err(ForwardError::Fatal {
                status: Some(code),
                msg: format!("上游客户端错误 {}", code),
            });
        }
        if status.is_server_error() || (status.is_client_error() && policy.is_retryable(code)) {
            // 关键词熔断：含欠费/封号等关键词 → 强制 open + Retryable 切通道
            if let Some(kw) = hit_disable_keyword(&body_bytes, &policy.disable_keywords) {
                record_outcome(health, &selected.channel.id, false, ttft, cb, false, true).await;
                crate::gateway_logs::log_request(
                    root.to_path_buf(),
                    crate::gateway_logs::LogEntry {
                        model: selected.upstream_model.clone(),
                        request_model: Some(requested_model.to_string()),
                        app_type: app_type.map(|s| s.to_string()),
                        session_id: session_id.map(|s| s.to_string()),
                        is_stream,
                        provider: selected.provider.name.clone(),
                        channel: selected.channel.name.clone(),
                        status: status.as_u16(),
                        latency_ms: start.elapsed().as_millis() as u64,
                        ttft_ms: ttft,
                        input_tokens: None,
                        output_tokens: None,
                        cache_read_tokens: None,
                        cache_creation_tokens: None,
                        downstream_key: dkey.map(|s| s.to_string()),
                        error: Some(format!(
                            "关键词熔断命中 '{}'：{}",
                            kw,
                            String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(200)])
                        )),
                    },
                )
                .await;
                return Err(ForwardError::Retryable {
                    status: Some(status.as_u16()),
                    retry_after: None,
                    msg: format!("关键词熔断：响应体命中 '{}'，切通道", kw),
                });
            }
            // 普通错误（无关键词）：记日志 + 早返回触发 failover
            crate::gateway_logs::log_request(
                root.to_path_buf(),
                crate::gateway_logs::LogEntry {
                    model: selected.upstream_model.clone(),
                    request_model: Some(requested_model.to_string()),
                    app_type: app_type.map(|s| s.to_string()),
                    session_id: session_id.map(|s| s.to_string()),
                    is_stream,
                    provider: selected.provider.name.clone(),
                    channel: selected.channel.name.clone(),
                    status: status.as_u16(),
                    latency_ms: start.elapsed().as_millis() as u64,
                    ttft_ms: ttft,
                    input_tokens: None,
                    output_tokens: None,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                    downstream_key: dkey.map(|s| s.to_string()),
                    error: Some(format!("HTTP {}", status.as_u16())),
                },
            )
            .await;
            return Err(ForwardError::Retryable {
                status: Some(status.as_u16()),
                retry_after,
                msg: format!("上游服务端错误 {}", status.as_u16()),
            });
        }
        log_failed_request(root, selected, requested_model, app_type, session_id, is_stream, dkey,
            code, ttft, start.elapsed().as_millis() as u64,
            format!("上游错误 {}: {}", code, String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(200)])),
        );
        return Err(ForwardError::Fatal {
            status: Some(code),
            msg: format!("上游错误 {}", code),
        });
    }

    // 回传（真流式：SSE 逐 chunk 透传；非流式回整包）
    let upstream_headers = resp.headers().clone();
    let is_sse = upstream_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("text/event-stream"))
        .unwrap_or(false)
        || is_stream;

    let mut out = axum::response::Response::builder().status(status);
    if let Some(ct) = upstream_headers.get("content-type") {
        out = out.header("content-type", ct);
    }
    // 透传上游关键 header
    for hk in [
        "x-request-id",
        "openai-organization",
        "ratelimit-remaining-requests",
    ] {
        if let Some(hv) = upstream_headers.get(hk) {
            out = out.header(hk, hv);
        }
    }

    if is_sse {
        // 真流式：逐 chunk 转发字节流，客户端实时收到每个 SSE event
        // 同时用 SseUsageTap 扫描 data: 行抓 usage token，流结束后补记完整日志
        use axum::body::Body;
        // 日志延到流结束：建 oneshot channel，tap 流完时把 usage 发给后台任务补记
        let (usage_tx, usage_rx) =
            tokio::sync::oneshot::channel::<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>();
        let stream = resp.bytes_stream();
        // ===== 流式路径分流（自洽的关键） =====
        //
        // 不能一律塞进 chat 中枢：那样会丢 Responses/Anthropic 的独有语义
        // （previous_response_id、加密 reasoning、签名块、output_item id）。
        // 分三条路：
        //
        // | 上游 | 客户端 | 实现 | 语义代价 |
        // |---|---|---|---|
        // | chat | chat | chat tap 链 | 无（网关能力全开） |
        // | chat | anthropic/responses | chat tap 链 + 目标方言转换 | 丢非 chat 独有语义 |
        // | anthropic/responses | chat | 先转 chat + chat tap 链 | 同上 |
        // | anthropic | responses（直连） | 专用直转状态机 | 只丢跨协议部分 |
        // | anthropic | anthropic（Native） | 透传 | **零损耗** |
        // | responses | responses（Native） | 透传 | **零损耗** |
        //
        // 直连/透传路径只过“方言无关”的 tap（usage 抓取 + 模型健康结算），
        // 不走 chat 专用的 tap（思维链归一 / 工具整流 / 退化预读）——
        // 那些 tap 认的是 chat 的 `choices[].delta` 结构，在原生流上认不出，
        // 硬跑只会静默失效（比不跑更危险：以为退化检测还在）。
        let use_direct = matches!(
            (upstream_proto, client_proto),
            (super::protocol_path::UpstreamProtocol::Anthropic, super::protocol_path::ClientProtocol::Responses)
                | (super::protocol_path::UpstreamProtocol::Responses, super::protocol_path::ClientProtocol::Anthropic)
        );
        // 原生方言流（客户端方言 == 上游方言）：池里放原始字节即零损耗，
        // 不需要单独一条透传路径。见 docs/删除记录.md
        let native_dialect = matches!(
            (upstream_proto, client_proto),
            (super::protocol_path::UpstreamProtocol::Anthropic, super::protocol_path::ClientProtocol::Anthropic)
                | (super::protocol_path::UpstreamProtocol::Responses, super::protocol_path::ClientProtocol::Responses)
        );

        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if use_direct {
            // 直连：上游方言 ↔ 客户端方言，用专用状态机（保住协议独有语义）
            // usage 在**上游方言**上抓（转之前最准）
            let raw = Box::pin(crate::gateway::forward::DialectUsageTap::new(
                stream,
                usage_tx,
            ));
            match (upstream_proto, client_proto) {
                (
                    super::protocol_path::UpstreamProtocol::Anthropic,
                    super::protocol_path::ClientProtocol::Responses,
                ) => Box::pin(crate::gateway::forward::NamedEventTap::new(
                    raw,
                    Box::new(crate::gateway::forward::AnthropicToResponsesAdapter(
                        crate::protocol_stream::AnthropicToResponsesState::new(),
                    )),
                )),
                _ => Box::pin(crate::gateway::forward::NamedEventTap::new(
                    raw,
                    Box::new(crate::gateway::forward::ResponsesToAnthropicAdapter(
                        crate::protocol_stream::ResponsesToAnthropicState::new(),
                    )),
                )),
            }
        } else if is_anthropic {
            Box::pin(crate::protocol_stream::AnthropicUpstreamTap::new(
                stream, usage_tx,
            ))
        } else if is_responses_upstream && transform_stream {
            // 上游 Responses + 客户端不是 Responses → 转 chat 给中枢
            Box::pin(crate::gateway::forward::stream::ResponsesUpstreamTap::new(
                stream, usage_tx,
            ))
        } else if is_responses_upstream {
            // Native Responses：原样透传（零损耗）+ 方言无关 usage 抓取
            Box::pin(crate::gateway::forward::DialectUsageTap::new(stream, usage_tx))
        } else if upstream_proto == super::protocol_path::UpstreamProtocol::Gemini {
            // Gemini 上游 → chat SSE（之后走 chat 中枢 tap 链 + ClientDialectTap）
            Box::pin(crate::gateway::forward::stream::GeminiUpstreamTap::new(
                stream, usage_tx,
            ))
        } else {
            Box::pin(SseUsageTap {
                inner: Box::pin(stream),
                buf: Vec::new(),
                usage: (None, None, None, None),
                usage_tx: Some(usage_tx),
            })
        };
        // 思维链字段归一化（默认常开）：上游方言 reasoning → 标准 reasoning_content
        // 不做的话 sensenova 的思维链会被静默丢掉（下游只认 reasoning_content）
        //
        // 注意：**只在 chat 中枢路径跑**。它认的是 chat 的 `choices[].delta` 结构，
        // 在原生 anthropic/responses 流上认不出（硬跑不报错，只是静默失效）。
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if use_direct || native_dialect {
            // 原生方言流跳过：它认 chat 的 choices[].delta，
            // 在原生 anthropic/responses 流上认不出（静默失效比不跑更危险）
            tap
        } else {
            Box::pin(ReasoningNormalizeTap { inner: tap, buf: Vec::new() })
        };
        // 可选：工具身份整流（默认关；修不了且 reject 时流以 error 事件结束）
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = (if use_direct || native_dialect || !config.sanitize.active() {
            tap
        } else {
            Box::pin(SanitizeTap {
                inner: tap,
                cfg: config.sanitize.clone(),
                buf: Vec::new(),
                response_id: String::new(),
                failed: false,
            })
        });
        // 可选：思维链退化预读裁决（默认关）。
        // 退化 → forward_one 返回 Err(Retryable) → 外层 failover 换通道/换模型重试。
        // 关键：预读阶段一个字节都不发客户端，退化时客户端完全无感。
        //
        // **只在 chat 中枢路径跑**：退化检测认的是 chat 的 `choices[].delta.reasoning_content`，
        // 在原生 anthropic/responses 流上认不出 → 跑也是白跑（而且会“静默失效”，
        // 比明确不跑更危险：以为退化自动换模型还在保护）。
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = (if use_direct
            || native_dialect
            || !config.repetition.active()
            || config.repetition.probe_tokens == 0
        {
            tap
        } else {
            let probe =
                crate::gateway::forward::probe::probe_reasoning(tap, &config.repetition).await;
            match probe.verdict {
                crate::protocol_stream::ProbeVerdict::Degenerate { reason, chars } => {
                    // 丢弃整个响应 → 触发 failover；外层记录退化模型并跳过它的所有通道。
                    let msg = format!("思维链退化（{}，{} 字符）", reason, chars);
                    crate::gateway_logs::sys_log("info", "model-failover", &msg);
                    crate::gateway_logs::log_request(
                        root.to_path_buf(),
                        crate::gateway_logs::LogEntry {
                            model: selected.upstream_model.clone(),
                            request_model: Some(requested_model.to_string()),
                            app_type: app_type.map(|s| s.to_string()),
                            session_id: session_id.map(|s| s.to_string()),
                            is_stream,
                            provider: selected.provider.name.clone(),
                            channel: selected.channel.name.clone(),
                            status: 502,
                            latency_ms: start.elapsed().as_millis() as u64,
                            ttft_ms: ttft,
                            input_tokens: None,
                            output_tokens: None,
                            cache_read_tokens: None,
                            cache_creation_tokens: None,
                            downstream_key: dkey.map(|s| s.to_string()),
                            error: Some(msg.clone()),
                        },
                    )
                    .await;
                    // 退化响应被丢弃，按模型级最终失败记录；不改变通道级网络熔断语义。
                    record_model_degenerate(health, &selected.channel.id, &selected.upstream_model)
                        .await;
                    return Err(ForwardError::Degenerate {
                        upstream_model: selected.upstream_model.clone(),
                        reason,
                        chars,
                    });
                }
                crate::protocol_stream::ProbeVerdict::Pass => {
                    let prefix = probe.prefix;
                    let rest = probe.rest;
                    Box::pin(crate::gateway::forward::probe::PrefixedStream {
                        prefix: Some(prefix),
                        rest,
                    })
                }
            }
        });
        // 不对 SSE data 的 model 字段做别名回显（下游只用链名，链名即真实回显）。
        // 模型运行健康只在流被完整消费后结算，客户端中止流则不产生样本。
        let (model_outcome_tx, model_outcome_rx) = tokio::sync::oneshot::channel();
        let tap = Box::pin(ModelOutcomeTap {
            inner: tap,
            outcome: Some(model_outcome_tx),
            failed: false,
            tail: Vec::new(),
        });
        // ===== 多路协议路径第二段：chat SSE → 客户端方言 SSE =====
        // 上游响应先过 chat 内核 tap 链（usage/思维链归一/工具整流/退化预读），
        // 最后一段转成客户端要的方言（Anthropic 或 Responses）。
        // 直连路径（use_direct）不走这里——它们的流已经是客户端方言，
        // 且经过 chat 中枢会丢协议独有语义（密文 / item id / previous_response_id）。
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if transform_stream && !use_direct {
            match crate::gateway::forward::client_dialect_transformer(client_proto) {
                Some(state) => Box::pin(crate::gateway::forward::ClientDialectTap::new(tap, state)),
                None => tap,
            }
        } else {
            tap
        };
        // 模型健康与日志合并到一个协调任务：流结束后拿到 ok + usage，再一并记录（含输出 token → 评分输出速度）。
        let model_health = health.clone();
        let model_channel = selected.channel.id.clone();
        let model_name = selected.upstream_model.clone();
        // 后台任务：等流结束后拿 usage token，补一条带 token 的完整日志；同时用 out_tok/延迟结算模型健康样本。
        let log_root = root.to_path_buf();
        // 日志记真实上游模型名（不记别名）
        let log_model = selected.upstream_model.clone();
        let log_provider = selected.provider.name.clone();
        let log_channel = selected.channel.name.clone();
        let log_status = status.as_u16();
        let log_latency = start.elapsed().as_millis() as u64;
        let log_error = if ok {
            None
        } else {
            Some(format!("HTTP {}", status.as_u16()))
        };
        let log_dkey = dkey.map(|s| s.to_string()); // spawn 要 'static，先把借用的 dkey 转 owned
        let log_request_model = requested_model.to_string(); // 同上：别名转 owned 供 spawn 用
        let log_session_id = session_id.map(|s| s.to_string()); // 同上：会话标识转 owned
        let log_app_type = app_type.map(|s| s.to_string()); // 同上：客户端类型转 owned
        let log_is_stream = is_stream; // Copy
        tokio::spawn(async move {
            // 等流结束（tap drop / 发送端关闭时 rx 得 Err）
            let stream_ok = model_outcome_rx.await.unwrap_or(false);
            let (in_tok, out_tok, cache_read, cache_creation) =
                usage_rx.await.unwrap_or((None, None, None, None));
            // 结算模型健康样本：用真实结果 + 输出 token + 全链路延迟（输出速度评分用）
            record_model_sample(
                &model_health,
                &model_channel,
                &model_name,
                stream_ok,
                ttft,
                out_tok,
                log_latency,
            )
            .await;
            crate::gateway_logs::log_request(
                log_root,
                crate::gateway_logs::LogEntry {
                    model: log_model,
                    request_model: Some(log_request_model),
                    app_type: log_app_type,
                    session_id: log_session_id,
                    is_stream: log_is_stream,
                    provider: log_provider,
                    channel: log_channel,
                    status: log_status,
                    latency_ms: log_latency,
                    ttft_ms: ttft,
                    input_tokens: in_tok,
                    output_tokens: out_tok,
                    cache_read_tokens: cache_read,
                    cache_creation_tokens: cache_creation,
                    downstream_key: log_dkey,
                    error: log_error,
                },
            )
            .await;
        });
        // ===== 首包缓冲（Stream Priming）：端到端可控流的第一步 =====
        // 缓冲到首个语义 chunk 再放行：首包前上游挂了 → 还没写给客户端 →
        // 返回 Err → 外层 failover 换通道 → 下游无感。
        // 完整形态（中途换模型续写）见 buffer_pool.rs + pump.rs。
        let primed = crate::gateway::forward::priming_tap::StreamPrimingTap::new(
            tap,
            std::time::Duration::from_secs(config.timeout_cfg().streaming_first_byte),
        );
        // L3 静默收场：上游流断了 → 补结束符（下游永远看不到错误）
        let terminal = crate::gateway::forward::terminal_tap::TerminalTap::new(
            Box::pin(primed),
            client_proto,
        );
        let body = Body::from_stream(terminal);
        out.body(body).map_err(|e| ForwardError::Retryable {
            status: None,
            retry_after: None,
            msg: format!("流式回传失败: {}", e),
        })
    } else {
        // 非流式：整包 + 解析 usage token 入日志
        // （关键词熔断已在前面 5xx/可重试早返回块统一处理，这里只处理成功/非重试响应）
        let raw_bytes = resp.bytes().await.unwrap_or_default().to_vec();
        // ===== 响应侧协议路径 =====
        // Native：原样透传（零损耗）
        // Direct：上游方言 → 客户端方言
        //
        // usage 从**原始上游 body** 提取（不是转换后的）——各方言 usage 字段名不同
        // （OpenAI prompt_tokens / Anthropic input_tokens / Responses input_tokens），
        // 从原始 body 提取才准。
        let (in_tok, out_tok, cache_read, cache_creation) = parse_usage(&raw_bytes);
        let body_bytes: Vec<u8> = if transform_response {
            // 上游方言 → 客户端方言
            let converted = serde_json::from_slice::<serde_json::Value>(&raw_bytes)
                .ok()
                .and_then(|v| {
                    super::protocol_path_exec::convert_response(
                        upstream_proto,
                        client_proto,
                        &v,
                        &selected.upstream_model,
                    )
                    .ok()
                })
                .and_then(|c| serde_json::to_vec(&c).ok());
            match converted {
                Some(bytes) => bytes,
                None => raw_bytes,
            }
        } else if is_anthropic || is_responses_upstream {
            // Native 但上游是 anthropic/responses：内部统一成 chat 供下游（旧的 chat 内核约定）。
            // 注意：只在客户端也是 chat 时才走这里（客户端 anthropic/responses 走上面的 transform 分支）。
            let converted = serde_json::from_slice::<serde_json::Value>(&raw_bytes)
                .ok()
                .and_then(|v| {
                    super::protocol_path_exec::convert_response(
                        upstream_proto,
                        client_proto,
                        &v,
                        &selected.upstream_model,
                    )
                    .ok()
                })
                .and_then(|c| serde_json::to_vec(&c).ok());
            match converted {
                Some(bytes) => bytes,
                None => raw_bytes,
            }
        } else {
            // 思维链字段归一化：上游方言 reasoning → 标准 reasoning_content
            // （sensenova 用 reasoning，下游只认 reasoning_content，不转就静默丢思维链）
            match serde_json::from_slice::<serde_json::Value>(&raw_bytes) {
                Ok(mut v) => {
                    if crate::protocol::normalize_reasoning_fields(&mut v) {
                        serde_json::to_vec(&v).unwrap_or(raw_bytes)
                    } else {
                        raw_bytes
                    }
                }
                Err(_) => raw_bytes,
            }
        };
        // 坏数据容错：非流式 2xx 响应 body 应按 API 契约是 JSON（以 {/[ 开头）。
        // 解析失败 → 不透传坏数据给客户端，记失败并触发 failover（全废 502）。
        let looks_json = body_bytes
            .iter()
            .copied()
            .skip_while(|b| b.is_ascii_whitespace())
            .next()
            .map(|b| b == b'{' || b == b'[')
            .unwrap_or(false);
        if looks_json && serde_json::from_slice::<serde_json::Value>(&body_bytes).is_err() {
            crate::gateway_logs::log_request(
                root.to_path_buf(),
                crate::gateway_logs::LogEntry {
                    model: selected.upstream_model.clone(),
                    request_model: Some(requested_model.to_string()),
                    app_type: app_type.map(|s| s.to_string()),
                    session_id: session_id.map(|s| s.to_string()),
                    is_stream,
                    provider: selected.provider.name.clone(),
                    channel: selected.channel.name.clone(),
                    status: status.as_u16(),
                    latency_ms: start.elapsed().as_millis() as u64,
                    ttft_ms: ttft,
                    input_tokens: None,
                    output_tokens: None,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                    downstream_key: dkey.map(|s| s.to_string()),
                    error: Some("上游返回非法 JSON".to_string()),
                },
            )
            .await;
            record_model_sample(
                health,
                &selected.channel.id,
                &selected.upstream_model,
                false,
                ttft,
                None,
                start.elapsed().as_millis() as u64,
            )
            .await;
            return Err(ForwardError::Retryable {
                status: Some(502),
                retry_after: None,
                msg: "上游返回非法 JSON".to_string(),
            });
        }
        // 非流式不对响应 model 字段做别名回显（下游只用链名，链名即真实回显）。
        let body_bytes = { body_bytes };
        record_model_sample(
            health,
            &selected.channel.id,
            &selected.upstream_model,
            true,
            ttft,
            out_tok,
            start.elapsed().as_millis() as u64,
        )
        .await;
        crate::gateway_logs::log_request(
            root.to_path_buf(),
            crate::gateway_logs::LogEntry {
                // 记真实上游模型名（非别名）
                model: selected.upstream_model.clone(),
                request_model: Some(requested_model.to_string()),
                app_type: app_type.map(|s| s.to_string()),
                session_id: session_id.map(|s| s.to_string()),
                is_stream,
                provider: selected.provider.name.clone(),
                channel: selected.channel.name.clone(),
                status: status.as_u16(),
                latency_ms: start.elapsed().as_millis() as u64,
                ttft_ms: ttft,
                input_tokens: in_tok,
                output_tokens: out_tok,
                cache_read_tokens: cache_read,
                cache_creation_tokens: cache_creation,
                downstream_key: dkey.map(|s| s.to_string()),
                error: if ok {
                    None
                } else {
                    Some(format!("HTTP {}", status.as_u16()))
                },
            },
        )
        .await;
        out.body(axum::body::Body::from(body_bytes))
            .map_err(|e| ForwardError::Retryable {
                status: None,
                retry_after: None,
                msg: format!("回传失败: {}", e),
            })
    }
}

mod endpoints;
mod client_dialect_tap;
pub(crate) mod buffer_pool;
pub(crate) mod priming_tap;
pub(crate) mod terminal_tap;
pub(crate) mod continuation_tap;
pub(crate) mod pump;
pub(crate) use client_dialect_tap::*;
mod dialect_usage_tap;
pub(crate) use dialect_usage_tap::*;
mod named_event_tap;
pub(crate) use named_event_tap::*;
mod probe;
mod retry;
mod stream;
pub(crate) use endpoints::*;
pub(crate) use retry::*;
pub(crate) use stream::*;
