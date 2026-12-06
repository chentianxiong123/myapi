//! Responses SSE 事件构造器。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/codex_responses_sse.rs`，
//! MIT License, Copyright (c) 2025 Jason Young）。
//!
//! 为什么单独一个模块：Chat→Responses 与 Anthropic→Responses 两个流式转换器的
//! **输入状态机完全不同**，但必须发出**完全相同**的 Responses 事件流（Codex 客户端只认这一套）。
//! 把事件信封集中在这里，两边就不会随某个事件形状变化而漂移——一次修改，两处生效。

use serde_json::{Value, json};

/// 序列化一个 Responses SSE 事件（标准 `event:` / `data:` 帧）
pub(crate) fn sse_event(event: &str, data: Value) -> String {
    format!(
        "event: {event}\ndata: {}\n\n",
        serde_json::to_string(&data).unwrap_or_default()
    )
}

// ---------------- 生命周期 ----------------

pub(crate) fn response_created(response: &Value) -> String {
    sse_event("response.created", json!({"type": "response.created", "response": response}))
}

#[cfg(test)]
pub(crate) fn response_in_progress(response: &Value) -> String {
    sse_event(
        "response.in_progress",
        json!({"type": "response.in_progress", "response": response}),
    )
}

pub(crate) fn response_completed(response: &Value) -> String {
    sse_event(
        "response.completed",
        json!({"type": "response.completed", "response": response}),
    )
}

#[cfg(test)]
pub(crate) fn response_failed(response: &Value) -> String {
    sse_event(
        "response.failed",
        json!({"type": "response.failed", "response": response}),
    )
}

// ---------------- 输出项 ----------------

pub(crate) fn output_item_added(output_index: u32, item: &Value) -> String {
    sse_event(
        "response.output_item.added",
        json!({
            "type": "response.output_item.added",
            "output_index": output_index,
            "item": item
        }),
    )
}

pub(crate) fn output_item_done(output_index: u32, item: &Value) -> String {
    sse_event(
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": output_index,
            "item": item
        }),
    )
}

/// 文本消息项开始（内容为空，后续用 delta 填）
pub(crate) fn message_item_added(output_index: u32, item_id: &str) -> String {
    output_item_added(
        output_index,
        &json!({
            "id": item_id,
            "type": "message",
            "status": "in_progress",
            "role": "assistant",
            "content": []
        }),
    )
}

pub(crate) fn message_content_part_added(output_index: u32, item_id: &str) -> String {
    sse_event(
        "response.content_part.added",
        json!({
            "type": "response.content_part.added",
            "item_id": item_id,
            "output_index": output_index,
            "content_index": 0,
            "part": {"type": "output_text", "text": "", "annotations": []}
        }),
    )
}

pub(crate) fn output_text_delta(output_index: u32, item_id: &str, delta: &str) -> String {
    sse_event(
        "response.output_text.delta",
        json!({
            "type": "response.output_text.delta",
            "item_id": item_id,
            "output_index": output_index,
            "content_index": 0,
            "delta": delta
        }),
    )
}

pub(crate) fn output_text_done(output_index: u32, item_id: &str, text: &str) -> String {
    sse_event(
        "response.output_text.done",
        json!({
            "type": "response.output_text.done",
            "item_id": item_id,
            "output_index": output_index,
            "content_index": 0,
            "text": text
        }),
    )
}

// ---------------- 思考（reasoning） ----------------

pub(crate) fn reasoning_item_added(output_index: u32, item_id: &str) -> String {
    output_item_added(
        output_index,
        &json!({
            "id": item_id,
            "type": "reasoning",
            "status": "in_progress",
            "summary": []
        }),
    )
}

pub(crate) fn reasoning_summary_part_added(output_index: u32, item_id: &str) -> String {
    sse_event(
        "response.reasoning_summary_part.added",
        json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": item_id,
            "output_index": output_index,
            "summary_index": 0,
            "part": {"type": "summary_text", "text": ""}
        }),
    )
}

pub(crate) fn reasoning_summary_text_delta(output_index: u32, item_id: &str, delta: &str) -> String {
    sse_event(
        "response.reasoning_summary_text.delta",
        json!({
            "type": "response.reasoning_summary_text.delta",
            "item_id": item_id,
            "output_index": output_index,
            "summary_index": 0,
            "delta": delta
        }),
    )
}

pub(crate) fn reasoning_summary_text_done(output_index: u32, item_id: &str, text: &str) -> String {
    sse_event(
        "response.reasoning_summary_text.done",
        json!({
            "type": "response.reasoning_summary_text.done",
            "item_id": item_id,
            "output_index": output_index,
            "summary_index": 0,
            "text": text
        }),
    )
}

// ---------------- 工具调用 ----------------

pub(crate) fn function_call_arguments_delta(
    output_index: u32,
    item_id: &str,
    delta: &str,
) -> String {
    sse_event(
        "response.function_call_arguments.delta",
        json!({
            "type": "response.function_call_arguments.delta",
            "item_id": item_id,
            "output_index": output_index,
            "delta": delta
        }),
    )
}

pub(crate) fn function_call_arguments_done(
    output_index: u32,
    item_id: &str,
    arguments: &str,
) -> String {
    sse_event(
        "response.function_call_arguments.done",
        json!({
            "type": "response.function_call_arguments.done",
            "item_id": item_id,
            "output_index": output_index,
            "arguments": arguments
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_framing_is_standard() {
        let e = sse_event("response.created", json!({"type": "response.created"}));
        assert!(e.starts_with("event: response.created\ndata: "));
        assert!(e.ends_with("\n\n"));
    }

    #[test]
    fn text_delta_has_required_fields() {
        let e = output_text_delta(0, "msg_1", "hello");
        assert!(e.contains("\"output_index\":0"));
        assert!(e.contains("\"item_id\":\"msg_1\""));
        assert!(e.contains("\"delta\":\"hello\""));
    }
}
