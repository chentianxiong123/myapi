//! 思考桥（Messages ↔ Responses）：跨协议搬运 OpenAI Responses 的 reasoning item。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/reasoning_bridge.rs`，
//! MIT License, Copyright (c) 2025 Jason Young）。
//!
//! # 为什么需要它
//!
//! Anthropic Messages 协议没有承载 OpenAI Responses `reasoning` item 的字段。
//! 要让**无状态工具循环**无损（客户端把 assistant 消息原样回放），就把 reasoning item
//! 编码进 Anthropic 的 thinking signature / redacted_thinking data 里，回放时再解出来。
//!
//! # 白名单为什么永久保留
//!
//! 只搬运 Responses input schema 接受的字段（`encrypted_content` 是无状态回放载荷，
//! `id`/`summary` 是被接受的上下文）。后端会不断给 reasoning item 增加**仅输出**字段
//! （官方 Codex 后端 2026-10-03 加了 `status`），一旦回放进 input 就会被当未知参数拒绝——
//! 所以存和取两侧用**同一份白名单**。且解包时要**永远**按白名单过滤：
//! 约束出现之前写入的历史信封里还带着那些原始输出字段。
//!
//! # 与本项目既有归一化的关系
//!
//! `protocol::reasoning.rs` 的归一化解决的是**字段名方言**（`reasoning` vs `reasoning_content`）；
//! 本模块解决的是**跨协议无损回放**（Responses 独有语义不能被 chat 化丢掉）。两者互补。

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

/// 信封前缀（版本化，便于将来换格式时区分）
pub(crate) const OPENAI_REASONING_ITEM_PREFIX: &str = "myapi-openai-reasoning-v1:";

/// 回放时可安全送回的字段（存/取两侧同一份白名单）
const REPLAYABLE_REASONING_FIELDS: &[&str] = &["type", "id", "summary", "encrypted_content"];

/// 按白名单过滤 reasoning item
fn sanitize_reasoning_item(item: &Value) -> Value {
    let mut sanitized = serde_json::Map::new();
    for field in REPLAYABLE_REASONING_FIELDS {
        if let Some(value) = item.get(*field) {
            sanitized.insert((*field).to_string(), value.clone());
        }
    }
    Value::Object(sanitized)
}

/// reasoning item 的摘要文本
pub(crate) fn reasoning_summary_text(item: &Value) -> String {
    item.get("summary")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("summary_text" | "reasoning_text")
            )
            .then(|| part.get("text").and_then(Value::as_str))
            .flatten()
        })
        .collect::<Vec<_>>()
        .join("")
}

/// reasoning item → 信封字符串
pub(crate) fn encode_openai_reasoning_item(item: &Value) -> Option<String> {
    if item.get("type").and_then(Value::as_str) != Some("reasoning") {
        return None;
    }
    let bytes = serde_json::to_vec(&sanitize_reasoning_item(item)).ok()?;
    Some(format!(
        "{OPENAI_REASONING_ITEM_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(bytes)
    ))
}

/// 信封字符串 → reasoning item（按白名单过滤）
pub(crate) fn decode_openai_reasoning_item(encoded: &str) -> Option<Value> {
    let payload = encoded.strip_prefix(OPENAI_REASONING_ITEM_PREFIX)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let item: Value = serde_json::from_slice(&bytes).ok()?;
    (item.get("type").and_then(Value::as_str) == Some("reasoning"))
        .then(|| sanitize_reasoning_item(&item))
}

/// Responses reasoning item → Anthropic thinking 块
///
/// 有 `encrypted_content`（无状态回放载荷）时：
/// - 有摘要文本 → `thinking` 块，signature 放信封
/// - 无摘要文本 → `redacted_thinking` 块，data 放信封
/// 无密文时：只放摘要文本（无签名）。
pub(crate) fn anthropic_block_from_openai_reasoning_item(item: &Value) -> Option<Value> {
    if item.get("type").and_then(Value::as_str) != Some("reasoning") {
        return None;
    }
    let text = reasoning_summary_text(item);
    let has_encrypted = item
        .get("encrypted_content")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty());

    if has_encrypted {
        let envelope = encode_openai_reasoning_item(item)?;
        if text.is_empty() {
            return Some(json!({"type": "redacted_thinking", "data": envelope}));
        }
        return Some(json!({"type": "thinking", "thinking": text, "signature": envelope}));
    }
    (!text.is_empty()).then(|| json!({"type": "thinking", "thinking": text}))
}

/// Anthropic thinking 块 → Responses reasoning item（只从信封还原）
pub(crate) fn openai_reasoning_item_from_anthropic_block(block: &Value) -> Option<Value> {
    match block.get("type").and_then(Value::as_str) {
        Some("thinking") => block
            .get("signature")
            .and_then(Value::as_str)
            .and_then(decode_openai_reasoning_item),
        Some("redacted_thinking") => block
            .get("data")
            .and_then(Value::as_str)
            .and_then(decode_openai_reasoning_item),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_item_round_trips_through_thinking_signature() {
        let item = json!({
            "id": "rs_1",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "Need a tool."}],
            "encrypted_content": "opaque"
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "thinking");
        assert_eq!(openai_reasoning_item_from_anthropic_block(&block), Some(item));
    }

    #[test]
    fn encrypted_item_without_summary_uses_redacted_thinking() {
        let item = json!({
            "id": "rs_2",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque"
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "redacted_thinking");
        assert_eq!(openai_reasoning_item_from_anthropic_block(&block), Some(item));
    }

    #[test]
    fn replay_drops_backend_only_fields() {
        // 后端给 reasoning item 加的仅输出字段（status / 明文 content）不能回放
        let item = json!({
            "id": "rs_3",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "Need a tool."}],
            "encrypted_content": "opaque",
            "status": "completed",
            "content": [{"type": "reasoning_text", "text": "output-only plaintext"}]
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&block),
            Some(json!({
                "id": "rs_3",
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "Need a tool."}],
                "encrypted_content": "opaque"
            }))
        );
    }

    #[test]
    fn decode_strips_fields_from_legacy_envelopes() {
        // 白名单约束出现之前写入的信封还带着原始输出字段，解包时也必须过滤
        let legacy = json!({
            "id": "rs_4",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque",
            "status": "completed",
            "content": [{"type": "reasoning_text", "text": "legacy"}]
        });
        let encoded = format!(
            "{OPENAI_REASONING_ITEM_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&legacy).unwrap())
        );
        let expected = json!({
            "id": "rs_4",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque"
        });
        assert_eq!(decode_openai_reasoning_item(&encoded), Some(expected.clone()));
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&json!({
                "type": "redacted_thinking",
                "data": encoded
            })),
            Some(expected)
        );
    }

    #[test]
    fn plain_thinking_block_without_envelope_stays_plain() {
        // 我们自己生成的 thinking 块（无信封）不应被误解析成 reasoning item
        let block = json!({"type": "thinking", "thinking": "普通思考"});
        assert_eq!(openai_reasoning_item_from_anthropic_block(&block), None);
    }
}
