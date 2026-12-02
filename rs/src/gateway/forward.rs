//! gateway 转发（精确拆分）

//! forward（从 gateway.rs 精确拆分）
use super::*;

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
) -> axum::response::Response {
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
    // 用量限额（学 LiteLLM max_budget）：配了 daily_token_budget → 查今日该 key 已用 token，超限返 429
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
    // 学 cc-switch：剥离 [1M]/[1m] 后缀（Claude Code 内置的 1M 上下文标记，大小写不敏感）
    // 客户端发 model=auto[1M]，网关剥离后识别档位 auto（黑盒调度），真实模型名由网关选
    let requested_model = strip_1m_suffix(&requested_model);
    let granularity = config
        .sticky_cfg()
        .granularity
        .as_deref()
        .unwrap_or("session");
    let pin_key = session_key(&payload, auth_header, granularity);
    let dkey = device_name.or_else(|| downstream_key(&config.auth, auth_header)); // 多设备身份：日志/记账按设备名

    if let Some((route_name, route)) = model_route_for(&config, &requested_model) {
        return forward_model_route(
            root,
            &config,
            health,
            rates,
            &requested_model,
            route_name,
            route,
            &payload,
            upstream_path,
            dkey.as_deref(),
            pin_key.as_deref(),
            app_type,
        )
        .await;
    }

    // 档位（auto/pro/flash 是客户端配置的 model 名，保留字）：网关按档位过滤候选
    //   auto → 全部（网关随意，不偏）；pro → 只 class:pro；flash → 只 class:flash
    let is_tier =
        requested_model == "auto" || requested_model == "pro" || requested_model == "flash";
    if is_tier && (requested_model != "auto" || config.routing.auto_mode_enabled) {
        let class_filter = match requested_model.as_str() {
            "pro" => Some("pro"),
            "flash" => Some("flash"),
            _ => None, // auto：全部
        };
        let candidates = auto_candidates(&config, &payload, health, class_filter);
        if candidates.is_empty() {
            // 带硬需求（当前轮带图）但无满足能力的模型 → 409 显式失败，不静默降级
            let req = detect_required_caps(&payload);
            if !req.is_empty() {
                return (
                    axum::http::StatusCode::CONFLICT,
                    axum::Json(
                        serde_json::json!({"error": {"type": "capability_unavailable",
                        "message": format!("无满足能力的模型可用（需要 {}）", req.join("/")),
                        "required": req}}),
                    ),
                )
                    .into_response();
            }
            return error_response(404, &format!("{}: 无可用模型", requested_model));
        }
        let mut last_err = String::new();
        let mut attempted: u32 = 0; // 已重试次数（退避指数用）
        let mut last_context_err: Option<String> = None;
        // 退化模型只试一次：同模型换通道/重试会重新播种循环，必须换模型。
        let mut degenerate_models: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for cand in &candidates {
            if degenerate_models.contains(&cand.upstream_model) {
                continue;
            }
            let sel = SelectedChannel {
                provider: cand.provider.clone(),
                channel: cand.channel.clone(),
                upstream_model: cand.upstream_model.clone(),
                api_key: cand.api_key.clone(),
                protocol: cand.protocol.clone(),
            };
            // 限流：通道配了 rpm 且超限 → 跳过（防打爆上游）
            if let Some(rpm) = cand.channel.rpm {
                if is_rate_limited(rates, &cand.channel.id, rpm) {
                    continue;
                }
            }
            let policy = resolve_retry_policy(&config.retry, cand.channel.retry.as_ref());
            match forward_one(
                root,
                &config,
                health,
                &sel,
                &requested_model,
                &payload,
                upstream_path,
                dkey.as_deref(),
                &policy,
                pin_key.as_deref(),
                app_type,
            )
            .await
            {
                Ok(resp) => return resp,
                Err(e) => {
                    if let Some(model) = e.degenerate_model() {
                        degenerate_models.insert(model.to_string());
                    }
                    // context 不足：豁免 max_retries，继续试下一个（换更大窗口通道，全废才反馈）
                    if e.is_context() {
                        last_context_err = Some(e.message());
                        continue;
                    }
                    // 错误分类（学 LiteLLM）：致命 4xx（鉴权/参数）重试也没用 → 直接透传
                    if !e.is_retryable() {
                        return error_response(e.status().unwrap_or(502), &e.message());
                    }
                    last_err = e.message();
                    // 退化不占普通重试次数：必须继续寻找不同上游模型。
                    if e.is_degenerate() {
                        continue;
                    }
                    // 可重试：退避（0.5×2→8s + jitter，尊重 retry-after）再 failover
                    if !e.is_degenerate() && attempted as usize + 1 < candidates.len() {
                        tokio::time::sleep(retry_delay(&policy, attempted, e.retry_after())).await;
                    }
                    attempted += 1;
                    continue; // fallback 下一个
                }
            }
        }
        if let Some(ctx) = last_context_err {
            return error_response(
                502,
                &format!("auto: 所有候选都装不下上下文（最后: {}）", ctx),
            );
        }
        if !degenerate_models.is_empty() {
            let skipped = degenerate_models.into_iter().collect::<Vec<_>>().join(", ");
            return error_response(
                502,
                &format!(
                    "auto: 所有候选失败, 最后错误: {}；已拒绝同模型重试: {}",
                    last_err, skipped
                ),
            );
        }
        return error_response(502, &format!("auto: 所有候选失败, 最后错误: {}", last_err));
    }

    // 响应缓存查询（学 LiteLLM caching）：非流式 + 启用缓存 → 命中直接返回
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

    // 非 Auto：候选链 + failover（逐个试，失败切下一个，受 max_retries 限制）
    // 黏性：从 pin 表取上次通道提到链首（复用），失败则 failover 到其他通道
    let pinned_id = match pin_key.as_deref() {
        Some(k) => pins.read().await.get(k).map(|e| e.channel_id.clone()),
        None => None,
    };
    let input_tokens = estimate_input_tokens(&payload);
    let required = detect_required_caps(&payload); // 当前轮硬需求（vision/pdf）
    let candidates = ordered_candidates(
        &config,
        &requested_model,
        health,
        pinned_id.as_deref(),
        input_tokens,
        &required,
    );
    if candidates.is_empty() {
        // 模型存在但无一个满足当前轮硬能力 → 显式 409，不静默降级（静默=客户端失守）
        if !required.is_empty() && model_exists(&config, &requested_model) {
            return (
                axum::http::StatusCode::CONFLICT,
                axum::Json(serde_json::json!({"error": {"type": "capability_unavailable",
                    "message": format!("模型 {} 无满足能力的通道（需要 {}）", requested_model, required.join("/")),
                    "required": required}})),
            ).into_response();
        }
        return (
            axum::http::StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "error": {"message": format!("模型 {} 无可用通道", requested_model), "type": "invalid_request_error"}
            })),
        ).into_response();
    }
    let max_retries = config.retry.max_retries.min(candidates.len());
    let mut last_err = String::new();
    let mut attempted: u32 = 0; // 已重试次数（退避指数用）
    let mut last_context_err: Option<String> = None;
    // 退化模型只试一次：同模型换通道/重试会重新播种循环，必须换模型。
    let mut degenerate_models: std::collections::HashSet<String> = std::collections::HashSet::new();
    for cand in candidates.iter() {
        if (attempted as usize) >= max_retries.max(1) {
            break;
        } // 普通失败达上限；context 不足不占次数
        if degenerate_models.contains(&cand.upstream_model) {
            continue;
        }
        // 限流：通道配了 rpm 且超限 → 跳过（防打爆上游）
        if let Some(rpm) = cand.channel.rpm {
            if is_rate_limited(rates, &cand.channel.id, rpm) {
                continue;
            }
        }
        let policy = resolve_retry_policy(&config.retry, cand.channel.retry.as_ref());
        match forward_one(
            root,
            &config,
            health,
            cand,
            &requested_model,
            &payload,
            upstream_path,
            dkey.as_deref(),
            &policy,
            pin_key.as_deref(),
            app_type,
        )
        .await
        {
            Ok(resp) => {
                // 成功：更新黏性 pin 到这条通道（供后续复用）
                if let Some(k) = pin_key.as_deref() {
                    if config.sticky_cfg().enabled {
                        pins.write().await.insert(
                            k.to_string(),
                            PinEntry {
                                channel_id: cand.channel.id.clone(),
                                pinned_at: now_secs(),
                            },
                        );
                    }
                }
                // 响应缓存存储（学 LiteLLM caching）：非流式 + 启用缓存 → 存 body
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
                    let ck = cache_key(&requested_model, &payload);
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
            Err(e) => {
                if let Some(model) = e.degenerate_model() {
                    degenerate_models.insert(model.to_string());
                }
                // context 不足：豁免 max_retries，继续试下一个（换更大窗口通道，全废才反馈）
                if e.is_context() {
                    last_context_err = Some(e.message());
                    continue;
                }
                // 错误分类（学 LiteLLM）：致命 4xx（鉴权/参数）重试也没用 → 直接透传
                if !e.is_retryable() {
                    return error_response(e.status().unwrap_or(502), &e.message());
                }
                last_err = e.message();
                // reasoning 退化必须用不同模型重试，不受普通网络重试上限限制。
                if e.is_degenerate() {
                    continue;
                }
                // 可重试：退避（0.5×2→8s + jitter，尊重 retry-after）再 failover
                if attempted as usize + 1 < max_retries.max(1) {
                    tokio::time::sleep(retry_delay(&policy, attempted, e.retry_after())).await;
                }
                attempted += 1;
                continue; // failover 下一个
            }
        }
    }
    // 模型级降级链（学 LiteLLM fallbacks）：主模型所有通道失败 → 按降级链试备选模型
    if config.model_fallback.enabled {
        if let Some(chain) = config.model_fallback.chains.get(&requested_model) {
            for fb_model in chain {
                let fb_candidates =
                    ordered_candidates(&config, fb_model, health, None, input_tokens, &required);
                if fb_candidates.is_empty() {
                    continue;
                }
                let fb_max = config.retry.max_retries.min(fb_candidates.len());
                for cand in fb_candidates.iter().take(fb_max.max(1)) {
                    if degenerate_models.contains(&cand.upstream_model) {
                        continue;
                    }
                    if let Some(rpm) = cand.channel.rpm {
                        if is_rate_limited(rates, &cand.channel.id, rpm) {
                            continue;
                        }
                    }
                    let policy = resolve_retry_policy(&config.retry, cand.channel.retry.as_ref());
                    let mut fb_payload = payload.clone();
                    fb_payload["model"] = serde_json::Value::String(fb_model.clone());
                    match forward_one(
                        root,
                        &config,
                        health,
                        cand,
                        fb_model,
                        &fb_payload,
                        upstream_path,
                        dkey.as_deref(),
                        &policy,
                        pin_key.as_deref(),
                        app_type,
                    )
                    .await
                    {
                        Ok(resp) => return resp,
                        Err(e) => {
                            if let Some(model) = e.degenerate_model() {
                                degenerate_models.insert(model.to_string());
                            }
                            if !e.is_retryable() {
                                return error_response(e.status().unwrap_or(502), &e.message());
                            }
                            continue;
                        }
                    }
                }
            }
        }
    }
    // context 不足优先反馈（客户端无感，除非全候选窗口都不够）
    if let Some(ctx) = last_context_err {
        return error_response(502, &format!("所有候选都装不下上下文（最后: {}）", ctx));
    }
    if !degenerate_models.is_empty() {
        let skipped = degenerate_models.into_iter().collect::<Vec<_>>().join(", ");
        return error_response(502, &format!("所有通道失败（试了 {} 条）: {}；已拒绝同模型重试: {}（请配置 model_fallback 或使用 auto）", max_retries.max(1), last_err, skipped));
    }
    error_response(
        502,
        &format!(
            "所有通道失败（试了 {} 条）: {}",
            max_retries.max(1),
            last_err
        ),
    )
}

/// 命名模型链执行器：每个候选模型内部仍走现有通道选择/熔断，跨模型严格沿 Route Profile 继续。
async fn forward_model_route(
    root: &std::path::Path,
    config: &GatewayConfig,
    health: &HealthMap,
    rates: &RateStore,
    public_model: &str,
    route_name: &str,
    route: &ModelRouteConfig,
    payload: &serde_json::Value,
    upstream_path: &str,
    dkey: Option<&str>,
    session_id: Option<&str>,
    app_type: Option<&str>,
) -> axum::response::Response {
    let targets = model_route_targets(config, public_model, payload, health)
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
    let mut degenerate_models = std::collections::HashSet::new();
    let mut last_error = String::new();
    let mut last_context = None;
    let mut attempts = 0usize;

    for target in targets.iter().take(max_models) {
        let candidates =
            ordered_candidates(config, &target.model, health, None, input_tokens, &required);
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
            eprintln!("[route-decision] profile={} requested={} model={} channel={} priority={} strategy={:?}",
                route_name, public_model, candidate.upstream_model, candidate.channel.name, target.priority, route.strategy);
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
            )
            .await
            {
                Ok(resp) => {
                    let succeeded = resp.status().is_success();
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
    let is_stream = payload
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_anthropic = selected.protocol.as_deref() == Some("anthropic");

    // 构造上游 URL + 请求体（按协议：anthropic → /v1/messages + chat→anthropic 请求）
    let base = selected.provider.base_url.trim_end_matches('/');
    let (url, send_payload) = if is_anthropic {
        let anth = crate::protocol::chat_to_anthropic_request(&upstream_payload).map_err(|e| {
            ForwardError::Retryable {
                status: None,
                retry_after: None,
                msg: format!("chat→anthropic 转换失败: {}", e),
            }
        })?;
        (format!("{}/v1/messages", base), anth)
    } else {
        (format!("{}{}", base, upstream_path), upstream_payload)
    };

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(
            config.timeout_cfg().streaming_first_byte,
        ))
        .timeout(std::time::Duration::from_secs(
            config.timeout_cfg().non_streaming,
        ))
        .build()
        .map_err(|e| ForwardError::Retryable {
            status: None,
            retry_after: None,
            msg: format!("client 构造失败: {}", e),
        })?;
    let mut req = if is_anthropic {
        // Claude 上游用 x-api-key + anthropic-version（非 Bearer）
        client
            .post(&url)
            .header("x-api-key", &selected.api_key)
            .header("anthropic-version", "2023-06-01")
            .header("Content-Type", "application/json")
    } else {
        client
            .post(&url)
            .header("Authorization", format!("Bearer {}", selected.api_key))
            .header("Content-Type", "application/json")
    };
    for (k, v) in &selected.provider.headers {
        req = req.header(k.as_str(), v.as_str());
    }

    let start = std::time::Instant::now();
    let cb = config.cb();
    let resp = match req.json(&send_payload).send().await {
        Ok(r) => r,
        Err(e) => {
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

    // 错误分类（学 LiteLLM，可配置）：致命 4xx（鉴权/参数）直接透传；可重试状态码返 Err 触发 failover
    let code = status.as_u16();
    if !status.is_success() {
        // 失败路径：读 body 分类（move resp 后不再需要回传）
        let retry_after = parse_retry_after(&resp);
        let body_bytes = resp.bytes().await.unwrap_or_default().to_vec();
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
            return Err(ForwardError::Fatal {
                status: Some(code),
                msg: format!("上游错误（配置为致命）{}", code),
            });
        }
        if status.is_client_error() && policy.is_fatal(code) {
            return Err(ForwardError::Fatal {
                status: Some(code),
                msg: format!("上游客户端错误 {}", code),
            });
        }
        if status.is_server_error() || (status.is_client_error() && policy.is_retryable(code)) {
            // 关键词熔断（学 new-api）：含欠费/封号等关键词 → 强制 open + Retryable 切通道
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
        // 按上游协议选 tap：anthropic → 转换流（anthropic SSE→chat SSE）；否则透传
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if is_anthropic {
            Box::pin(crate::protocol_stream::AnthropicUpstreamTap::new(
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
        // 可选：工具身份整流（默认关；修不了且 reject 时流以 error 事件结束）
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if config.sanitize.active() {
            Box::pin(SanitizeTap {
                inner: tap,
                cfg: config.sanitize.clone(),
                buf: Vec::new(),
                response_id: String::new(),
                failed: false,
            })
        } else {
            tap
        };
        // 可选：思维链退化预读裁决（默认关）。
        // 退化 → forward_one 返回 Err(Retryable) → 外层 failover 换通道/换模型重试。
        // 关键：预读阶段一个字节都不发客户端，退化时客户端完全无感。
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if config.repetition.active() && config.repetition.probe_tokens > 0 {
            let probe =
                crate::gateway::forward::probe::probe_reasoning(tap, &config.repetition).await;
            match probe.verdict {
                crate::protocol_stream::ProbeVerdict::Degenerate { reason, chars } => {
                    // 丢弃整个响应 → 触发 failover；外层记录退化模型并跳过它的所有通道。
                    let msg = format!("思维链退化（{}，{} 字符）", reason, chars);
                    eprintln!("[myapi] {} → 触发换模型重试", msg);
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
        } else {
            tap
        };
        // 流式 model 回显档位名（对齐非流式）：档位请求时把 SSE data chunk 的 model 字段改成客户端配的档位名
        let tap: std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
        > = if requested_model == "pro" || requested_model == "flash" || requested_model == "auto" {
            Box::pin(ModelRewriteStream {
                inner: tap,
                model: requested_model.to_string(),
            })
        } else {
            tap
        };
        // 模型运行健康只在流被完整消费后结算，客户端中止流则不产生样本。
        let (model_outcome_tx, model_outcome_rx) = tokio::sync::oneshot::channel();
        let tap = Box::pin(ModelOutcomeTap {
            inner: tap,
            outcome: Some(model_outcome_tx),
            failed: false,
            tail: Vec::new(),
        });
        // 模型健康与日志合并到一个协调任务：流结束后拿到 ok + usage，再一并记录（含输出 token → 评分输出速度）。
        let model_health = health.clone();
        let model_channel = selected.channel.id.clone();
        let model_name = selected.upstream_model.clone();
        // 后台任务：等流结束后拿 usage token，补一条带 token 的完整日志；同时用 out_tok/延迟结算模型健康样本。
        let log_root = root.to_path_buf();
        // 日志记真实上游模型名（用户要求：档位请求也记实际模型，不记档位别名）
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
        let log_request_model = requested_model.to_string(); // 同上：档位别名转 owned 供 spawn 用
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
        let body = Body::from_stream(tap);
        out.body(body).map_err(|e| ForwardError::Retryable {
            status: None,
            retry_after: None,
            msg: format!("流式回传失败: {}", e),
        })
    } else {
        // 非流式：整包 + 解析 usage token 入日志
        // （关键词熔断已在前面 5xx/可重试早返回块统一处理，这里只处理成功/非重试响应）
        let raw_bytes = resp.bytes().await.unwrap_or_default().to_vec();
        // 上游 anthropic → 转回 chat（myapi 内部统一协议）
        let body_bytes: Vec<u8> = if is_anthropic {
            let converted = serde_json::from_slice::<serde_json::Value>(&raw_bytes)
                .ok()
                .and_then(|v| crate::protocol::anthropic_to_openai_response(&v).ok())
                .and_then(|chat| serde_json::to_vec(&chat).ok());
            match converted {
                Some(bytes) => bytes,
                None => raw_bytes,
            }
        } else {
            raw_bytes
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
        // 档位请求：响应 model 字段回显档位名（客户端配的 model 名，对称）；
        // 客户端如 Claude Code 用它配的 model 名做内部判断（上下文窗口），真实模型名已记日志
        let body_bytes = if requested_model == "pro"
            || requested_model == "flash"
            || requested_model == "auto"
        {
            match serde_json::from_slice::<serde_json::Value>(&body_bytes) {
                Ok(mut v) => {
                    if v.is_object() {
                        v["model"] = serde_json::json!(requested_model);
                    }
                    serde_json::to_vec(&v).unwrap_or(body_bytes)
                }
                Err(_) => body_bytes, // 已在上方容错 502，理论不可达
            }
        } else {
            body_bytes
        };
        let (in_tok, out_tok, cache_read, cache_creation) = parse_usage(&body_bytes);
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
                // 记真实上游模型名（非档位别名）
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
mod probe;
mod retry;
mod stream;
pub(crate) use endpoints::*;
pub(crate) use retry::*;
pub(crate) use stream::*;
