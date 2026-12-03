//! repetition_retry（reasoning 退化 → 丢弃整条响应 → 换模型重试）
#![allow(unused_imports)]
use super::*;
use super::helpers::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tempfile::TempDir;
use serde_json::json;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::{method, path}};

fn degenerate_sse() -> String {
    let mut out = String::new();
    for _ in 0..40 {
        out.push_str("data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"好。执行。OK。\"}}]}\n\n");
    }
    out.push_str("data: [DONE]\n\n");
    out
}

fn clean_sse() -> String {
    concat!(
        "data: {\"id\":\"clean-1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"先检查输入，再验证结果。\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"clean answer\"}}]}\n\n",
        "data: [DONE]\n\n"
    ).to_string()
}

fn write_config(root: &std::path::Path, base_url: &str, channels: Value, extra: Value) {
    let mut cfg = json!({
        "listen": 0,
        "sticky": {"enabled": false},
        "retry": {"max_retries": 3, "retry_on_status": []},
        "repetition": {
            "enabled": true,
            "window": 512,
            "max_repeats": 6,
            "probe_tokens": 512,
            "action": "terminate"
        },
        "providers": [{
            "name": "mock-provider",
            "base_url": base_url,
            "disabled": false,
            "headers": {},
            "keys": [{"name": "主", "api-key": "sk-test"}],
            "channels": channels,
        }],
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    std::fs::create_dir_all(root.join("config")).unwrap();
    api::write_yaml_json(&root.join("config").join("gateway.yaml"), &inject_routes(cfg)).unwrap();
}

async fn post_stream(state: &S, model: &str) -> (StatusCode, String) {
    let payload = json!({"model": model, "stream": true, "messages": [{"role": "user", "content": "hi"}]});
    let resp = gateway::forward_chat(
        &state.root, &state.health, &state.pins, &state.rates, None, payload, &state.cache, None,
        None,
    ).await;
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn degenerate_explicit_model_uses_fallback_and_never_retries_same_model() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(wiremock::matchers::body_partial_json(json!({"model": "loop-model"})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(degenerate_sse()))
        .expect(1)
        .mount(&upstream).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(wiremock::matchers::body_partial_json(json!({"model": "clean-model"})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(clean_sse()))
        .expect(1)
        .mount(&upstream).await;

    let dir = TempDir::new().unwrap();
    let channels = json!([
        {"id": "loop-a", "name": "loop-a", "key_name": "主", "models": [{"name": "loop-model"}]},
        {"id": "loop-b", "name": "loop-b", "key_name": "主", "models": [{"name": "loop-model"}]},
        {"id": "clean", "name": "clean", "key_name": "主", "models": [{"name": "clean-model"}]},
    ]);
    write_config(dir.path(), &format!("{}/v1", upstream.uri()), channels, json!({
        "model_routes": {"chain-name": {
            "strategy": "fallback",
            "candidates": [{"model": "loop-model", "priority": 100}, {"model": "clean-model", "priority": 90}]
        }}
    }));
    let state = S::new(dir.path().to_path_buf());

    let (status, body) = post_stream(&state, "chain-name").await;
    assert_eq!(status, StatusCode::OK, "应换到 clean-model: {body}");
    assert!(body.contains("clean answer"), "应返回干净响应: {body}");
    assert!(!body.contains("好。执行。OK。"), "循环字节不能到客户端: {body}");

    let reqs = upstream.received_requests().await.unwrap();
    let models: Vec<String> = reqs.iter().map(|r| {
        serde_json::from_slice::<Value>(&r.body).unwrap()["model"].as_str().unwrap().to_string()
    }).collect();
    assert_eq!(models, vec!["loop-model".to_string(), "clean-model".to_string()],
        "退化模型只能试一次，同模型第二通道必须跳过: {models:?}");
}

#[tokio::test]
async fn degenerate_auto_model_skips_same_model_channels() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(wiremock::matchers::body_partial_json(json!({"model": "loop-model"})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(degenerate_sse()))
        .expect(1)
        .mount(&upstream).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(wiremock::matchers::body_partial_json(json!({"model": "clean-model"})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(clean_sse()))
        .expect(1)
        .mount(&upstream).await;

    let dir = TempDir::new().unwrap();
    let channels = json!([
        {"id": "loop-a", "name": "loop-a", "key_name": "主", "models": [{"name": "loop-model"}]},
        {"id": "loop-b", "name": "loop-b", "key_name": "主", "models": [{"name": "loop-model"}]},
        {"id": "clean", "name": "clean", "key_name": "主", "models": [{"name": "clean-model"}]},
    ]);
    write_config(dir.path(), &format!("{}/v1", upstream.uri()), channels, json!({
        "model_routes": {"chain-name": {
            "strategy": "fallback",
            "candidates": [{"model": "loop-model", "priority": 100}, {"model": "clean-model", "priority": 90}]
        }}
    }));
    let state = S::new(dir.path().to_path_buf());

    let (status, body) = post_stream(&state, "chain-name").await;
    assert_eq!(status, StatusCode::OK, "链应换到干净模型: {body}");
    assert!(body.contains("clean answer"));
    assert!(!body.contains("好。执行。OK。"));
    assert_eq!(upstream.received_requests().await.unwrap().len(), 2, "loop-model 不应被同模型重试");
}

#[tokio::test]
async fn degenerate_model_without_alternative_returns_502_without_same_model_retry() {
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(wiremock::matchers::body_partial_json(json!({"model": "loop-model"})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(degenerate_sse()))
        .expect(1)
        .mount(&upstream).await;

    let dir = TempDir::new().unwrap();
    let channels = json!([
        {"id": "loop-a", "name": "loop-a", "key_name": "主", "models": [{"name": "loop-model"}]},
        {"id": "loop-b", "name": "loop-b", "key_name": "主", "models": [{"name": "loop-model"}]},
    ]);
    write_config(dir.path(), &format!("{}/v1", upstream.uri()), channels, json!({}));
    let state = S::new(dir.path().to_path_buf());

    let (status, body) = post_stream(&state, "loop-model").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(body.contains("已拒绝重复尝试退化模型"), "应明确说明没有换模型重试: {body}");
    assert_eq!(upstream.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn sanitize_repairs_empty_identity_without_breaking_argument_deltas() {
    let upstream = MockServer::start().await;
    let sse = concat!(
        "data: {\"id\":\"resp-1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"\",\"name\":\"\",\"arguments\":\"{\\\"command\\\":\\\"ls\\\"}\"}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"arguments\":\"}\"}]}}]}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(sse))
        .expect(1)
        .mount(&upstream).await;

    let dir = TempDir::new().unwrap();
    let channels = json!([
        {"id": "ch1", "name": "ch1", "key_name": "主", "models": [{"name": "tool-model"}]},
    ]);
    write_config(dir.path(), &format!("{}/v1", upstream.uri()), channels, json!({
        "repetition": {"enabled": false},
        "sanitize": {
            "enabled": true,
            "repair_tool_identity": true,
            "repair_truncated_json": false,
            "on_unrepairable": "reject"
        }
    }));
    let state = S::new(dir.path().to_path_buf());

    let (status, body) = post_stream(&state, "tool-model").await;
    assert_eq!(status, StatusCode::OK, "整流不应把正常 arguments delta 拒绝掉: {body}");
    assert!(body.contains("resp-1-0"), "应合成稳定 id: {body}");
    assert!(body.contains("\"name\":\"bash\""), "应推断工具名: {body}");
    assert!(!body.contains("upstream_malformed"), "不应产生整流错误: {body}");
}
