//! myapi 网关主程序

//! myapi Rust 版（对照 web/app.py：单进程面板 + API + 静态）
mod adapters;
mod api;
mod ccswitch_import;
mod cli;
mod gateway;
mod gateway_logs;
mod protocol;
mod protocol_stream;
pub mod core {
    pub mod config;
    pub mod gateway_client;
    pub mod ir;
    pub mod model_catalog;
    pub mod probe;
    pub mod remote;
}

use axum::{
    extract::{Query, State},
    middleware,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;

#[derive(Clone)]
pub struct S {
    pub root: PathBuf,
    /// 网关运行时健康度（被动统计，学 LiteLLM cooldown）
    pub health: gateway::HealthMap,
    /// 黏性路由 pin 表（学 LiteLLM affinity，省 token）
    pub pins: gateway::PinStore,
    /// 限流计数（滑动窗口，防打爆上游）
    pub rates: gateway::RateStore,
    /// 响应缓存（相同请求返回缓存，省 token）
    pub cache: gateway::ResponseCacheStore,
}

impl S {
    /// 构造应用状态（main 和集成测试共用；测试传 tempdir 做 root）
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            health: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            pins: gateway::new_pin_store(),
            rates: gateway::new_rate_store(),
            cache: gateway::new_response_cache(),
        }
    }
}

/// 从 gateway.yaml 的 channels[].base_url 推断用到的 models.dev provider id。
/// 匹配规则：base_url 的主机名包含 provider id（如 "agnes.xxx.com" → agnes）。
/// 推断不出来就返回空 → sync 会全量同步（调用方可显式 --providers 覆盖）。
fn used_providers(root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(root.join("config").join("gateway.yaml")) else {
        return Vec::new();
    };
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut scan = |url: &str| {
        let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("");
        for p in ["agnes", "sensenova", "deepseek", "moonshotai", "zhipuai", "minimax", "stepfun", "siliconflow", "volcengine", "qwen", "openrouter", "openai", "anthropic", "google"] {
            if host.contains(p) && !out.iter().any(|x| x == p) {
                out.push(p.to_string());
            }
        }
    };
    // 结构：providers[].base_url + providers[].channels[].base_url
    if let Some(ps) = doc.get("providers").and_then(|v| v.as_sequence()) {
        for p in ps {
            if let Some(url) = p.get("base_url").and_then(|v| v.as_str()) {
                scan(url);
            }
            if let Some(chs) = p.get("channels").and_then(|v| v.as_sequence()) {
                for ch in chs {
                    if let Some(url) = ch.get("base_url").and_then(|v| v.as_str()) {
                        scan(url);
                    }
                }
            }
        }
    }
    out
}

/// 命令行入口（对照 myapi / agent-sync CLI）：
/// myapi check|models|list|apply [--config PATH]
/// 不带子命令时按 web 面板启动（向后兼容）
pub(crate) async fn maybe_cli(args: &[String]) -> bool {
    let first = args.iter().find(|a| !a.starts_with('-'));
    let cmd = match first {
        Some(v) => v.as_str(),
        None => return false,
    };
    if !matches!(
        cmd,
        "check"
            | "models"
            | "list"
            | "apply"
            | "doctor"
            | "sync"
            | "probe"
            | "model-info"
            | "catalog"
            | "import-ccswitch"
            | "status"
            | "settings"
            | "export"
            | "reload"
            | "help"
            | "selftest-memory"
    ) {
        return false;
    }
    let cfg = args
        .iter()
        .position(|a| a == "--config")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default();
    // --host h1,h2：中心下发选目标（只处理这些 host 的实例）
    let hosts_csv = args
        .iter()
        .position(|a| a == "--host")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default();
    let only_hosts: Vec<String> = if hosts_csv.is_empty() {
        vec![]
    } else {
        hosts_csv
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    // --db：cc-switch db 路径（import-ccswitch 用）
    let cc_db = args
        .iter()
        .position(|a| a == "--db")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default();
    let out = if cmd == "help" {
        serde_json::json!({"ok": true, "commands": {
            "check": "探测目标主机连通性 [--host h1,h2]",
            "models": "拉 myapi 模型列表",
            "list": "列出目标 agent 当前配置",
            "apply": "下发配置到 agent [--host h1,h2]",
            "doctor": "诊断环境与配置",
            "sync": "诊断+预览（执行用 apply）",
            "probe": "探测主机 [--host h1,h2]",
            "import-ccswitch": "导入 cc-switch provider 资产 --db <path> [--config <path>]",
            "status": "系统状态（健康/版本/uptime/存储形态）",
            "settings": "列出运行时配置（DB settings）",
            "export": "导出 YAML + 运行时配置为 JSON",
            "reload": "校验配置可读（不重启进程）",
            "help": "显示本帮助"
        }, "note": "Web 面板：http://127.0.0.1:<panel_port>/"})
    } else if cmd == "status" {
        serde_json::json!({"ok": true, "data": crate::monitoring::query_system_status(&root())})
    } else if cmd == "settings" {
        let items = crate::runtime_settings::list(&root()).unwrap_or_default();
        serde_json::json!({"ok": true, "settings": items.into_iter().map(|(k,v,t)|
                serde_json::json!({"key": k, "value": v, "updated_at": t})).collect::<Vec<_>>()})
    } else if cmd == "export" {
        let yaml_path = root().join("config").join("gateway.yaml");
        let yaml = api::read_yaml_json(&yaml_path);
        let settings = crate::runtime_settings::list(&root()).unwrap_or_default();
        serde_json::json!({"ok": true, "gateway_yaml": yaml,
                "runtime_settings": settings.into_iter().map(|(k,v,t)|
                    serde_json::json!({"key": k, "value": v, "updated_at": t})).collect::<Vec<_>>()})
    } else if cmd == "reload" {
        let yaml_ok = root().join("config").join("gateway.yaml").exists();
        let settings_ok = crate::runtime_settings::init_table(&root()).is_ok();
        let logs_ok = gateway_logs::init_table(&root()).is_ok();
        serde_json::json!({"ok": yaml_ok && settings_ok && logs_ok,
                "yaml": yaml_ok, "settings": settings_ok, "logs": logs_ok,
                "msg": "配置校验完成（CLI 不重启进程；Web 面板 /api/reload 同效）"})
    } else if cmd == "selftest-memory" {
        // 内存模式全链路自检（独立进程，env 在开连接前设置，避免并行竞争）
        // 用法：myapi selftest-memory（内部强制 MYAPI_LOG_STORAGE=memory）
        unsafe {
            std::env::set_var("MYAPI_LOG_STORAGE", "memory");
        }
        let tmp_root =
            std::env::temp_dir().join(format!("myapi-mem-selftest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_root);
        std::fs::create_dir_all(&tmp_root).expect("tempdir 失败");
        let r = tmp_root.clone();
        let storage = gateway_logs::LogStorage::from_env();
        let db_path = gateway_logs::db_path(&r);
        let init = gateway_logs::init_table(&r);

        // 1) 写 3 行：2 条成功 + 1 条失败，覆盖 status/error 分布
        let mk =
            |model: &str, status: u16, err: Option<&str>, in_tok: i64| gateway_logs::LogEntry {
                model: model.into(),
                request_model: None,
                provider: "mem-test".into(),
                channel: "mem-ch".into(),
                status,
                latency_ms: 42,
                ttft_ms: 12,
                input_tokens: Some(in_tok),
                output_tokens: Some(5),
                cache_read_tokens: None,
                cache_creation_tokens: None,
                downstream_key: None,
                error: err.map(|s| s.to_string()),
                app_type: Some("selftest".into()),
                session_id: None,
                is_stream: false,
            };
        gateway_logs::log_request(r.clone(), mk("mem-model-ok", 200, None, 10)).await;
        gateway_logs::log_request(
            r.clone(),
            mk("mem-model-err", 500, Some("mock upstream 500"), 10),
        )
        .await;
        gateway_logs::log_request(r.clone(), mk("mem-model-ok", 200, None, 20)).await;

        // 2) 明细查询跨连接一致性
        let recent = gateway_logs::query_recent(&r, 10).unwrap_or_default();
        let n = recent
            .get("data")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let found_ok = recent.to_string().contains("mem-model-ok");
        let found_err = recent.to_string().contains("mock upstream 500");

        // 3) 聚合查询（merge 明细 + 日表，不双计）
        let summary = gateway_logs::query_summary(&r).unwrap_or_default();
        let daily = gateway_logs::query_daily(&r, 7).unwrap_or_default();
        let summary_ok = !summary.get("error").is_some();
        let daily_ok = !daily.get("error").is_some();

        // 4) 插一条 3 天前的旧日志（模拟超期明细），再 rollup 裁剪
        //    用独立连接插入，顺便验证内存库跨连接可见
        {
            let old_ts = gateway_logs::iso_from_epoch_secs(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64
                    - 3 * 86400,
            );
            let c = rusqlite::Connection::open(&db_path).expect("内存库旧行连接失败");
            c.execute(
                    "INSERT INTO request_logs (ts, model, request_model, provider, channel, status, latency_ms, ttft_ms, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, downstream_key, error, app_type, session_id, is_stream)
                     VALUES (?1,'mem-old',NULL,'mem-test','mem-ch',200,10,5,1,1,NULL,NULL,NULL,NULL,'selftest',NULL,0)",
                    rusqlite::params![old_ts],
                ).expect("插入旧行失败");
        }
        let cfg = gateway_logs::RollupConfig {
            retain_days: 1,
            max_rows: 50000,
            interval_secs: 0,
        };
        let pruned = gateway_logs::rollup_and_prune(&r, &cfg).unwrap_or(0);
        let after_rollup = gateway_logs::query_recent(&r, 10).unwrap_or_default();
        let n_after = after_rollup
            .get("data")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let summary_after = gateway_logs::query_summary(&r).unwrap_or_default();
        let rollup_rows: i64 = {
            let c = rusqlite::Connection::open(&db_path).expect("rollup 查询连接失败");
            c.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get(0))
                .unwrap_or(0)
        };

        // 5) 新增一行验证裁剪后仍可写（锚点连接保持库存活）
        gateway_logs::log_request(r.clone(), mk("mem-after-rollup", 200, None, 5)).await;
        let after_new = gateway_logs::query_recent(&r, 10).unwrap_or_default();
        let new_found = after_new.to_string().contains("mem-after-rollup");

        // 6) 磁盘上不应产生 gateway-logs.db 文件（内存模式）
        let disk_file = r.join("config").join("gateway-logs.db");
        let no_disk = !disk_file.exists();
        let _ = std::fs::remove_dir_all(&tmp_root);

        let all_ok = storage == gateway_logs::LogStorage::Memory
            && init.is_ok()
            && n == 3
            && found_ok
            && found_err
            && summary_ok
            && daily_ok
            && pruned >= 1
            && n_after == 3
            && rollup_rows >= 1
            && new_found
            && no_disk;
        serde_json::json!({
            "ok": all_ok,
            "storage": format!("{:?}", storage),
            "db_path": db_path.to_string_lossy().to_string(),
            "init_ok": init.is_ok(),
            "rows_written": 4,
            "rows_recent": n,
            "found_ok_and_error": found_ok && found_err,
            "summary_ok": summary_ok,
            "daily_ok": daily_ok,
            "rollup_pruned": pruned,
            "rollup_daily_rows": rollup_rows,
            "rows_after_prune": n_after,
            "write_after_prune_ok": new_found,
            "no_disk_file": no_disk,
            "note": "内存库全链路：多行写入/明细/聚合/旧行跨连接可见/rollup裁剪/裁剪后再写/无落盘；进程退出即失"
        })
    } else if cmd == "check" {
        crate::cli::check_hosts(&cfg, &only_hosts).await
    } else if cmd == "models" {
        crate::cli::models(&cfg).await
    } else if cmd == "apply" {
        crate::cli::apply_hosts(&cfg, false, &[], &only_hosts).await
    } else if cmd == "doctor" {
        crate::cli::doctor(&cfg).await
    } else if cmd == "probe" {
        crate::cli::probe(&cfg, &hosts_csv)
    } else if cmd == "model-info" {
        // 查 models.dev 模型目录：接入新模型时自动补 capabilities/上下文/输出上限
        // 用法：myapi model-info <model>
        let model = args
            .iter()
            .skip_while(|a| *a != "model-info")
            .nth(1)
            .cloned()
            .unwrap_or_default();
        crate::cli::model_info(&model).await
    } else if cmd == "catalog" {
        // 同步 models.dev 模型目录（index → 分片 → sqlite，hash 增量 + ETag）
        // 用法：myapi catalog [--sync] [--providers agnes,sensenova]
        //   不带 --providers 时只同步 gateway.yaml 里实际用到的 provider（弱网按需）
        //   不带 --sync 时打印当前库统计
        let do_sync = args.iter().any(|a| a == "--sync");
        if do_sync {
            let only: Vec<String> = args
                .iter()
                .position(|a| a == "--providers")
                .and_then(|i| args.get(i + 1))
                .map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
                .unwrap_or_else(|| used_providers(&root()));
            match crate::core::model_catalog::sync(&only).await {
                Ok(r) => serde_json::json!({"ok": true, "report": r}),
                Err(e) => serde_json::json!({"ok": false, "error": e}),
            }
        } else {
            let n: i64 = rusqlite::Connection::open(
                crate::core::model_catalog::db_path())
                .and_then(|c| {
                    // WAL 模式下数据可能在 -wal 里：先 checkpoint 再统计
                    let _ = c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                    c.query_row("SELECT COUNT(*) FROM model_catalog", [], |r| r.get(0))
                })
                .unwrap_or(0);
            serde_json::json!({"ok": true, "models_stored": n, "hint": "myapi catalog --sync 同步目录"})
        }
    } else if cmd == "import-ccswitch" {
        // 一次性导入 cc-switch 的 provider 资产 → gateway.yaml
        // 用法：myapi import-ccswitch --db <cc-switch.db路径> [--config gateway.yaml路径]
        let yaml_path = if cfg.is_empty() {
            root().join("config").join("gateway.yaml")
        } else {
            PathBuf::from(&cfg)
        };
        if cc_db.is_empty() {
            serde_json::json!({"ok": false, "error": "缺少 --db 参数（cc-switch 的 cc-switch.db 路径）"})
        } else {
            match crate::ccswitch_import::import_from_db(&cc_db) {
                Ok(providers) => {
                    let n = providers.len();
                    match crate::ccswitch_import::merge_into_yaml(&yaml_path, &providers) {
                        Ok(added) => serde_json::json!({"ok": true,
                                "imported": n, "added": added, "skipped": n - added,
                                "note": format!("已导入 {} 个 provider 到 {}（去重后新增 {} 个）", n, yaml_path.display(), added)}),
                        Err(e) => serde_json::json!({"ok": false, "error": e}),
                    }
                }
                Err(e) => serde_json::json!({"ok": false, "error": e}),
            }
        }
    } else if cmd == "sync" {
        // 交互式 TUI 向导在 Rust 版由 web 面板承担；CLI sync 输出诊断+预览，执行用 apply
        let doc = crate::cli::doctor(&cfg).await;
        let chk = crate::cli::check(&cfg).await;
        serde_json::json!({"ok": true,
                "note": "Rust 版的交互式同步入口是 web 面板（无子命令启动）。CLI sync 给出诊断与预览，确认后请执行 apply。",
                "doctor": doc, "preview": chk})
    } else {
        crate::cli::list(&cfg)
    };
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    true
}

// 构建应用 Router（main 和集成测试共用；集成测试用 oneshot 真打端点）
macro_rules! gateway_section_handler {
    ($get:ident, $post:ident, $section:literal) => {
        async fn $get(State(s): State<S>) -> axum::Json<Value> {
            let v = read_gateway_section(&s.root, $section);
            let arr = if v.is_null() { Value::Array(vec![]) } else { v };
            axum::Json(serde_json::json!({ $section: arr }))
        }
        async fn $post(State(s): State<S>, Json(payload): Json<Value>) -> axum::response::Response {
            let val = payload.get($section).cloned().unwrap_or(Value::Null);
            if val.is_null() {
                return axum::Json(serde_json::json!({"ok": false, "error": format!("缺 {} 段", $section)})).into_response();
            }
            match write_gateway_section(&s.root, $section, val) {
                Ok(_) => axum::Json(serde_json::json!({"ok": true})).into_response(),
                Err(e) => axum::Json(serde_json::json!({"ok": false, "error": e.to_string()})).into_response(),
            }
        }
    };
}

gateway_section_handler!(get_providers, post_providers, "providers");
gateway_section_handler!(get_routing, post_routing, "routing");
gateway_section_handler!(get_proxypools, post_proxypools, "proxy_pools");

/// 面板登录中间件（可关闭）：panel_password 空=不鉴权。
/// 公开路径：/health、/v1/*（下游客户端，用 API key）、/api/login|logout|me。
/// 其他（/api/*、/stats/*、页面）需登录：未登录页面→302 /login；API→401。
async fn require_panel_login(
    State(s): State<S>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path().to_string();
    let is_public = path == "/health"
        || path.starts_with("/v1/")
        || matches!(path.as_str(), "/api/login" | "/api/logout" | "/api/me");
    if is_public {
        return next.run(req).await;
    }
    let pw = runtime_settings::get_or(&s.root, KEY_PANEL_PASSWORD, DEFAULT_PANEL_PASSWORD);
    if pw.trim().is_empty() {
        return next.run(req).await;
    }
    let cookie = req
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok());
    let authed = panel_auth::extract_from_cookie(cookie)
        .as_deref()
        .map(|t| panel_auth::verify_token(&pw, t))
        .unwrap_or(false);
    if authed {
        return next.run(req).await;
    }
    // 未登录：页面（HTML）→ 302 /login；API → 401
    let is_html = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|a| a.contains("text/html"))
        .unwrap_or(false);
    if is_html {
        return (axum::http::StatusCode::FOUND, [(axum::http::header::LOCATION, "/login")])
            .into_response();
    }
    (axum::http::StatusCode::UNAUTHORIZED, axum::Json(json!({"ok": false, "error": "未登录"})))
        .into_response()
}

pub fn build_router(state: S) -> Router {
    Router::new()
        .route("/api/login", post(post_login))
        .route("/api/logout", post(post_logout))
        .route("/api/me", get(get_me))
        .route("/api/config", get(get_config).post(post_config))
 .route("/api/config/export", get(get_config_export))
.route("/api/settings", get(get_settings).post(post_settings))
 .route("/api/settings/reset", post(post_settings_reset))
 .route("/api/reload", post(post_reload))
 .route("/api/system/status", get(get_system_status))
 .route("/api/storage/status", get(get_storage_status))
        .route("/api/tokens", get(get_tokens).post(post_token).put(put_token).delete(delete_token))
        // ---- 网关配置：读写 gateway.yaml（热加载即时生效）----
        .route("/api/providers", get(get_providers).post(post_providers))
        .route("/api/providers/fetch-models", post(fetch_upstream_models_handler))
        .route("/api/providers/upstream-models", post(detect_upstream_models_handler))
        .route("/api/providers/apply-upstream-models", post(apply_upstream_models_handler))
        .route("/api/channels/test", post(test_channel_handler))
        .route("/api/routing", get(get_routing).post(post_routing))
        .route("/api/model-routes", get(get_model_routes).post(post_model_routes))
        .route("/api/model-routes/status", get(get_model_route_status))
        .route("/api/proxypools", get(get_proxypools).post(post_proxypools))
        .route("/api/mcp", get(get_mcp).put(put_mcp))
        .route("/api/deploy/instances", get(get_deploy_instances).put(put_deploy_instances))
        .route("/api/deploy/nginx-conf", get(get_nginx_conf))
        .route("/api/deploy/sync-db", post(sync_db_handler))
        .route("/api/sync/config", get(get_sync_config))
        .route("/api/sync/check", post(post_sync_check))
        .route("/api/apply", post(post_apply))
        .route("/api/adapters", get(|| async { axum::Json(serde_json::json!({"ok": true, "names": api::get_adapters_info().get("names").cloned().unwrap_or_default(), "hosts": api::get_adapters_info().get("hosts").cloned().unwrap_or_default(), "adapter_instances": api::get_adapters_info().get("adapter_instances").cloned().unwrap_or_default(), "targets": api::get_adapters_info().get("targets").cloned().unwrap_or_default(), "strategies": api::get_adapters_info().get("strategies").cloned().unwrap_or_default()})) }))
        .route("/api/probe", post(post_probe))
        .route("/api/probe/cache", get(get_probe_cache).post(post_probe_cache))
        .route("/api/model-info", get(get_model_info))
        .route("/api/update/check", get(get_update_check))
        .route("/api/version", get(|| async { let v = api::get_version(); axum::Json(serde_json::json!({"ok": true, (crate::adapters::DEFAULT_PROVIDER_ID): v.get(crate::adapters::DEFAULT_PROVIDER_ID).cloned().unwrap_or_default(), "agent_sync": v.get("agent_sync").cloned().unwrap_or_default(), "adapters": v.get("adapters").cloned().unwrap_or_default()})) }))
        .route("/api/run", post(post_run))
        // ---- 网关面（/v1，OpenAI 兼容）：转发上游 ----
        .route("/v1/models", get(gateway_models))
        .route("/v1/chat/completions", post(gateway_chat))
        .route("/v1/embeddings", post(gateway_embeddings))
        .route("/v1/messages", post(gateway_messages))
        .route("/v1/responses", post(gateway_responses))
        .route("/v1/completions", post(gateway_chat)) // legacy 端点：同一 handler（OpenAI 兼容）
        .route("/v1/logs", get(gateway_logs))
        .route("/v1/stats", get(gateway_stats))
        // ---- 仪表盘/日志页真实数据源 ----
        .route("/api/logs", get(api_logs))
        .route("/api/system-logs", get(api_system_logs))
        .route("/stats/summary", get(stats_summary))
        .route("/stats/providers", get(stats_providers))
        .route("/stats/trend", get(stats_trend))
        .route("/stats/daily", get(stats_daily))
 .route("/stats/errors", get(stats_errors))
 .route("/stats/latency", get(stats_latency))
        .route("/health", get(health))
        .route("/v1/health/upstream", get(gateway_health_upstream))
        .fallback_service(ServeDir::new(root().parent().unwrap_or(&root()).join("web").join("dist")))
        .layer(middleware::from_fn_with_state(state.clone(), require_panel_login))
        .layer(CorsLayer::permissive()) // 跨域：前端/浏览器调网关（个人网关内网用，permissive）
        .with_state(state)
}

#[tokio::main]
pub(crate) async fn main() {
    monitoring::init_started_at();
    if maybe_cli(&std::env::args().skip(1).collect::<Vec<_>>()).await {
        return;
    }
    let state = S::new(root());
    // 日志存储形态提示（file=裸盘持久 / memory=内存重启即失）
    gateway_logs::sys_log("info", "startup", &format!("存储形态: {:?}", gateway_logs::LogStorage::from_env()));
    // 网关请求日志表（幂等）
    if let Err(e) = gateway_logs::init_table(&state.root) {
        eprintln!("[gateway-logs] 建表失败: {}", e); // 启动早期 runtime_root 未设，直打 stderr
    }
    // 运行时配置表（幂等，DB 旋钮与 YAML 分离）
    if let Err(e) = runtime_settings::init_table(&state.root) {
        eprintln!("[runtime-settings] 建表失败: {}", e); // 启动早期 runtime_root 未设，sys_log 无法入库，直打 stderr
    }
    // 首次启动无 gateway.yaml → 自动生成默认模板（不覆盖已有文件）
    gateway::ensure_default_gateway_yaml(&state.root);
    // 命名模型链运行时状态：设置持久化 root 并从磁盘播种（健康样本/评分/决策跨重启保留）
    gateway::set_runtime_root(state.root.clone());
    gateway::seed_scored_order();
    gateway::seed_decisions();
    gateway::seed_from_disk(&state.health).await;
    // 主动模型质量探测（默认关闭，需在 model_routes 里 probe.enabled=true）
    gateway::spawn_model_probe(
        Arc::new(gateway::load_config(&state.root)),
        state.health.clone(),
    );
    // 启动时 rollup 一次（裁剪超期明细 → 日聚合，学 cc-switch rollup_and_prune）
    {
        // 混合方案：运行时参数 DB 优先（前端 Config 页可改），env 兜底
        let cfg = gateway_logs::RollupConfig::from_runtime(&state.root);
        match gateway_logs::rollup_and_prune(&state.root, &cfg) {
            Ok(n) if n > 0 => gateway_logs::sys_log("info", "rollup", &format!("启动裁剪 {} 条超期明细", n)),
            Ok(_) => {}
            Err(e) => gateway_logs::sys_log("error", "rollup", &format!("启动失败: {}", e)),
        }
        // 周期 rollup 后台任务（间隔 DB 可配，默认 3600s=1h，0=禁用）
        gateway_logs::spawn_periodic_rollup(state.root.clone(), cfg);
    }
    // 黏性路由 janitor：定时清过期 pin + 超容量 LRU 淘汰（学 new-api Channel Affinity WithJanitor）
    gateway::spawn_pin_janitor(state.pins.clone(), state.root.clone());
    let listen = crate::runtime_settings::get_or(&state.root, crate::runtime_settings::KEY_PANEL_LISTEN, "127.0.0.1");
    let app = build_router(state);
    let addr = format!("{}:{}", listen, api::gateway_cfg().panel_port);
    gateway_logs::sys_log("info", "startup", &format!("myapi-rs 已启动 → http://{}", addr));
    axum::serve(
        tokio::net::TcpListener::bind(&addr)
            .await
            .expect("bind 失败"),
        app,
    )
    .await
    .expect("serve");
}

mod handlers;
pub(crate) use handlers::*;
mod proto_endpoints;
pub(crate) use proto_endpoints::*;
mod config_io;
pub(crate) use config_io::*;
mod runtime_settings;
pub(crate) use runtime_settings::*;
mod panel_auth;
pub(crate) use panel_auth::*;
mod monitoring;
pub(crate) use monitoring::*;

// ==================== HTTP 集成测试（axum oneshot 真打端点 + tempfile 隔离 root）====================
#[cfg(test)]
mod tests;
