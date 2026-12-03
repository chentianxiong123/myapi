//! 监测端点 HTTP 集成测试（oneshot 真打 router + tempfile 隔离 root）
//! 全部 mock/local，不碰真实上游、不造假
#![allow(unused_imports)]
use super::*;
use super::helpers::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;
use tempfile::TempDir;
use serde_json::json;

#[tokio::test]
async fn system_status_returns_healthy_and_real_version() {
    let (router, _d) = test_router().await;
    let (status, j) = http_get(router, "/api/system/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(j["ok"], true);
    assert_eq!(j["status"], "healthy");
    assert!(j["uptime_secs"].as_u64().is_some());
    assert_eq!(j["version"]["myapi"], env!("CARGO_PKG_VERSION"));
    assert!(j["rollup"]["retain_days"].as_i64().is_some());
}

#[tokio::test]
async fn storage_status_returns_zero_rows_on_empty_db() {
    let (router, _d) = test_router().await;
    let (status, j) = http_get(router, "/api/storage/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(j["ok"], true);
    assert_eq!(j["data"]["log_db"]["rows"], 0);
    assert_eq!(j["data"]["retain_days"], 30);
}

#[tokio::test]
async fn errors_and_latency_return_empty_not_fake_on_no_data() {
    let (router, _d) = test_router().await;
    let (s1, j1) = http_get(router.clone(), "/stats/errors?hours=24").await;
    let (s2, j2) = http_get(router, "/stats/latency?hours=24").await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(s2, StatusCode::OK);
    // 空库 → buckets 空数组，不造假
    assert_eq!(j1["buckets"].as_array().map(|a| a.len()), Some(0));
    assert_eq!(j2["total"], 0);
    assert_eq!(j2["buckets"].as_array().map(|a| a.len()), Some(6)); // 固定 6 个桶但计数 0
}

#[tokio::test]
async fn errors_and_latency_aggregate_real_logs() {
    let (router, d) = test_router().await;
    // 写 2 条真日志：1 成功 + 1 失败
    for (model, status) in [("ok-model", 200u16), ("err-model", 500)] {
        gateway_logs::log_request(d.path().to_path_buf(), gateway_logs::LogEntry {
            model: model.into(), request_model: None,
            provider: "p".into(), channel: "c".into(),
            status, latency_ms: 250, ttft_ms: 10,
            input_tokens: Some(5), output_tokens: Some(3),
            cache_read_tokens: None, cache_creation_tokens: None,
            downstream_key: None, error: if status >= 500 { Some("mock err".into()) } else { None },
            app_type: None, session_id: None, is_stream: false,
        }).await;
    }
    let (_, j1) = http_get(router.clone(), "/stats/errors?hours=24").await;
    let (_, j2) = http_get(router, "/stats/latency?hours=24").await;
    let buckets = j1["buckets"].as_array().unwrap();
    assert!(buckets.iter().any(|b| b["bucket"] == "2xx" && b["count"] == 1));
    assert!(buckets.iter().any(|b| b["bucket"] == "5xx" && b["count"] == 1));
    assert_eq!(j1["top_errors"][0]["count"], 1);
    assert_eq!(j1["top_errors"][0]["error"], "mock err");
    assert_eq!(j2["total"], 2);
    // 250ms 落在 100-500ms 桶
    assert!(j2["buckets"].as_array().unwrap().iter().any(|b| b["label"] == "100-500ms" && b["count"] == 2));
    assert_eq!(j2["avg_ms"], 250.0);
}

#[tokio::test]
async fn reload_and_export_work() {
    let (router, d) = test_router().await;
    // 写一份 gateway.yaml（reload 校验可读）
    write_gateway_yaml(d.path(), "http://127.0.0.1:9999/v1", one_channel("c", "m"));
    let (s1, j1) = http_post(router.clone(), "/api/reload", json!({})).await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(j1["ok"], true);
    assert_eq!(j1["yaml"], true);

    // 写一条运行时配置 → export 应包含
    let (s2, j2) = http_post(router.clone(), "/api/settings", json!({"key": "log_retention_days", "value": "7"})).await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(j2["ok"], true, "settings POST error: {:?}", j2["error"]);

    let (s3, j3) = http_get(router, "/api/config/export").await;
    assert_eq!(s3, StatusCode::OK);
    assert_eq!(j3["ok"], true);
    let settings = j3["runtime_settings"].as_array().unwrap();
    assert!(settings.iter().any(|x| x["key"] == "log_retention_days" && x["value"] == "7"));
}

#[tokio::test]
async fn settings_get_returns_metadata_with_safe_defaults() {
    let (router, _d) = test_router().await;
    let (status, j) = http_get(router, "/api/settings").await;
    assert_eq!(status, StatusCode::OK);
    let items = j["items"].as_array().unwrap();
    assert!(items.len() >= 3);
    // 无 DB 设置时用默认值（安全默认，不造假）
    let ret = items.iter().find(|x| x["key"] == "log_retention_days").unwrap();
    assert_eq!(ret["value"], "30");
    assert_eq!(ret["default"], "30");
}

#[tokio::test]
async fn settings_post_empty_key_rejected() {
    let (router, _d) = test_router().await;
    let (status, j) = http_post(router, "/api/settings", json!({"key": "", "value": "x"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(j["ok"], false);
    assert!(j["error"].as_str().unwrap().contains("key"));
}

#[tokio::test]
async fn settings_reset_restores_defaults() {
    let (router, _d) = test_router().await;
    // 写两项自定义值
    let (_, j) = http_post(router.clone(), "/api/settings", json!({"key": "log_retention_days", "value": "7"})).await;
    assert_eq!(j["ok"], true, "write: {:?}", j["error"]);
    let (_, j) = http_post(router.clone(), "/api/settings", json!({"key": "header_passthrough", "value": "*"})).await;
    assert_eq!(j["ok"], true, "write: {:?}", j["error"]);

    // 恢复默认设置 → 清空
    let (s, j) = http_post(router.clone(), "/api/settings/reset", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(j["ok"], true, "reset: {:?}", j["error"]);
    assert!(j["cleared"].as_u64().unwrap() >= 2, "cleared: {:?}", j["cleared"]);

    // 全部回落到默认值
    let (_, j) = http_get(router, "/api/settings").await;
    let items = j["items"].as_array().unwrap();
    assert!(!items.is_empty());
    for it in items {
        assert_eq!(it["value"], it["default"], "key {} 未回落默认", it["key"]);
    }
}

#[tokio::test]
async fn update_check_default_unconfigured_and_disable() {
    let (router, _d) = test_router().await;
    // 默认：无地址 → configured:false（不查远端）
    let (s, j) = http_get(router.clone(), "/api/update/check").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(j["ok"], true);
    assert_eq!(j["enabled"], true);
    assert_eq!(j["configured"], false);
    assert!(j["current"].as_str().unwrap().len() > 0);

    // 关掉开关 → enabled:false（手动检查也不查）
    let (_, j) = http_post(router.clone(), "/api/settings", json!({"key": "update_check_enabled", "value": "false"})).await;
    assert_eq!(j["ok"], true, "disable: {:?}", j["error"]);
    let (_, j) = http_get(router, "/api/update/check").await;
    assert_eq!(j["enabled"], false);
}
