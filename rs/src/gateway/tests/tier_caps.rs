//! tier_caps（按主题拆分）——保留通用能力检测/上下文后缀测试，删除档位（auto/pro/flash）相关。
#![allow(unused_imports)]
use super::*;
use super::helpers::*;
use std::sync::Arc;
use serde_json::json;

#[test]
fn strip_1m_suffix_strips_marker() {
    assert_eq!(strip_1m_suffix("auto[1M]"), "auto");
    assert_eq!(strip_1m_suffix("auto[1m]"), "auto");
    assert_eq!(strip_1m_suffix("flash[1M]"), "flash");
    assert_eq!(strip_1m_suffix("auto"), "auto");
    assert_eq!(strip_1m_suffix("gpt-5[1M]"), "gpt-5");
    assert_eq!(strip_1m_suffix(""), "");
}

#[test]
fn trailing_user_turn_stops_at_last_assistant() {
    // 历史轮带图，当前轮纯文本
    let msgs = vec![
        serde_json::json!({"role":"user","content":[
            {"type":"text","text":"a"},{"type":"image_url","image_url":{"url":"x"}}]}),
        serde_json::json!({"role":"assistant","content":"ok"}),
        serde_json::json!({"role":"user","content":"hi"}),
    ];
    let cur = trailing_user_turn(&msgs);
    assert_eq!(cur.len(), 1, "当前轮=最后 assistant 之后的全部 user 消息");
    // 历史轮带图、当前轮不带图 → 无硬需求（历史媒体不 pin 住能力选择）
    assert!(detect_required_caps(&serde_json::json!({"messages": msgs.clone()})).is_empty(),
        "历史轮带图、当前轮不带图 → 无硬需求");
    // 当前轮带图 → 有 vision 硬需求
    let msgs2 = vec![msgs[0].clone(), msgs[1].clone(), serde_json::json!({"role":"user","content":[
        {"type":"text","text":"看这图"},{"type":"image_url","image_url":{"url":"y"}}]})];
    assert_eq!(detect_required_caps(&serde_json::json!({"messages": msgs2})), vec!["vision"]);
}

#[test]
fn strip_history_media_only_touches_history() {
    let mut msgs = vec![
        serde_json::json!({"role":"user","content":[
            {"type":"text","text":"旧图"},{"type":"image_url","image_url":{"url":"x"}}]}),
        serde_json::json!({"role":"assistant","content":"已看"}),
        serde_json::json!({"role":"user","content":[
            {"type":"text","text":"当前"},{"type":"image_url","image_url":{"url":"y"}}]}),
    ];
    let n = strip_history_media(&mut msgs, "vision");
    assert_eq!(n, 1, "只替换历史轮那张图");
    let hist = msgs[0].get("content").and_then(|v| v.as_array()).unwrap();
    assert_eq!(hist[0].get("text").and_then(|v| v.as_str()), Some("旧图"));
    assert_eq!(hist[1].get("text").and_then(|v| v.as_str()),
        Some("[image omitted: model does not support vision]"));
    // 当前轮原样不动
    let cur = msgs[2].get("content").and_then(|v| v.as_array()).unwrap();
    assert_eq!(cur.len(), 2);
    assert_eq!(cur[1].get("type").and_then(|v| v.as_str()), Some("image_url"));
}
