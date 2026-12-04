//! handlers（精确拆分）
use super::*;

/// ---- MCP 配置（存 gateway.yaml mcp 段：{tools, servers}）----
pub(crate) async fn get_mcp(State(s): State<S>) -> axum::Json<Value> {
    let v = read_gateway_section(&s.root, "mcp");
    if v.is_null() {
        axum::Json(serde_json::json!({"tools": [], "servers": []}))
    } else {
        axum::Json(v)
    }
}

pub(crate) async fn put_mcp(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    // payload = {tools, servers}，整段存 mcp
    match write_gateway_section(&s.root, "mcp", payload) {
        Ok(_) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => axum::Json(serde_json::json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

/// ---- 部署实例（存 gateway.yaml deploy 段：{instances, entry, sync}）----
pub(crate) async fn get_deploy_instances(State(s): State<S>) -> axum::Json<Value> {
    let v = read_gateway_section(&s.root, "deploy");
    if v.is_null() {
        axum::Json(serde_json::json!({"instances": [], "entry": {}, "sync": {}}))
    } else {
        axum::Json(v)
    }
}

pub(crate) async fn put_deploy_instances(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    match write_gateway_section(&s.root, "deploy", payload) {
        Ok(_) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => axum::Json(serde_json::json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

/// GET /api/deploy/nginx-conf：生成 Nginx 高可用配置（学 new-api 多机部署）
pub(crate) async fn get_nginx_conf(State(s): State<S>) -> axum::response::Response {
    let deploy = read_gateway_section(&s.root, "deploy");
    let conf = gateway::generate_nginx_conf(&deploy);
    axum::Json(serde_json::json!({"ok": true, "conf": conf})).into_response()
}

/// POST /api/deploy/sync-db：SQLite 主→备同步（scp gateway-logs.db）
/// 入参 {sourcePath, targetHost, targetPath} → shell scp。学前端 SqliteSync 配置。
pub(crate) async fn sync_db_handler(Json(body): Json<serde_json::Value>) -> axum::response::Response {
    let source = body.get("sourcePath").and_then(|v| v.as_str()).unwrap_or("");
    let target_host = body.get("targetHost").and_then(|v| v.as_str()).unwrap_or("");
    let target_path = body.get("targetPath").and_then(|v| v.as_str()).unwrap_or("");
    if source.is_empty() || target_host.is_empty() || target_path.is_empty() {
        return (axum::http::StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"ok": false, "error": "缺少 sourcePath/targetHost/targetPath"}))).into_response();
    }
    // scp 主库 → 备节点（需主节点对本备节点配了 SSH 免密）
    let output = tokio::process::Command::new("scp")
        .arg("-o").arg("StrictHostKeyChecking=no")
        .arg("-o").arg("ConnectTimeout=10")
        .arg(source)
        .arg(format!("{}:{}", target_host, target_path))
        .output()
        .await;
    match output {
        Ok(o) if o.status.success() => {
            axum::Json(serde_json::json!({"ok": true, "lastSync": chrono_now_iso(), "msg": "已同步到备用节点"})).into_response()
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).to_string();
            axum::Json(serde_json::json!({"ok": false, "error": format!("scp 失败: {}", err)})).into_response()
        }
        Err(e) => axum::Json(serde_json::json!({"ok": false, "error": format!("scp 启动失败: {}", e)})).into_response(),
    }
}

/// ---- 同步：GET /api/sync/config（读 myapi-config.yaml，同 get_config）----
pub(crate) async fn get_sync_config(State(s): State<S>) -> axum::Json<Value> {
    let path = s.root.join("config").join("myapi-config.yaml");
    axum::Json(serde_json::json!({"ok": true, "config": api::read_yaml_json(&path)}))
}

/// ---- 同步：POST /api/sync/check（各下游当前配置 vs 目标配置的差异）----
/// 之前这里调的是 CPA 节点对比（已删）；现在查的是真实的“哪些 agent 需要更新”。
pub(crate) async fn post_sync_check() -> axum::Json<Value> {
    axum::Json(crate::cli::check_hosts("", &[]).await)
}

/// POST /api/apply：显式触发批量下发（改完配置一键下发所有 agent，学 LiteLLM 手动 apply）
/// 比静默自动下发更安全可控：前端保存配置后可调，返回每 agent 应用结果。
pub(crate) async fn post_apply() -> axum::Json<Value> {
    // 直调 cli::apply_hosts（同进程，不用 api::run_central 子进程）
    let r = crate::cli::apply_hosts("", false, &[], &[]).await;
    axum::Json(serde_json::json!({"ok": r.get("ok").cloned().unwrap_or(serde_json::Value::Bool(true)), "result": r}))
}

pub(crate) async fn get_index(State(_s): State<S>) -> axum::response::Response {
    let p = root().join("web").join("static").join("index.html");
    let body = std::fs::read(&p).unwrap_or_default();
    axum::response::Response::builder()
        .header("content-type", "text/html; charset=utf-8")
        .body(axum::body::Body::from(body)).unwrap()
}

/// GET /api/config：读真实 gateway.yaml，转换成前端 Config 页期望的结构。
/// 前端契约：{providers:[{name, base_url, api_key, models:[{name, alias?, weight}]}], routing:{strategy, session_affinity, passthrough_headers}}
/// 缺文件/缺段 → 返回 ok:false + 真实错误，绝不造假配置。
pub(crate) async fn get_config(State(s): State<S>) -> axum::response::Response {
    let path = s.root.join("config").join("gateway.yaml");
    if !path.exists() {
        return axum::Json(serde_json::json!({"ok": false, "error": format!("配置文件不存在: {}", path.display())})).into_response();
    }
    let doc = api::read_yaml_json(&path);

    // providers：keys 取第一个 api-key；models 汇总各 channel 的 models
    let providers: Vec<Value> = doc.get("providers").and_then(|v| v.as_array()).cloned().unwrap_or_default()
        .into_iter().map(|p| {
            let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let base_url = p.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let api_key = p.pointer("/keys/0/api-key").and_then(|v| v.as_str())
                .or_else(|| p.pointer("/keys/0").and_then(|v| v.as_str()))
                .unwrap_or("").to_string();
            let mut models: Vec<Value> = Vec::new();
            if let Some(chs) = p.get("channels").and_then(|v| v.as_array()) {
                for ch in chs {
                    if let Some(ms) = ch.get("models").and_then(|v| v.as_array()) {
                        for m in ms {
                            models.push(json!({
                                "name": m.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                "alias": m.get("alias").and_then(|v| v.as_str()).unwrap_or(""),
                                "weight": ch.get("weight").and_then(|v| v.as_f64()).unwrap_or(1.0),
                            }));
                        }
                    }
                }
            }
            json!({"name": name, "base_url": base_url, "api_key": api_key, "models": models})
        }).collect();

    // routing：缺段给真实默认值（与后端默认策略一致），不造假数据
    let routing = doc.get("routing").cloned().unwrap_or_else(|| json!({
        "strategy": "latency-based",
        "session_affinity": false,
        "passthrough_headers": true,
    }));

    axum::Json(serde_json::json!({"ok": true, "config": {"providers": providers, "routing": routing}})).into_response()
}

/// POST /api/config：把前端结构写回 gateway.yaml 的 providers / routing 段（保留其他段）。
pub(crate) async fn post_config(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    let cfg = payload.get("config").cloned().unwrap_or_default();
    let path = s.root.join("config").join("gateway.yaml");
    let mut doc = if path.exists() { api::read_yaml_json(&path) } else { serde_json::json!({}) };
    if !doc.is_object() {
        doc = serde_json::json!({});
    }
    if let Some(obj) = doc.as_object_mut() {
        if let Some(providers) = cfg.get("providers") {
            obj.insert("providers".to_string(), providers.clone());
        }
        if let Some(routing) = cfg.get("routing") {
            obj.insert("routing".to_string(), routing.clone());
        }
    }
    match api::write_yaml_json(&path, &doc) {
        Ok(_) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => axum::Json(serde_json::json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

pub(crate) async fn get_model_routes(State(s): State<S>) -> axum::response::Response {
    let doc = api::read_yaml_json(&s.root.join("config").join("gateway.yaml"));
    let raw = doc.get("model_routes").cloned().unwrap_or_else(|| json!({}));
    // 额外补上每条链的“对外能力”（候选能力并集）与上下文/输出上限：
    // 下游只看到链，能力声明要按链给出，网关内部再按请求硬过滤到具体候选。
    let config = gateway::load_config(&s.root);
    let mut routes = raw.clone();
    if let Some(obj) = routes.as_object_mut() {
        for (name, cfg) in obj.iter_mut() {
            let Some(route) = config.model_routes.iter().find(|(n, _)| *n == name).map(|(_, r)| r) else { continue; };
            let caps = gateway::chain_capabilities(&config, route);
            let ctx = gateway::chain_context_window(&config, route);
            if let Some(m) = cfg.as_object_mut() {
                m.insert("capabilities".into(), json!(caps));
                if ctx > 0 { m.insert("context_window".into(), json!(ctx)); }
            }
        }
    }
    axum::Json(json!({"ok": true, "model_routes": routes})).into_response()
}

pub(crate) async fn post_model_routes(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    let raw = payload.get("model_routes").cloned().unwrap_or(Value::Null);
    if raw.is_null() || !raw.is_object() {
        return (axum::http::StatusCode::BAD_REQUEST, axum::Json(json!({"ok": false, "error": "model_routes 必须是命名链对象"}))).into_response();
    }
    let routes: std::collections::BTreeMap<String, gateway::ModelRouteConfig> = match serde_json::from_value(raw.clone()) {
        Ok(routes) => routes,
        Err(error) => return (axum::http::StatusCode::BAD_REQUEST, axum::Json(json!({"ok": false, "error": error.to_string()}))).into_response(),
    };
    if let Err(error) = gateway::validate_model_routes(&routes) {
        return (axum::http::StatusCode::BAD_REQUEST, axum::Json(json!({"ok": false, "error": error}))).into_response();
    }
    match write_gateway_section(&s.root, "model_routes", raw) {
        Ok(_) => axum::Json(json!({"ok": true})).into_response(),
        Err(error) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({"ok": false, "error": error.to_string()}))).into_response(),
    }
}

pub(crate) async fn get_model_route_status(State(s): State<S>) -> axum::Json<Value> {
    let config = gateway::load_config(&s.root);
    let mut profiles = Vec::new();
    for (name, route) in &config.model_routes {
        let candidates: Vec<Value> = route.candidates.iter().map(|node| {
            let mut status = gateway::model_health_view(&config, &node.model, &s.health, route.scoring.window, route.scoring.min_samples);
            status["priority"] = json!(node.priority);
            status
        }).collect();
        profiles.push(json!({"name": name, "strategy": route.strategy, "candidates": candidates}));
    }
    axum::Json(json!({"ok": true, "profiles": profiles, "decisions": gateway::recent_model_route_decisions()}))
}

/// GET /api/settings：运行时配置（DB settings 表，与 YAML 分离）。

/// 返回 meta（key/标签/默认/说明）+ values（当前值，缺失时用默认）。
/// POST /api/login：面板登录（可关闭）。panel_password 空=不启用鉴权。
pub(crate) async fn post_login(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    let pw = crate::runtime_settings::get_or(
        &s.root,
        crate::runtime_settings::KEY_PANEL_PASSWORD,
        crate::runtime_settings::DEFAULT_PANEL_PASSWORD,
    );
    if pw.trim().is_empty() {
        // 未启用鉴权：视为已登录
        return axum::Json(json!({"ok": true, "authenticated": true, "enabled": false})).into_response();
    }
    let input = payload.get("password").and_then(|v| v.as_str()).unwrap_or("");
    if input != pw {
        return (axum::http::StatusCode::UNAUTHORIZED, axum::Json(json!({"ok": false, "error": "密码错误"}))).into_response();
    }
    let token = crate::panel_auth::issue_token(&pw);
    let cookie = format!("{}={}; HttpOnly; Path=/; Max-Age={}; SameSite=Lax", crate::panel_auth::COOKIE_NAME, token, crate::panel_auth::TTL_SECS);
    ([(axum::http::header::SET_COOKIE, cookie)], axum::Json(json!({"ok": true, "authenticated": true, "enabled": true}))).into_response()
}

/// POST /api/logout：清会话 cookie。
pub(crate) async fn post_logout() -> axum::response::Response {
    let cookie = format!("{}={}; HttpOnly; Path=/; Max-Age=0; SameSite=Lax", crate::panel_auth::COOKIE_NAME, "");
    ([(axum::http::header::SET_COOKIE, cookie)], axum::Json(json!({"ok": true}))).into_response()
}

/// GET /api/me：前端检查面板登录态（enabled=是否启用鉴权；authenticated=当前是否已登录）。
pub(crate) async fn get_me(State(s): State<S>, headers: axum::http::HeaderMap) -> axum::response::Response {
    let pw = crate::runtime_settings::get_or(
        &s.root,
        crate::runtime_settings::KEY_PANEL_PASSWORD,
        crate::runtime_settings::DEFAULT_PANEL_PASSWORD,
    );
    if pw.trim().is_empty() {
        return axum::Json(json!({"ok": true, "enabled": false, "authenticated": true})).into_response();
    }
    let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
    let authed = crate::panel_auth::extract_from_cookie(cookie)
        .as_deref()
        .map(|t| crate::panel_auth::verify_token(&pw, t))
        .unwrap_or(false);
    axum::Json(json!({"ok": true, "enabled": true, "authenticated": authed})).into_response()
}

/// 版本号比较（semver 简化：逐段数字）。a > b 返回 Greater。
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let a = a.trim_start_matches('v').trim();
    let b = b.trim_start_matches('v').trim();
    let pa: Vec<u64> = a.split('.').map(|x| x.parse().unwrap_or(0)).collect();
    let pb: Vec<u64> = b.split('.').map(|x| x.parse().unwrap_or(0)).collect();
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y { return x.cmp(&y); }
    }
    std::cmp::Ordering::Equal
}

/// GET /api/update/check：检测升级（可关闭）。
/// 开关关掉→enabled:false；地址空→configured:false（不查）；否则查远端 JSON，取 version/tag_name 对比。
pub(crate) async fn get_update_check(State(s): State<S>) -> axum::response::Response {
    let enabled = crate::runtime_settings::get_or(
        &s.root,
        crate::runtime_settings::KEY_UPDATE_CHECK_ENABLED,
        crate::runtime_settings::DEFAULT_UPDATE_CHECK_ENABLED,
    ) == "true";
    let current = env!("CARGO_PKG_VERSION");
    if !enabled {
        return axum::Json(json!({"ok": true, "enabled": false, "current": current})).into_response();
    }
    let url = crate::runtime_settings::get_or(
        &s.root,
        crate::runtime_settings::KEY_UPDATE_CHECK_URL,
        crate::runtime_settings::DEFAULT_UPDATE_CHECK_URL,
    );
    if url.trim().is_empty() {
        return axum::Json(json!({"ok": true, "enabled": true, "configured": false, "current": current})).into_response();
    }
    // 查远端（8s 超时）
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        Ok(c) => c,
        Err(e) => return axum::Json(json!({"ok": false, "error": format!("HTTP 客户端失败: {e}")})).into_response(),
    };
    match client.get(url.trim()).send().await {
        Ok(r) if r.status().is_success() => {
            let v: Value = r.json().await.unwrap_or(json!({}));
            let latest = v.get("tag_name").and_then(|x| x.as_str())
                .or_else(|| v.get("version").and_then(|x| x.as_str()))
                .unwrap_or("")
                .trim_start_matches('v')
                .to_string();
            let update_url = v.get("html_url").and_then(|x| x.as_str())
                .or_else(|| v.get("url").and_then(|x| x.as_str()))
                .unwrap_or("")
                .to_string();
            let has_update = !latest.is_empty()
                && compare_versions(&latest, current) == std::cmp::Ordering::Greater;
            axum::Json(json!({
                "ok": true, "enabled": true, "configured": true,
                "current": current, "latest": latest, "has_update": has_update, "update_url": update_url,
            })).into_response()
        }
        Ok(r) => axum::Json(json!({"ok": false, "error": format!("更新检测失败: HTTP {}", r.status())})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": format!("更新检测失败: {e}")})).into_response(),
    }
}

pub(crate) async fn get_settings(State(s): State<S>) -> axum::response::Response {
    let meta = crate::runtime_settings::metadata();
    let items: Vec<Value> = meta.into_iter().map(|(key, label, default, desc, ty)| {
        let current = crate::runtime_settings::get_or(&s.root, key, default);
        json!({"key": key, "label": label, "default": default, "value": current, "desc": desc, "type": ty})
    }).collect();
    axum::Json(json!({"ok": true, "items": items})).into_response()
}

/// POST /api/settings：写入一项运行时配置 {key, value}。
pub(crate) async fn post_settings(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
    let key = payload.get("key").and_then(|v| v.as_str()).unwrap_or("");
    let value = payload.get("value").and_then(|v| v.as_str()).unwrap_or("");
    if key.is_empty() {
        return axum::Json(json!({"ok": false, "error": "key 不能为空"})).into_response();
    }
    match crate::runtime_settings::set(&s.root, key, value) {
        Ok(_) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": e})).into_response(),
    }
}

/// POST /api/settings/reset：恢复默认设置（清空 settings 表 → 全部回落到默认值）。
pub(crate) async fn post_settings_reset(State(s): State<S>) -> axum::response::Response {
    match crate::runtime_settings::clear_all(&s.root) {
        Ok(n) => axum::Json(json!({"ok": true, "cleared": n})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": e})).into_response(),
    }
}

pub(crate) async fn get_tokens(State(s): State<S>) -> axum::response::Response {
    let keys = read_auth_keys(&s.root);
    // #1 = 主密钥，#2+ = 分享密钥；编号 = 列表位置，与日志 downstream_key 一致
    let tokens: Vec<Value> = keys.iter().enumerate().map(|(i, k)| {
        json!({
            "no": i + 1,
            "is_master": i == 0,
            "name": k.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            "key": k.get("key").and_then(|v| v.as_str()).unwrap_or(""),
        })
    }).collect();
    axum::Json(json!({"ok": true, "tokens": tokens})).into_response()
}

/// GET /api/system/status：系统状态（健康/版本/uptime/存储形态/rollup 配置）
pub(crate) async fn get_system_status(State(s): State<S>) -> axum::Json<Value> {
    axum::Json(crate::monitoring::query_system_status(&s.root))
}

/// GET /stats/errors?hours=24：错误分布（status 分桶 + error 文本 top10）
pub(crate) async fn stats_errors(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let hours = q.get("hours").and_then(|v| v.parse::<i64>().ok()).unwrap_or(24);
    match crate::monitoring::query_error_distribution(&s.root, hours) {
        Ok(v) => axum::Json(v),
        Err(e) => axum::Json(json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// GET /stats/latency?hours=24：延迟直方图（分桶 + avg/max）
pub(crate) async fn stats_latency(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let hours = q.get("hours").and_then(|v| v.parse::<i64>().ok()).unwrap_or(24);
    match crate::monitoring::query_latency_histogram(&s.root, hours) {
        Ok(v) => axum::Json(v),
        Err(e) => axum::Json(json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// GET /api/storage/status：库状态（文件大小/行数/保留天数）
pub(crate) async fn get_storage_status(State(s): State<S>) -> axum::Json<Value> {
    match crate::monitoring::query_storage_status(&s.root) {
        Ok(v) => axum::Json(json!({"ok": true, "data": v})),
        Err(e) => axum::Json(json!({"ok": false, "error": e})),
    }
}

/// POST /api/reload：配置热重载（不重启进程）。
/// 重读 gateway.yaml + runtime settings，刷新内存缓存（若适用）。
/// 返回重载结果；周期 rollup 间隔变更需下次进程启动生效的部分会注明。
pub(crate) async fn post_reload(State(s): State<S>) -> axum::Json<Value> {
    // 校验 YAML 可读 + settings 可读 + 日志表就绪
    let yaml_path = s.root.join("config").join("gateway.yaml");
    let yaml_ok = std::fs::read_to_string(&yaml_path).is_ok();
    let settings_ok = crate::runtime_settings::list(&s.root).is_ok();
    let logs_ok = gateway_logs::init_table(&s.root).is_ok();
    let ok = yaml_ok && settings_ok && logs_ok;
    axum::Json(json!({
        "ok": ok,
        "yaml": yaml_ok, "settings": settings_ok, "logs": logs_ok,
        "msg": if ok { "配置已重新读取（网关配置与运行时参数已刷新）" } else { "部分配置读取失败，详见字段" }
    }))
}

/// GET /api/config/export：导出全部配置（YAML + DB settings 合并为 JSON）
pub(crate) async fn get_config_export(State(s): State<S>) -> axum::Json<Value> {
    let yaml_path = s.root.join("config").join("gateway.yaml");
    let yaml = api::read_yaml_json(&yaml_path);
    let settings = crate::runtime_settings::list(&s.root).unwrap_or_default();
    let settings_json: Vec<Value> = settings.into_iter().map(|(k, v, t)|
        json!({"key": k, "value": v, "updated_at": t})).collect();
    axum::Json(json!({
        "ok": true,
        "exported_at": chrono_now_iso(),
        "gateway_yaml": yaml,
        "runtime_settings": settings_json
    }))
}

/// 后端用 CSPRNG 生成设备密钥，杜绝前端 Math.random 造假
fn generate_device_key() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("系统随机源不可用");
    let hex: String = buf.iter().map(|b| format!("{:02x}", b)).collect();
    format!("sk-myapi-{}", hex)
}

pub(crate) async fn post_token(State(s): State<S>, Json(p): Json<Value>) -> axum::response::Response {
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
    // master=true 创建主密钥（#1，仅 api_keys 为空时允许）；不传则创建分享密钥（#2+）
    let master = p.get("master").and_then(|v| v.as_bool()).unwrap_or(false);
    if name.is_empty() {
        return axum::Json(json!({"ok": false, "error": "name 必填"})).into_response();
    }
    // key 可选：前端不传时由后端安全生成；传了则用调用方指定值（兼容手动导入）
    let key = p.get("key").and_then(|v| v.as_str()).filter(|k| !k.is_empty())
        .map(|s| s.to_string()).unwrap_or_else(generate_device_key);
    let mut keys = read_auth_keys(&s.root);
    if master && !keys.is_empty() {
        return axum::Json(json!({"ok": false, "error": "主密钥已存在（#1）"})).into_response();
    }
    if !master && keys.is_empty() {
        return axum::Json(json!({"ok": false, "error": "请先创建主密钥（#1），再创建分享密钥"})).into_response();
    }
    if keys.iter().any(|k| k.get("name").and_then(|v| v.as_str()) == Some(name)) {
        return axum::Json(json!({"ok": false, "error": format!("密钥 {} 已存在", name)})).into_response();
    }
    keys.push(json!({"name": name, "key": key}));
    match write_auth_keys(&s.root, &keys) {
        Ok(_) => axum::Json(json!({"ok": true, "key": keys.last().unwrap()["key"].clone()})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

pub(crate) async fn put_token(State(s): State<S>, Json(p): Json<Value>) -> axum::response::Response {
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let new_name = p.get("new_name").and_then(|v| v.as_str()).unwrap_or(name);
    let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("");
    let mut keys = read_auth_keys(&s.root);
    let mut found = false;
    for k in keys.iter_mut() {
        if k.get("name").and_then(|v| v.as_str()) == Some(name) {
            k["name"] = json!(new_name);
            k["key"] = json!(key);
            found = true;
        }
    }
    if !found {
        return axum::Json(json!({"ok": false, "error": format!("密钥 {} 不存在", name)})).into_response();
    }
    match write_auth_keys(&s.root, &keys) {
        Ok(_) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

pub(crate) async fn delete_token(State(s): State<S>, Json(p): Json<Value>) -> axum::response::Response {
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let keys = read_auth_keys(&s.root);
    // 主密钥（#1）不可删：删了网关鉴权直接断
    if keys.iter().position(|k| k.get("name").and_then(|v| v.as_str()) == Some(name)) == Some(0) {
        return axum::Json(json!({"ok": false, "error": "主密钥不可删除（删除后网关鉴权会中断）"})).into_response();
    }
    let filtered: Vec<Value> = keys.into_iter()
        .filter(|k| k.get("name").and_then(|v| v.as_str()) != Some(name)).collect();
    match write_auth_keys(&s.root, &filtered) {
        Ok(_) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => axum::Json(json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

pub(crate) async fn post_panel_config(Json(p): Json<Value>) -> axum::Json<Value> { axum::Json(api::set_panel_config(&p)) }

pub(crate) async fn post_probe(Json(p): Json<Value>) -> axum::Json<Value> {
    let hosts = p.get("hosts").and_then(|v| v.as_str()).unwrap_or("");
    axum::Json(api::probe_hosts(hosts))
}

pub(crate) async fn get_probe_cache() -> axum::Json<Value> { axum::Json(api::get_probe_cache()) }

/// GET /api/model-info?q=<model>
/// 查 OpenRouter 模型目录（接入新模型时自动补 capabilities/上下文/输出上限）。
/// 只给 prefix 不给 q 时返回搜索结果（面板下拉用）。
pub(crate) async fn get_model_info(Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let query = q.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        let prefix = q.get("prefix").cloned().unwrap_or_default();
        return match crate::core::model_catalog::search(&prefix).await {
            Ok(list) => axum::Json(json!({"ok": true, "matches": list})),
            Err(e) => axum::Json(json!({"ok": false, "error": e})),
        };
    }
    axum::Json(crate::cli::model_info(&query).await)
}

pub(crate) async fn post_probe_cache(Json(p): Json<Value>) -> axum::Json<Value> { axum::Json(api::set_probe_cache(&p)) }

pub(crate) async fn post_run(Json(p): Json<Value>) -> axum::Json<Value> {
    let mode = p.get("mode").and_then(|v| v.as_str()).unwrap_or("central");
    let cmd = p.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
    let central = ["models", "list", "check", "apply", "doctor", "probe"];
    let client = ["list", "check", "apply", "doctor"];
    if mode == "client" {
        if !client.contains(&cmd) {
            return axum::Json(serde_json::json!({"ok": false, "error": format!("未知客户端命令: {}", cmd)}));
        }
        let r = api::run_client(cmd).await;
        return axum::Json(serde_json::json!({"ok": true, "code": r.get("code").cloned().unwrap_or_default(), "output": r.get("output").cloned().unwrap_or_default()}));
    }
    if !central.contains(&cmd) {
        return axum::Json(serde_json::json!({"ok": false, "error": format!("未知中心命令: {}", cmd)}));
    }
    let r = api::run_central(cmd).await;
    axum::Json(serde_json::json!({"ok": true, "code": r.get("code").cloned().unwrap_or_default(), "output": r.get("output").cloned().unwrap_or_default()}))
}

/// GET /v1/models：列出所有通道对外模型
pub(crate) async fn gateway_models(State(s): State<S>) -> axum::Json<Value> {
    let cfg = gateway::load_config(&s.root);
    axum::Json(serde_json::json!({"object": "list", "data": gateway::list_models(&cfg)}))
}

/// POST /v1/chat/completions：黏性选通道 → 转发上游 → 回传
pub(crate) async fn gateway_chat(
    State(s): State<S>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<Value>,
) -> axum::response::Response {
    let auth = headers.get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let app_type = detect_app_type(&headers);
    gateway::forward_chat(&s.root, &s.health, &s.pins, &s.rates, auth, payload, &s.cache, app_type, Some(&headers)).await
}

/// 从 User-Agent 推断客户端类型（pi/opencode/claude/codex...）。
/// 个人网关场景，UA 里通常带工具名；认不出返回 None（前端显示 gateway）。
fn detect_app_type(headers: &axum::http::HeaderMap) -> Option<&str> {
    let ua = headers.get(axum::http::header::USER_AGENT)?.to_str().ok()?;
    let lower = ua.to_lowercase();
    // 顺序：先具体后通用（opencode 含 code，codex 也含 code，先判 codex）
    if lower.contains("codex") { return Some("codex"); }
    if lower.contains("opencode") { return Some("opencode"); }
    if lower.contains("claude") { return Some("claude"); }
    if lower.contains("pi/") || lower.contains("pi ") { return Some("pi"); }
    if lower.contains("openclaw") { return Some("openclaw"); }
    if lower.contains("hermes") { return Some("hermes"); }
    if lower.contains("curl") { return Some("curl"); }
    None
}

/// POST /v1/embeddings：复用路由+failover，走 /embeddings（无流式）
pub(crate) async fn gateway_embeddings(
    State(s): State<S>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<Value>,
) -> axum::response::Response {
    let auth = headers.get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let app_type = detect_app_type(&headers);
    gateway::forward_embeddings(&s.root, &s.health, &s.pins, &s.rates, auth, payload, &s.cache, app_type, Some(&headers)).await
}

/// POST /v1/messages：Anthropic 请求 → 转 chat → 路由 → 响应转回 Anthropic（学 cc-switch 接管 Claude）
pub(crate) async fn gateway_messages(
    State(s): State<S>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<Value>,
) -> axum::response::Response {
    let auth = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    let app_type = detect_app_type(&headers);
    let stream = payload.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let chat_body = match protocol::anthropic_to_openai(&payload) {
        Ok(b) => b,
        Err(e) => return proto_error(400, &format!("Anthropic 转换失败: {e}")),
    };
    let resp = gateway::forward_chat(&s.root, &s.health, &s.pins, &s.rates, auth, chat_body, &s.cache, app_type, Some(&headers)).await;
    if stream {
        return proto_stream_reply(resp, protocol_stream::AnthropicSseState::new()).await;
    }
    proto_reply(resp, |chat| protocol::openai_to_anthropic(chat)).await
}

/// POST /v1/responses：Responses 请求 → 转 chat → 路由 → 响应转回 Responses（学 cc-switch 接管 Codex）
pub(crate) async fn gateway_responses(
    State(s): State<S>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<Value>,
) -> axum::response::Response {
    let auth = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    let app_type = detect_app_type(&headers);
    let stream = payload.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let chat_body = match protocol::responses_to_chat(&payload) {
        Ok(b) => b,
        Err(e) => return proto_error(400, &format!("Responses 转换失败: {e}")),
    };
    let resp = gateway::forward_chat(&s.root, &s.health, &s.pins, &s.rates, auth, chat_body, &s.cache, app_type, Some(&headers)).await;
    if stream {
        return proto_stream_reply(resp, protocol_stream::ResponsesSseState::new()).await;
    }
    proto_reply(resp, |chat| protocol::chat_to_responses(chat)).await
}

/// GET /v1/logs：查询最近请求日志（observability）
pub(crate) async fn gateway_logs(State(s): State<S>) -> axum::Json<Value> {
    match gateway_logs::query_recent(&s.root, 100) {
        Ok(v) => axum::Json(v),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// GET /v1/stats：按通道聚合统计（前端模型页/仪表盘真实数据源）
pub(crate) async fn gateway_stats(State(s): State<S>) -> axum::Json<Value> {
    match gateway_logs::query_stats(&s.root) {
        Ok(v) => axum::Json(v),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// GET /api/logs：请求日志（前端 Logs 页数据源，同 /v1/logs 但支持 ?limit=）
pub(crate) async fn api_logs(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let limit = q.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(100);
    match gateway_logs::query_recent(&s.root, limit) {
        Ok(v) => axum::Json(serde_json::json!({"logs": v.get("data").cloned().unwrap_or_default()})),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// 系统日志（网关自身事件，与请求日志分开）。
pub(crate) async fn api_system_logs(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let limit = q.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(100);
    match gateway_logs::query_system_logs(&s.root, limit) {
        Ok(v) => axum::Json(serde_json::json!({"logs": v})),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// ---- 仪表盘聚合端点（前端 Dashboard 页真实数据源）----
pub(crate) async fn stats_summary(State(s): State<S>) -> axum::Json<Value> {
    match gateway_logs::query_summary(&s.root) {
        Ok(v) => axum::Json(v),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

pub(crate) async fn stats_providers(State(s): State<S>) -> axum::Json<Value> {
    match gateway_logs::query_provider_stats(&s.root) {
        Ok(v) => axum::Json(v.get("data").cloned().unwrap_or_default()),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

pub(crate) async fn stats_trend(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let hours = q.get("hours").and_then(|v| v.parse::<u32>().ok()).unwrap_or(24);
    match gateway_logs::query_trend(&s.root, hours) {
        Ok(v) => axum::Json(v.get("data").cloned().unwrap_or_default()),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

pub(crate) async fn stats_daily(State(s): State<S>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<Value> {
    let days = q.get("days").and_then(|v| v.parse::<u32>().ok()).unwrap_or(30);
    match gateway_logs::query_daily(&s.root, days) {
        Ok(v) => axum::Json(v.get("data").cloned().unwrap_or_default()),
        Err(e) => axum::Json(serde_json::json!({"error": {"message": e, "type": "api_error"}})),
    }
}

/// GET /health：健康检查（探活，容器/k8s 探针/负载均衡用）
pub(crate) async fn health() -> axum::Json<Value> {
    axum::Json(serde_json::json!({"status": "ok"}))
}

/// GET /v1/health/upstream：主动探测上游通道可达性（学 LiteLLM /health ping deployment）
pub(crate) async fn gateway_health_upstream(State(s): State<S>) -> axum::Json<Value> {
    let data = gateway::probe_upstream(&s.root).await;
    axum::Json(serde_json::json!({"object": "list", "data": data}))
}

/// POST /api/providers/fetch-models：拉上游模型列表（学 new-api FetchUpstreamModels）
/// 入参 {base_url, api_key, headers?} → GET 上游 /models → 返回 {models: [id...]}
pub(crate) async fn fetch_upstream_models_handler(
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    let base_url = body.get("base_url").and_then(|v| v.as_str()).unwrap_or("");
    let api_key = body.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
    let headers: Vec<(String, String)> = body.get("headers")
        .and_then(|v| v.as_object())
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    if base_url.is_empty() {
        return (axum::http::StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"ok": false, "error": "缺少 base_url"}))).into_response();
    }
    match gateway::fetch_upstream_models(base_url, api_key, &headers, "openai_chat").await {
        Ok(models) => axum::Json(serde_json::json!({"ok": true, "models": models})).into_response(),
        Err(e) => (axum::http::StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({"ok": false, "error": e}))).into_response(),
    }
}

/// POST /api/providers/upstream-models：纯手动嗅探上游模型 + 差异检测（学 new-api DetectChannelUpstreamModelUpdates）
/// 入参 {provider, channel_id, ignored?} → 读 gateway.yaml 拿 base_url/key/headers/local 模型
/// → GET {base}/models → diff（add=上游新、remove=本地消失、ignored=被规则忽略）
/// 返回 {ok, add, remove, ignored, upstream_count, local_count}（只检测不写库）
pub(crate) async fn detect_upstream_models_handler(
    State(s): State<S>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    let provider = body.get("provider").and_then(|v| v.as_str()).unwrap_or("");
    let channel_id = body.get("channel_id").and_then(|v| v.as_str()).unwrap_or("");
    if provider.is_empty() || channel_id.is_empty() {
        return (axum::http::StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"ok": false, "error": "缺少 provider 或 channel_id"}))).into_response();
    }
    let ignored: Vec<String> = body.get("ignored").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let config = gateway::load_config(&s.root);
    let p = match config.providers.iter().find(|p| p.name == provider) {
        Some(p) => p,
        None => return (axum::http::StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({"ok": false, "error": format!("供应商不存在: {}", provider)}))).into_response(),
    };
    let c = match p.channels.iter().find(|c| c.id == channel_id) {
        Some(c) => c,
        None => return (axum::http::StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({"ok": false, "error": format!("通道不存在: {}", channel_id)}))).into_response(),
    };
    let base = p.base_url.trim_end_matches('/').to_string();
    let api_key = gateway::resolve_key(p, c).unwrap_or_default();
    let headers: Vec<(String, String)> = p.headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    // 按协议拼嗅探 URL（学 new-api fetchChannelUpstreamModelIDs）：取通道第一个非空协议，默认 openai
    let protocol = c.models.iter().find_map(|m| m.protocol.clone()).unwrap_or_else(|| "openai_chat".to_string());
    let upstream = match gateway::fetch_upstream_models(&base, &api_key, &headers, &protocol).await {
        Ok(m) => m,
        Err(e) => return (axum::http::StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({"ok": false, "error": e}))).into_response(),
    };
    let local: Vec<String> = c.models.iter().map(|m| m.name.clone()).collect();
    let (add, remove, ignored_hit) = gateway::diff_upstream_models(&upstream, &local, &ignored);
    axum::Json(serde_json::json!({
        "ok": true,
        "add": add,
        "remove": remove,
        "ignored": ignored_hit,
        "upstream_count": upstream.len(),
        "local_count": local.len(),
    })).into_response()
}

/// POST /api/providers/apply-upstream-models：纯手动应用上游模型变更（学 new-api ApplyChannelUpstreamModelUpdates）
/// 入参 {provider, channel_id, add: [{name, alias?, protocol?}, ...], remove: [model_name, ...]}
/// → 只写勾选的（前端 diff 对话框里用户勾选后传）→ 写回 gateway.yaml（热加载即时生效）
/// 返回 {ok, providers}
pub(crate) async fn apply_upstream_models_handler(
    State(s): State<S>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    let provider = body.get("provider").and_then(|v| v.as_str()).unwrap_or("");
    let channel_id = body.get("channel_id").and_then(|v| v.as_str()).unwrap_or("");
    if provider.is_empty() || channel_id.is_empty() {
        return (axum::http::StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"ok": false, "error": "缺少 provider 或 channel_id"}))).into_response();
    }
    let add = body.get("add").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let remove: Vec<String> = body.get("remove").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    match gateway::apply_upstream_models(&s.root, provider, channel_id, &add, &remove) {
        Ok(providers) => axum::Json(serde_json::json!({"ok": true, "providers": providers})).into_response(),
        Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({"ok": false, "error": e}))).into_response(),
    }
}

/// POST /api/channels/test：通道测试（学 new-api TestChannel）真发一个 chat 请求验证
/// 入参 {provider, channel_id} → 用 gateway.yaml 的 test 配置（默认模型+测试对话）→ 返回 {ok, status, latency_ms, content/error}
pub(crate) async fn test_channel_handler(
    State(s): State<S>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    let provider = body.get("provider").and_then(|v| v.as_str()).unwrap_or("");
    let channel_id = body.get("channel_id").and_then(|v| v.as_str()).unwrap_or("");
    if provider.is_empty() || channel_id.is_empty() {
        return (axum::http::StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"ok": false, "error": "缺少 provider 或 channel_id"}))).into_response();
    }
    let result = gateway::test_channel(&s.root, provider, channel_id).await;
    axum::Json(result).into_response()
}
#[cfg(test)]
mod compare_version_tests {
    use super::compare_versions;
    use std::cmp::Ordering;

    #[test]
    fn orders_versions() {
        assert_eq!(compare_versions("1.4.0", "1.3.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.4.0", "1.4.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.4.0", "1.4.1"), Ordering::Less);
        assert_eq!(compare_versions("v1.5.0", "1.4.9"), Ordering::Greater);
        assert_eq!(compare_versions("2.0.0", "1.99.99"), Ordering::Greater);
    }
}
