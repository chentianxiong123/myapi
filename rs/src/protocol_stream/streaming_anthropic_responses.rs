//! Anthropic Messages SSE → OpenAI Responses SSE 流式转换。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/streaming_codex_anthropic.rs` +
//! `codex_responses_sse.rs`，MIT License, Copyright (c) 2025 Jason Young）。
//!
//! 用途：客户端说 Responses（Codex），上游说原生 Anthropic Messages → 走这条路，
//! **不经过 chat**，从而保住 Responses 独有语义（reasoning item、function_call item、
//! encrypted_content 等）。
//!
//! 事件信封统一在 `responses_events`（两个流式转换器共用，避免形状漂移）。

use super::responses_events as sse;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Text,
    Tool,
    Thinking,
}

#[derive(Debug)]
struct BlockState {
    kind: BlockKind,
    output_index: u32,
    item_id: String,
    call_id: String,
    name: String,
    accum: String,
    /// content_block_start 上带的完整工具入参（有些网关不发 input_json_delta，用它兜底）
    start_input: String,
    source_block: Value,
    has_visible_summary: bool,
    done: bool,
}

/// Anthropic SSE → Responses SSE 状态机
pub struct AnthropicToResponsesState {
    response_started: bool,
    completed: bool,
    response_id: String,
    model: String,
    next_output_index: u32,
    blocks: BTreeMap<u64, BlockState>,
    output_items: Vec<(u32, Value)>,
    usage: Value,
    stop_reason: Option<String>,
}

impl Default for AnthropicToResponsesState {
    fn default() -> Self {
        Self {
            response_started: false,
            completed: false,
            response_id: "resp_myapi".to_string(),
            model: String::new(),
            next_output_index: 0,
            blocks: BTreeMap::new(),
            output_items: Vec::new(),
            usage: Value::Null,
            stop_reason: None,
        }
    }
}

impl AnthropicToResponsesState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 命名事件入口（供 `NamedEventTap` 调用）
    pub fn push_named(&mut self, event: &str, data: &str) -> Vec<String> {
        let Ok(v) = serde_json::from_str::<Value>(data.trim()) else {
            return Vec::new();
        };
        self.handle_event(event, &v)
    }

    fn next_output_index(&mut self) -> u32 {
        let idx = self.next_output_index;
        self.next_output_index += 1;
        idx
    }

    /// 首个事件时发 response.created
    fn ensure_response_started(&mut self) -> Vec<String> {
        if self.response_started {
            return Vec::new();
        }
        self.response_started = true;
        let response = self.response_object("in_progress");
        vec![sse::response_created(&response)]
    }

    /// 组装 response 对象（生命周期事件里用）
    fn response_object(&self, status: &str) -> Value {
        let mut items = self.output_items.clone();
        items.sort_by_key(|(idx, _)| *idx);
        let output: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
        json!({
            "id": self.response_id,
            "object": "response",
            "created_at": 0,
            "model": self.model,
            "status": status,
            "output": output,
            "usage": self.usage,
        })
    }

    /// 处理一条 Anthropic SSE 事件，返回 Responses SSE 事件列表
    pub fn handle_event(&mut self, event: &str, data: &Value) -> Vec<String> {
        match event {
            "message_start" => {
                let mut events = self.ensure_response_started();
                if let Some(msg) = data.get("message") {
                    if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                        self.response_id = id.to_string();
                    }
                    if let Some(m) = msg.get("model").and_then(|v| v.as_str()) {
                        self.model = m.to_string();
                    }
                    if let Some(u) = msg.get("usage") {
                        self.usage = crate::protocol::anthropic_usage_to_responses(Some(u));
                    }
                }
                events
            }
            "content_block_start" => self.handle_content_block_start(data),
            "content_block_delta" => self.handle_content_block_delta(data),
            "content_block_stop" => self.handle_content_block_stop(data),
            "message_delta" => self.handle_message_delta(data),
            "message_stop" => self.handle_message_stop(),
            _ => Vec::new(),
        }
    }

    fn handle_content_block_start(&mut self, data: &Value) -> Vec<String> {
        let mut events = self.ensure_response_started();
        let Some(index) = data.get("index").and_then(|v| v.as_u64()) else {
            return events;
        };
        let block = data.get("content_block").unwrap_or(&Value::Null);
        let block_type = block.get("type").and_then(|t| t.as_str()).unwrap_or("");

        match block_type {
            "text" => {
                let output_index = self.next_output_index();
                let item_id = format!("{}_msg_{}", self.response_id, output_index);
                events.push(sse::message_item_added(output_index, &item_id));
                events.push(sse::message_content_part_added(output_index, &item_id));
                self.blocks.insert(
                    index,
                    BlockState {
                        kind: BlockKind::Text,
                        output_index,
                        item_id,
                        call_id: String::new(),
                        name: String::new(),
                        accum: block
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        start_input: String::new(),
                        source_block: block.clone(),
                        has_visible_summary: false,
                        done: false,
                    },
                );
            }
            "tool_use" => {
                let output_index = self.next_output_index();
                let call_id = block
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = block
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                // 有些网关把完整入参放在 content_block_start 且不发 input_json_delta → 留作兜底
                let start_input = block
                    .get("input")
                    .filter(|v| v.as_object().map(|o| !o.is_empty()).unwrap_or(false))
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let item_id = format!("fc_{}", call_id);
                let item = json!({
                    "id": item_id,
                    "type": "function_call",
                    "status": "in_progress",
                    "call_id": call_id,
                    "name": name,
                    "arguments": ""
                });
                events.push(sse::output_item_added(output_index, &item));
                self.blocks.insert(
                    index,
                    BlockState {
                        kind: BlockKind::Tool,
                        output_index,
                        item_id,
                        call_id,
                        name,
                        accum: String::new(),
                        start_input,
                        source_block: block.clone(),
                        has_visible_summary: false,
                        done: false,
                    },
                );
            }
            "thinking" | "redacted_thinking" => {
                let output_index = self.next_output_index();
                let item_id = format!("rs_{}_{}", self.response_id, output_index);
                events.push(sse::reasoning_item_added(output_index, &item_id));
                let has_visible_summary = block_type == "thinking";
                if has_visible_summary {
                    events.push(sse::reasoning_summary_part_added(output_index, &item_id));
                }
                self.blocks.insert(
                    index,
                    BlockState {
                        kind: BlockKind::Thinking,
                        output_index,
                        item_id,
                        call_id: String::new(),
                        name: String::new(),
                        accum: block
                            .get("thinking")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        start_input: String::new(),
                        source_block: block.clone(),
                        has_visible_summary,
                        done: false,
                    },
                );
            }
            _ => {}
        }
        events
    }

    fn handle_content_block_delta(&mut self, data: &Value) -> Vec<String> {
        let Some(index) = data.get("index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        let delta = data.get("delta").unwrap_or(&Value::Null);
        let delta_type = delta.get("type").and_then(|t| t.as_str()).unwrap_or("");

        let Some(block) = self.blocks.get_mut(&index) else {
            return Vec::new();
        };
        let output_index = block.output_index;
        let item_id = block.item_id.clone();

        match delta_type {
            "text_delta" => {
                let text = delta.get("text").and_then(|t| t.as_str()).unwrap_or("");
                block.accum.push_str(text);
                vec![sse::output_text_delta(output_index, &item_id, text)]
            }
            "input_json_delta" => {
                let partial = delta
                    .get("partial_json")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                block.accum.push_str(partial);
                vec![sse::function_call_arguments_delta(output_index, &item_id, partial)]
            }
            "thinking_delta" => {
                let text = delta.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
                block.accum.push_str(text);
                block.source_block["thinking"] = json!(block.accum);
                vec![sse::reasoning_summary_text_delta(output_index, &item_id, text)]
            }
            "signature_delta" => {
                // 签名块（Anthropic 的思考签名）→ 记进 source_block，闭合时随 reasoning item 带出
                if let Some(sig) = delta.get("signature").and_then(Value::as_str) {
                    block.source_block["signature"] = json!(sig);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_content_block_stop(&mut self, data: &Value) -> Vec<String> {
        let Some(index) = data.get("index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        self.close_block(index)
    }

    /// 闭合一个内容块 → 发 output_item.done
    fn close_block(&mut self, index: u64) -> Vec<String> {
        let Some(block) = self.blocks.get_mut(&index) else {
            return Vec::new();
        };
        if block.done {
            return Vec::new();
        }
        block.done = true;
        let output_index = block.output_index;
        let item_id = block.item_id.clone();
        let kind = block.kind;
        let text = block.accum.clone();
        let call_id = block.call_id.clone();
        let name = block.name.clone();
        let source_block = block.source_block.clone();
        let has_visible_summary = block.has_visible_summary;
        let start_input = block.start_input.clone();

        let mut events = Vec::new();
        let item = match kind {
            BlockKind::Text => {
                events.push(sse::output_text_done(output_index, &item_id, &text));
                json!({
                    "id": item_id,
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": text, "annotations": []}]
                })
            }
            BlockKind::Tool => {
                // 优先用流式累积的入参；没有 delta 时退回 content_block_start 上的完整入参
                let raw = if text.trim().is_empty() { start_input } else { text };
                let arguments = if raw.trim().is_empty() {
                    "{}".to_string()
                } else {
                    raw
                };
                events.push(sse::function_call_arguments_done(output_index, &item_id, &arguments));
                json!({
                    "id": item_id,
                    "type": "function_call",
                    "status": "completed",
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments
                })
            }
            BlockKind::Thinking => {
                if has_visible_summary {
                    events.push(sse::reasoning_summary_text_done(output_index, &item_id, &text));
                }
                let mut item = json!({
                    "id": item_id,
                    "type": "reasoning",
                    "status": "completed",
                    "summary": [{"type": "summary_text", "text": text}]
                });
                // Anthropic 签名 → Responses encrypted_content（思考桥的载体）
                if let Some(sig) = source_block.get("signature").and_then(Value::as_str) {
                    if !sig.is_empty() {
                        item["encrypted_content"] = json!(sig);
                    }
                }
                item
            }
        };
        events.push(sse::output_item_done(output_index, &item));
        self.output_items.push((output_index, item));
        events
    }

    fn handle_message_delta(&mut self, data: &Value) -> Vec<String> {
        if let Some(reason) = data.get("delta").and_then(|d| d.get("stop_reason")).and_then(Value::as_str) {
            self.stop_reason = Some(reason.to_string());
        }
        if let Some(u) = data.get("usage") {
            let merged = crate::protocol::anthropic_usage_to_responses(Some(u));
            // message_start 已有部分 usage 时合并（增量补齐）
            if let (Some(old), Some(new)) = (self.usage.as_object(), merged.as_object()) {
                let mut m = old.clone();
                for (k, v) in new {
                    m.entry(k.clone()).or_insert(v.clone());
                }
                self.usage = Value::Object(m);
            } else {
                self.usage = merged;
            }
        }
        Vec::new()
    }

    fn handle_message_stop(&mut self) -> Vec<String> {
        if self.completed {
            return Vec::new();
        }
        self.completed = true;
        // 兜底：还有未闭合的块先闭合
        let indexes: Vec<u64> = self.blocks.keys().copied().collect();
        let mut events = Vec::new();
        for i in indexes {
            events.extend(self.close_block(i));
        }
        let response = self.response_object("completed");
        events.push(sse::response_completed(&response));
        events
    }

    /// 流结束但没收到 message_stop（上游截断）→ 补一个 completed，避免客户端永远等待
    pub fn finish(&mut self) -> Vec<String> {
        self.handle_message_stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(state: &mut AnthropicToResponsesState, event: &str, data: Value) -> String {
        state.handle_event(event, &data).join("")
    }

    #[test]
    fn text_block_becomes_message_item_with_deltas() {
        let mut st = AnthropicToResponsesState::new();
        let out = run(&mut st, "message_start", json!({"message": {"id": "msg_1", "model": "m"}}));
        assert!(out.contains("event: response.created"));

        let out = run(&mut st, "content_block_start", json!({
            "index": 0, "content_block": {"type": "text", "text": ""}
        }));
        assert!(out.contains("event: response.output_item.added"));
        assert!(out.contains("event: response.content_part.added"));

        let out = run(&mut st, "content_block_delta", json!({
            "index": 0, "delta": {"type": "text_delta", "text": "你好"}
        }));
        assert!(out.contains("event: response.output_text.delta"));
        assert!(out.contains("\"delta\":\"你好\""));

        let out = run(&mut st, "content_block_stop", json!({"index": 0}));
        assert!(out.contains("event: response.output_text.done"));

        let out = run(&mut st, "message_stop", json!({}));
        assert!(out.contains("event: response.completed"));
    }

    #[test]
    fn thinking_block_becomes_reasoning_item() {
        let mut st = AnthropicToResponsesState::new();
        run(&mut st, "message_start", json!({"message": {"id": "msg_1"}}));
        run(&mut st, "content_block_start", json!({
            "index": 0, "content_block": {"type": "thinking", "thinking": ""}
        }));
        let out = run(&mut st, "content_block_delta", json!({
            "index": 0, "delta": {"type": "thinking_delta", "thinking": "思考中"}
        }));
        assert!(out.contains("event: response.reasoning_summary_text.delta"));
        // 签名 → encrypted_content
        run(&mut st, "content_block_delta", json!({
            "index": 0, "delta": {"type": "signature_delta", "signature": "SIG"}
        }));
        let out = run(&mut st, "content_block_stop", json!({"index": 0}));
        assert!(out.contains("event: response.output_item.done"));
        assert!(out.contains("\"encrypted_content\":\"SIG\""));
    }

    #[test]
    fn tool_use_becomes_function_call_item() {
        let mut st = AnthropicToResponsesState::new();
        run(&mut st, "message_start", json!({"message": {"id": "msg_1"}}));
        run(&mut st, "content_block_start", json!({
            "index": 0, "content_block": {"type": "tool_use", "id": "call_1", "name": "search", "input": {}}
        }));
        let out = run(&mut st, "content_block_delta", json!({
            "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"q\":1}"}
        }));
        assert!(out.contains("event: response.function_call_arguments.delta"));
        let out = run(&mut st, "content_block_stop", json!({"index": 0}));
        assert!(out.contains("event: response.function_call_arguments.done"));
        assert!(out.contains("\"call_id\":\"call_1\""));
        assert!(out.contains("\"name\":\"search\""));
    }

    #[test]
    fn tool_input_from_start_is_fallback_when_no_delta() {
        let mut st = AnthropicToResponsesState::new();
        run(&mut st, "message_start", json!({"message": {"id": "msg_1"}}));
        run(&mut st, "content_block_start", json!({
            "index": 0,
            "content_block": {"type": "tool_use", "id": "call_1", "name": "s", "input": {"q": "rust"}}
        }));
        let out = run(&mut st, "content_block_stop", json!({"index": 0}));
        assert!(out.contains("\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\""));
    }

    #[test]
    fn finish_emits_completed_when_upstream_truncates() {
        let mut st = AnthropicToResponsesState::new();
        run(&mut st, "message_start", json!({"message": {"id": "msg_1"}}));
        run(&mut st, "content_block_start", json!({
            "index": 0, "content_block": {"type": "text", "text": "半截"}
        }));
        let out = st.finish().join("");
        assert!(out.contains("event: response.completed"), "截断也要收尾");
    }
}
