use crate::*;
use super::helpers::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use serde_json::json;

/// 面板登录（可关闭）：未设密码=不鉴权；设密码=API+页面需登录；/v1 下游不受影响。
#[tokio::test]
async fn panel_login_disabled_by_default() {
    let (router, _d) = test_router().await;
    // 未设 panel_password：/api/* 放行（关闭验证）
    let (status, j) = http_get(router, "/api/settings").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(j["ok"], true);
}

#[tokio::test]
async fn panel_login_enabled_blocks_api_until_login() {
    let (router, d) = test_router().await;
    // 设置密码（enable 鉴权）
    let (_, j) = http_post(router.clone(), "/api/settings", json!({"key": "panel_password", "value": "secret"})).await;
    assert_eq!(j["ok"], true, "set password: {:?}", j["error"]);

    // 未登录：/api/settings → 401 未登录
    let (status, j) = http_get(router.clone(), "/api/settings").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(j["error"], "未登录");

    // 密码错误 → 401 密码错误
    let (s, _) = http_post(router.clone(), "/api/login", json!({"password": "wrong"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // 正确登录 → 200 + Set-Cookie panel_session
    let resp = router
        .clone()
        .oneshot(
            Request::post("/api/login")
                .header("content-type", "application/json")
                .body(Body::from(json!({"password": "secret"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie.contains("panel_session"), "cookie: {cookie}");

    // 带 cookie 访问 /api/settings → 放行
    let (status, j) = http_get_with_cookie(router.clone(), "/api/settings", &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(j["ok"], true);

    // 登出 → 清 cookie → 再访问被拦
    let (s, _) = http_post(router.clone(), "/api/logout", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    let (status, _) = http_get(router.clone(), "/api/settings").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // /v1 下游客户端不受面板登录影响（用 API key，非 cookie）
    let (status, _) = http_get(router.clone(), "/v1/models").await;
    assert_ne!(status, StatusCode::UNAUTHORIZED, "/v1/models 不应被面板登录拦截");
    drop(d);
}

#[tokio::test]
async fn panel_login_me_reflects_state() {
    let (router, _d) = test_router().await;
    // 未启用：me 返回 enabled=false, authenticated=true（前端直接进）
    let (s, j) = http_get(router.clone(), "/api/me").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(j["enabled"], false);
    assert_eq!(j["authenticated"], true);

    // 启用未登录：enabled=true, authenticated=false
    http_post(router.clone(), "/api/settings", json!({"key": "panel_password", "value": "pw"})).await;
    let (_, j) = http_get(router, "/api/me").await;
    assert_eq!(j["enabled"], true);
    assert_eq!(j["authenticated"], false);
}
