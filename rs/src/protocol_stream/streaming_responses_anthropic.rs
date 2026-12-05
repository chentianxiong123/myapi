//! OpenAI Responses SSE → Anthropic Messages SSE 流式转换。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/streaming_responses.rs`，
//! MIT License, Copyright (c) 2025 Jason Young）。
//!
//! 用途：客户端说 Anthropic Messages（Claude 客户端），上游说原生 Responses → 走这条路，
//! 不经过 chat，保住 Responses 的 reasoning item / function_call item 语义。
//!
//! Responses 的命名事件生命周期：
//! ```text
//! response.created → output_item.added → content_part.added →
//! output_text.delta → content_part.done → output_item.done → response.completed
//! ```
//! 与 Chat Completions 的 delta chunk 模型完全不同，需要独立状态机。

use super::responses_events as sse;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Responses SSE → Anthropic SSE 状态机
pub struct ResponsesToAnthropicState {
    message_started: bool,
    message_stopped: bool,
    message_id: String,
    model: String,
    /// Responses 的 output_index → Anthropic 的 content block index
    index_map: HashMap<u64, u64>,
    next_block_index: u64,
    /// output_index → 该 item 的类型（message / function_call / reasoning）
    item_kinds: HashMap<u64, String>,
    /// output_index → function_call 的 call_id / name
    tool_calls: HashMap<u64, (String, String)>,
    /// output_index → reasoning item 的 id（用于思考桥密文）
    reasoning_ids: HashMap<u64, String>,
    /// output_index → 已流式发出的工具入参
    tool_call_args: HashMap<u64, String>,
    /// 已发过 content_block_stop 的 output_index
    closed: HashSet<u64>,
    /// 已发出的文本累积（用于 content_block_stop）
    text_accum: HashMap<u64, String>,
    /// 已发出的思考累积
    reasoning_accum: HashMap<u64, String>,
    usage: Value,
    stop_reason: Option<String>,
}

impl Default for ResponsesToAnthropicState {
    fn default() -> Self {
        Self {
            message_started: false,
            message_stopped: false,
            message_id: "msg_myapi".to_string(),
            model: String::new(),
            index_map: HashMap::new(),
            next_block_index: 0,
            item_kinds: HashMap::new(),
            tool_calls: HashMap::new(),
            reasoning_ids: HashMap::new(),
            tool_call_args: HashMap::new(),
            closed: HashSet::new(),
            text_accum: HashMap::new(),
            reasoning_accum: HashMap::new(),
            usage: Value::Null,
            stop_reason: None,
        }
    }
}

impl ResponsesToAnthropicState {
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

    /// 处理一条 Responses SSE 事件，返回 Anthropic SSE 事件列表
    pub fn handle_event(&mut self, event: &str, data: &Value) -> Vec<String> {
        match event {
            "response.created" => self.on_response_created(data),
            "response.output_item.added" => self.on_output_item_added(data),
            "response.content_part.added" => Vec::new(),
            "response.output_text.delta" => self.on_output_text_delta(data),
            "response.function_call_arguments.delta" => self.on_function_call_delta(data),
            "response.reasoning_summary_text.delta" => self.on_reasoning_delta(data),
            "response.output_item.done" => self.on_output_item_done(data),
            "response.completed" | "response.incomplete" => self.on_response_completed(data),
            "response.failed" => self.on_response_failed(data),
            _ => Vec::new(),
        }
    }

    fn ensure_message_started(&mut self) -> Vec<String> {
        if self.message_started {
            return Vec::new();
        }
        self.message_started = true;
        vec![anthropic_sse(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.message_id,
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": Value::Null,
                    "stop_sequence": Value::Null,
                    "usage": {"input_tokens": 0, "output_tokens": 0}
                }
            }),
        )]
    }

    fn on_response_created(&mut self, data: &Value) -> Vec<String> {
        let response = data.get("response").unwrap_or(data);
        if let Some(id) = response.get("id").and_then(|v| v.as_str()) {
            self.message_id = id.to_string();
        }
        if let Some(m) = response.get("model").and_then(|v| v.as_str()) {
            self.model = m.to_string();
        }
        self.ensure_message_started()
    }

    fn on_output_item_added(&mut self, data: &Value) -> Vec<String> {
        let mut events = self.ensure_message_started();
        let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) else {
            return events;
        };
        let item = data.get("item").unwrap_or(&Value::Null);
        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();

        match item_type.as_str() {
            "message" => {
                let block_index = self.alloc_block_index(output_index);
                events.push(anthropic_sse(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": block_index,
                        "content_block": {"type": "text", "text": ""}
                    }),
                ));
                self.item_kinds.insert(output_index, "message".to_string());
            }
            "function_call" => {
                let block_index = self.alloc_block_index(output_index);
                let call_id = item
                    .get("call_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                events.push(anthropic_sse(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": block_index,
                        "content_block": {"type": "tool_use", "id": call_id, "name": name, "input": {}}
                    }),
                ));
                self.item_kinds.insert(output_index, "function_call".to_string());
                self.tool_calls.insert(output_index, (call_id, name));
            }
            "reasoning" => {
                let block_index = self.alloc_block_index(output_index);
                let item_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                events.push(anthropic_sse(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": block_index,
                        "content_block": {"type": "thinking", "thinking": ""}
                    }),
                ));
                self.item_kinds.insert(output_index, "reasoning".to_string());
                self.reasoning_ids.insert(output_index, item_id);
            }
            _ => {}
        }
        events
    }

    fn alloc_block_index(&mut self, output_index: u64) -> u64 {
        if let Some(idx) = self.index_map.get(&output_index) {
            return *idx;
        }
        let idx = self.next_block_index;
        self.next_block_index += 1;
        self.index_map.insert(output_index, idx);
        idx
    }

    fn on_output_text_delta(&mut self, data: &Value) -> Vec<String> {
        let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        let delta = data.get("delta").and_then(|v| v.as_str()).unwrap_or("");
        if delta.is_empty() {
            return Vec::new();
        }
        let block_index = self.alloc_block_index(output_index);
        self.text_accum
            .entry(output_index)
            .or_default()
            .push_str(delta);
        vec![anthropic_sse(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": block_index,
                "delta": {"type": "text_delta", "text": delta}
            }),
        )]
    }

    fn on_function_call_delta(&mut self, data: &Value) -> Vec<String> {
        let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        let delta = data.get("delta").and_then(|v| v.as_str()).unwrap_or("");
        if delta.is_empty() {
            return Vec::new();
        }
        let block_index = self.alloc_block_index(output_index);
        self.tool_call_args
            .entry(output_index)
            .or_default()
            .push_str(delta);
        vec![anthropic_sse(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": block_index,
                "delta": {"type": "input_json_delta", "partial_json": delta}
            }),
        )]
    }

    fn on_reasoning_delta(&mut self, data: &Value) -> Vec<String> {
        let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        let delta = data.get("delta").and_then(|v| v.as_str()).unwrap_or("");
        if delta.is_empty() {
            return Vec::new();
        }
        let block_index = self.alloc_block_index(output_index);
        self.reasoning_accum
            .entry(output_index)
            .or_default()
            .push_str(delta);
        vec![anthropic_sse(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": block_index,
                "delta": {"type": "thinking_delta", "thinking": delta}
            }),
        )]
    }

    fn on_output_item_done(&mut self, data: &Value) -> Vec<String> {
        let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) else {
            return Vec::new();
        };
        let item = data.get("item").unwrap_or(&Value::Null);
        let kind = self
            .item_kinds
            .get(&output_index)
            .cloned()
            .unwrap_or_default();
        let block_index = self.alloc_block_index(output_index);
        let mut events = Vec::new();

        match kind.as_str() {
            "message" => {
                // 文本块结束
                if self.closed.insert(output_index) {
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type": "content_block_stop", "index": block_index}),
                    ));
                }
            }
            "function_call" => {
                // 有些上游把完整 arguments 放在 done 事件里（没发过 delta）→ 补发
                let args = item.get("arguments").and_then(|v| v.as_str()).unwrap_or("");
                let streamed = self
                    .tool_call_args
                    .get(&output_index)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                if !streamed && !args.is_empty() {
                    events.push(anthropic_sse(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta",
                            "index": block_index,
                            "delta": {"type": "input_json_delta", "partial_json": args}
                        }),
                    ));
                }
                if self.closed.insert(output_index) {
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type": "content_block_stop", "index": block_index}),
                    ));
                }
            }
            "reasoning" => {
                // 思考块：密文走思考桥（签名位），保证客户端回放时能还原 reasoning item
                let text = self.reasoning_accum.get(&output_index).cloned().unwrap_or_default();
                if let Some(enc) = item.get("encrypted_content").and_then(|v| v.as_str()) {
                    if !enc.is_empty() {
                        // 思考桥信封：存 reasoning item 的可回放字段
                        let mut replay = json!({
                            "type": "reasoning",
                            "id": self.reasoning_ids.get(&output_index).cloned().unwrap_or_default(),
                            "summary": [],
                            "encrypted_content": enc,
                        });
                        // 摘要从累积文本补上
                        if !text.is_empty() {
                            replay["summary"] = json!([{"type": "summary_text", "text": text}]);
                        }
                        if let Some(block) =
                            crate::protocol::anthropic_block_from_openai_reasoning_item(&replay)
                        {
                            if let Some(sig) = block.get("signature").and_then(Value::as_str) {
                                events.push(anthropic_sse(
                                    "content_block_delta",
                                    &json!({
                                        "type": "content_block_delta",
                                        "index": block_index,
                                        "delta": {"type": "signature_delta", "signature": sig}
                                    }),
                                ));
                            }
                        }
                    }
                }
                if self.closed.insert(output_index) {
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type": "content_block_stop", "index": block_index}),
                    ));
                }
            }
            _ => {}
        }
        events
    }

    fn on_response_completed(&mut self, data: &Value) -> Vec<String> {
        let mut events = self.ensure_message_started();
        let response = data.get("response").unwrap_or(data);
        if let Some(u) = response.get("usage") {
            self.usage = crate::protocol::responses_usage_to_anthropic(Some(u));
        }
        // 未闭合的块先收尾
        for output_index in self.index_map.keys().copied().collect::<Vec<_>>() {
            if self.closed.contains(&output_index) {
                continue;
            }
            self.closed.insert(output_index);
            let block_index = self.index_map[&output_index];
            events.push(anthropic_sse(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": block_index}),
            ));
        }
        events.extend(self.finish());
        events
    }

    fn on_response_failed(&mut self, data: &Value) -> Vec<String> {
        let mut events = self.ensure_message_started();
        let response = data.get("response").unwrap_or(data);
        let error = response.get("error").unwrap_or(&Value::Null);
        let message = error
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("upstream failed");
        events.push(anthropic_sse(
            "error",
            &json!({
                "type": "error",
                "error": {"type": "api_error", "message": message}
            }),
        ));
        self.message_stopped = true;
        events
    }

    /// 收尾：message_delta + message_stop
    fn finish(&mut self) -> Vec<String> {
        if self.message_stopped {
            return Vec::new();
        }
        self.message_stopped = true;
        let stop_reason = self.stop_reason.clone().unwrap_or_else(|| "end_turn".to_string());
        let usage = if self.usage.is_null() {
            json!({"input_tokens": 0, "output_tokens": 0})
        } else {
            self.usage.clone()
        };
        vec![
            anthropic_sse(
                "message_delta",
                &json!({
                    "type": "message_delta",
                    "delta": {"stop_reason": stop_reason, "stop_sequence": Value::Null},
                    "usage": usage
                }),
            ),
            anthropic_sse("message_stop", &json!({"type": "message_stop"})),
        ]
    }

    /// 流结束兜底（上游截断没发 response.completed）
    pub fn finish_stream(&mut self) -> Vec<String> {
        self.finish()
    }
}

fn anthropic_sse(event_name: &str, payload: &Value) -> String {
    format!(
        "event: {event_name}\ndata: {}\n\n",
        serde_json::to_string(payload).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(st: &mut ResponsesToAnthropicState, event: &str, data: Value) -> String {
        st.handle_event(event, &data).join("")
    }

    #[test]
    fn text_delta_becomes_anthropic_text_delta() {
        let mut st = ResponsesToAnthropicState::new();
        let out = run(&mut st, "response.created", json!({"response": {"id": "resp_1", "model": "m"}}));
        assert!(out.contains("event: message_start"));

        run(&mut st, "response.output_item.added", json!({
            "output_index": 0, "item": {"id": "msg_1", "type": "message"}
        }));
        let out = run(&mut st, "response.output_text.delta", json!({
            "output_index": 0, "delta": "你好"
        }));
        assert!(out.contains("event: content_block_delta"));
        assert!(out.contains("\"text_delta\""));
        assert!(out.contains("你好"));
    }

    #[test]
    fn function_call_becomes_tool_use() {
        let mut st = ResponsesToAnthropicState::new();
        run(&mut st, "response.created", json!({"response": {"id": "resp_1"}}));
        run(&mut st, "response.output_item.added", json!({
            "output_index": 0,
            "item": {"id": "fc_1", "type": "function_call", "call_id": "call_1", "name": "search"}
        }));
        let out = run(&mut st, "response.function_call_arguments.delta", json!({
            "output_index": 0, "delta": "{\"q\":1}"
        }));
        assert!(out.contains("input_json_delta"));
    }

    #[test]
    fn reasoning_delta_becomes_thinking_delta() {
        let mut st = ResponsesToAnthropicState::new();
        run(&mut st, "response.created", json!({"response": {"id": "resp_1"}}));
        run(&mut st, "response.output_item.added", json!({
            "output_index": 0, "item": {"id": "rs_1", "type": "reasoning"}
        }));
        let out = run(&mut st, "response.reasoning_summary_text.delta", json!({
            "output_index": 0, "delta": "想一下"
        }));
        assert!(out.contains("thinking_delta"));
        assert!(out.contains("想一下"));
    }

    #[test]
    fn completed_closes_with_message_stop() {
        let mut st = ResponsesToAnthropicState::new();
        run(&mut st, "response.created", json!({"response": {"id": "resp_1", "model": "m"}}));
        run(&mut st, "response.output_item.added", json!({
            "output_index": 0, "item": {"id": "msg_1", "type": "message"}
        }));
        run(&mut st, "response.output_text.delta", json!({"output_index": 0, "delta": "hi"}));
        let out = run(&mut st, "response.completed", json!({
            "response": {"usage": {"input_tokens": 10, "output_tokens": 5}}
        }));
        assert!(out.contains("event: message_delta"));
        assert!(out.contains("event: message_stop"));
        assert!(out.contains("\"input_tokens\":10"));
    }

    #[test]
    fn truncated_stream_still_gets_message_stop() {
        let mut st = ResponsesToAnthropicState::new();
        run(&mut st, "response.created", json!({"response": {"id": "resp_1"}}));
        let out = st.finish_stream().join("");
        assert!(out.contains("event: message_stop"));
    }
}
