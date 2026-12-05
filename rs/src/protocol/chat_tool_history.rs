//! chat 工具历史整流：畸形工具调用降级成文本上下文。
//!
//! 移植自 cc-switch `proxy/providers/codex_chat_tool_history.rs`
//! （MIT License, Copyright (c) 2025 Jason Young）的思路。
//!
//! 问题：agent 的历史里可能留下一条**参数畸形**的工具调用（`arguments` 不是合法 JSON 对象）。
//! 宽松上游会照收（模型看到畸形参数，可能理解错）；**严格上游直接 400 拒整个请求**。
//! 而 agent 不会丢弃历史 → **每一轮都失败**，会话被这条坏记录永久毒化。
//!
//! 修法：不猜参数、不丢证据，而是把畸形调用**降级成文本上下文**——
//! 上游不再看到畸形 tool_calls（不会 400），但"之前试过这个"仍留在上下文里。
//!
//! 范围：只处理 **chat 方言**（`tool_calls[].function.arguments`）。
//! Responses 原生的 `function_call.arguments` 也是字符串，但 Responses 协议没有
//! "文本形态的 function_call"，无法优雅降级；官方上游能容忍，不处理。

use serde_json::{json, Value};
use std::collections::HashMap;

/// 把 messages 里畸形的历史工具调用降级成文本上下文。
///
/// 返回被降级的调用数量。
pub fn preserve_invalid_tool_calls_as_text(messages: &mut Vec<Value>) -> usize {
    let mut recovered = 0;
    let mut output: Vec<Value> = Vec::with_capacity(messages.len());
    // tool_call_id → 该 id 属于畸形调用时，对应 assistant 消息在 output 里的下标
    let mut invalid_owners: HashMap<String, usize> = HashMap::new();

    for mut message in std::mem::take(messages) {
        if message.get("role").and_then(Value::as_str) == Some("assistant") {
            let mut notes: Vec<String> = Vec::new();
            if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
                calls.retain(|call| {
                    let id = call.get("id").and_then(Value::as_str);
                    // 后面一次合法尝试可能复用同一个 id：它的结果不能被前面那次畸形尝试吃掉
                    if let Some(id) = id {
                        invalid_owners.remove(id);
                    }
                    // 合法：原样保留
                    if call.get("type").and_then(Value::as_str) != Some("function")
                        || arguments_are_object(call.pointer("/function/arguments"))
                    {
                        return true;
                    }
                    // 畸形：登记归属（它的 tool 结果要折回本消息），并降级成文本
                    if let Some(id) = id.filter(|id| !id.is_empty()) {
                        invalid_owners.insert(id.to_string(), output.len());
                    }
                    let name = call
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or("<unknown>");
                    let arguments = context_text(call.pointer("/function/arguments"));
                    notes.push(format!(
                        "[Historical tool call with invalid arguments; context only, not a new tool invocation]\nname: {name}\ncall_id: {}\narguments: {arguments}",
                        id.unwrap_or("<missing>")
                    ));
                    recovered += 1;
                    false
                });
            }
            if !notes.is_empty() {
                if message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
                {
                    message.as_object_mut().unwrap().remove("tool_calls");
                }
                for note in notes {
                    append_context(&mut message, note);
                }
            }
            output.push(message);
            continue;
        }

        if message.get("role").and_then(Value::as_str) == Some("tool") {
            // 畸形调用的结果 → 折进原 assistant 消息（别让它变成孤儿 tool 消息）
            if let Some((id, owner)) = message
                .get("tool_call_id")
                .and_then(Value::as_str)
                .and_then(|id| invalid_owners.get(id).map(|owner| (id, *owner)))
            {
                if let Some(owner_msg) = output.get_mut(owner) {
                    let result = context_text(message.get("content"));
                    append_context(
                        owner_msg,
                        format!("[Historical tool result for invalid call {id}; context only]\n{result}"),
                    );
                    continue;
                }
            }
        }
        output.push(message);
    }

    *messages = output;
    recovered
}

/// arguments 是否是合法 JSON 对象（字符串能 parse 成对象，或本身就是对象）
fn arguments_are_object(arguments: Option<&Value>) -> bool {
    match arguments {
        Some(Value::Object(_)) => true,
        Some(Value::String(text)) => {
            serde_json::from_str::<Value>(text).is_ok_and(|value| value.is_object())
        }
        _ => false,
    }
}

fn context_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => "<missing>".to_string(),
    }
}

fn append_context(message: &mut Value, text: String) {
    match message.get_mut("content") {
        Some(Value::String(content)) => {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(&text);
        }
        Some(Value::Array(parts)) => parts.push(json!({ "type": "text", "text": text })),
        _ => message["content"] = json!(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_call_becomes_text_and_result_is_folded_back() {
        let mut messages = vec![
            json!({"role": "user", "content": "查天气"}),
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"type": "function", "id": "fc_1", "function": {"name": "get_weather", "arguments": "{oops"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "fc_1", "content": "sunny"}),
        ];
        let n = preserve_invalid_tool_calls_as_text(&mut messages);
        assert_eq!(n, 1);
        // 畸形 tool_call 已移除
        let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
        assert!(assistant.get("tool_calls").is_none());
        // 降级成文本上下文
        let text = assistant["content"].as_str().unwrap();
        assert!(text.contains("invalid arguments"), "实际: {}", text);
        assert!(text.contains("get_weather"));
        // tool 结果折回原消息，不留孤儿
        assert_eq!(messages.len(), 2);
        let text2 = assistant["content"].as_str().unwrap();
        assert!(text2.contains("sunny"), "tool 结果应折回原消息: {}", text2);
    }

    #[test]
    fn valid_calls_are_kept_untouched() {
        let mut messages = vec![
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"type": "function", "id": "fc_1", "function": {"name": "f", "arguments": "{\"a\":1}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "fc_1", "content": "ok"}),
        ];
        let n = preserve_invalid_tool_calls_as_text(&mut messages);
        assert_eq!(n, 0);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["tool_calls"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn object_arguments_are_valid() {
        let mut messages = vec![
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"type": "function", "id": "fc_1", "function": {"name": "f", "arguments": {"a": 1}}}
            ]}),
        ];
        assert_eq!(preserve_invalid_tool_calls_as_text(&mut messages), 0);
    }

    #[test]
    fn mixed_batch_keeps_valid_result_next_to_valid_call() {
        let mut messages = vec![
            json!({"role": "assistant", "content": null, "tool_calls": [
                {"type": "function", "id": "bad", "function": {"name": "f1", "arguments": "{oops"}},
                {"type": "function", "id": "good", "function": {"name": "f2", "arguments": "{}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "bad", "content": "bad-result"}),
            json!({"role": "tool", "tool_call_id": "good", "content": "good-result"}),
        ];
        let n = preserve_invalid_tool_calls_as_text(&mut messages);
        assert_eq!(n, 1);
        let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
        // 合法调用还在
        let calls = assistant["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["id"], "good");
        // 畸形那条的结果折回
        assert!(assistant["content"].as_str().unwrap().contains("bad-result"));
        // 合法结果保持独立（只有畸形那条的结果被折回）
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["role"], "tool");
        assert_eq!(messages[1]["tool_call_id"], "good");
    }
}
