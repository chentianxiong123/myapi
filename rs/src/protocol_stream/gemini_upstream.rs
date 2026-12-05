//! Gemini Native SSE 上游 → chat SSE 转换（上游说 Gemini、下游说 chat 时用）。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/streaming_gemini.rs`，
//! MIT License, Copyright (c) 2025 Jason Young）的映射思路，
//! 但方向相反：cc-switch 是 Gemini → Anthropic，这里是 Gemini → chat
//! （myapi 内部统一 chat，再由 ClientDialectTap 转成客户端方言）。
//!
//! Gemini 流式格式（`streamGenerateContent?alt=sse`）：
//! ```text
//! data: {"candidates":[{"content":{"parts":[{"text":"Hi"}],"role":"model"},"index":0}],"usageMetadata":{...}}
//! data: {"candidates":[{"finishReason":"STOP","content":{"parts":[]}}]}
//! ```
//!
//! 与 chat 的差异：
//! - 文本是**增量** part，直接当 delta.content
//! - `thought: true` 的 part 是思考内容 → delta.reasoning_content
//! - `functionCall` 可能**分块**下发（args 逐段），需要累积后再发 tool_calls
//! - 结束靠 `finishReason`（不是 [DONE]）

use crate::protocol_stream::SseTransformer;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Gemini SSE → chat SSE 状态机
pub struct GeminiUpstreamSseState {
    pub(crate) role_sent: bool,
    pub(crate) finished: bool,
    /// 已发出的工具调用（按出现顺序）：(id, name, args 累积)
    pub(crate) tools: Vec<(String, String, String)>,
    /// 工具名 → 下标（用于把后续分块的 functionCall 归到同一次调用）
    pub(crate) tool_index_by_name: HashMap<String, usize>,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_read: u64,
    pub(crate) model: String,
    pub(crate) response_id: String,
}

impl GeminiUpstreamSseState {
    pub fn new() -> Self {
        Self {
            role_sent: false,
            finished: false,
            tools: Vec::new(),
            tool_index_by_name: HashMap::new(),
            input_tokens: 0,
            output_tokens: 0,
            cache_read: 0,
            model: String::new(),
            response_id: String::new(),
        }
    }

    pub fn usage(&self) -> (Option<i64>, Option<i64>, Option<i64>, Option<i64>) {
        (
            Some(self.input_tokens as i64),
            Some(self.output_tokens as i64),
            Some(self.cache_read as i64),
            None,
        )
    }

    fn chat_chunk(&self, delta: Value, finish_reason: Option<&str>) -> String {
        let mut choice = json!({ "index": 0, "delta": delta });
        if let Some(reason) = finish_reason {
            choice["finish_reason"] = json!(reason);
        } else {
            choice["finish_reason"] = json!(null);
        }
        format!(
            "data: {}\n\n",
            serde_json::to_string(&json!({
                "id": self.response_id,
                "object": "chat.completion.chunk",
                "created": crate::protocol_stream::now_secs(),
                "model": self.model,
                "choices": [choice]
            }))
            .unwrap_or_default()
        )
    }

    /// 首个 delta 前补 role 块
    fn role_chunk(&mut self) -> Option<String> {
        if self.role_sent {
            return None;
        }
        self.role_sent = true;
        Some(self.chat_chunk(json!({ "role": "assistant" }), None))
    }

    /// 工具调用分块累积：Gemini 可能先发 name、后发 args
    fn absorb_function_call(&mut self, call: &Value, out: &mut Vec<String>) {
        let name = call.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if name.is_empty() {
            return;
        }
        let args_fragment = call
            .get("args")
            .map(|v| {
                // args 可能是完整对象，也可能是字符串片段
                match v {
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string(other).unwrap_or_default(),
                }
            })
            .unwrap_or_default();

        let idx = match self.tool_index_by_name.get(&name) {
            Some(i) => *i,
            None => {
                let i = self.tools.len();
                let id = call
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("call_{}", i));
                self.tools.push((id, name.clone(), String::new()));
                self.tool_index_by_name.insert(name.clone(), i);
                i
            }
        };

        if !args_fragment.is_empty() {
            self.tools[idx].2.push_str(&args_fragment);
        }

        // 参数已完整（能解析成 JSON 对象）才发出去，避免下游拿到半截 JSON
        if let Ok(parsed) = serde_json::from_str::<Value>(&self.tools[idx].2) {
            if parsed.is_object() || parsed.is_array() {
                // 先复制出来（避免与 self 的可变借用冲突）
                let (id, tool_name, arguments) = self.tools[idx].clone();
                if let Some(role) = self.role_chunk() {
                    out.push(role);
                }
                out.push(self.chat_chunk(
                    json!({
                        "tool_calls": [{
                            "index": idx,
                            "id": id,
                            "type": "function",
                            "function": { "name": tool_name, "arguments": arguments }
                        }]
                    }),
                    None,
                ));
            }
        }
    }
}

impl Default for GeminiUpstreamSseState {
    fn default() -> Self {
        Self::new()
    }
}

impl SseTransformer for GeminiUpstreamSseState {
    fn push(&mut self, data: &str) -> Vec<String> {
        let mut out = Vec::new();
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return out;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            return out;
        };

        if let Some(m) = v.get("modelVersion").and_then(|x| x.as_str()) {
            self.model = m.to_string();
        }
        if let Some(id) = v.get("responseId").and_then(|x| x.as_str()) {
            self.response_id = id.to_string();
        }
        if let Some(u) = v.get("usageMetadata") {
            self.absorb_usage(u);
        }

        let Some(candidate) = v
            .get("candidates")
            .and_then(|c| c.as_array())
            .and_then(|c| c.first())
        else {
            return out;
        };

        let parts = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
            .cloned()
            .unwrap_or_default();

        for part in &parts {
            // 思考 part：{text, thought: true}
            if part.get("thought").and_then(|x| x.as_bool()) == Some(true) {
                if let Some(text) = part.get("text").and_then(|x| x.as_str()) {
                    if !text.is_empty() {
                        if let Some(role) = self.role_chunk() {
                            out.push(role);
                        }
                        out.push(self.chat_chunk(json!({ "reasoning_content": text }), None));
                    }
                }
                continue;
            }
            if let Some(text) = part.get("text").and_then(|x| x.as_str()) {
                if !text.is_empty() {
                    if let Some(role) = self.role_chunk() {
                        out.push(role);
                    }
                    out.push(self.chat_chunk(json!({ "content": text }), None));
                }
                continue;
            }
            if let Some(call) = part.get("functionCall") {
                self.absorb_function_call(call, &mut out);
            }
        }

        // 结束：finishReason
        if let Some(reason) = candidate.get("finishReason").and_then(|x| x.as_str()) {
            let has_tool = !self.tools.is_empty();
            let finish = crate::protocol::gemini_finish_reason(Some(reason), has_tool);
            if let Some(role) = self.role_chunk() {
                out.push(role);
            }
            out.push(self.chat_chunk(json!({}), Some(finish)));
            self.finished = true;
        }

        out
    }

    fn finish(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.finished {
            let has_tool = !self.tools.is_empty();
            let finish = if has_tool { "tool_calls" } else { "stop" };
            if let Some(role) = self.role_chunk() {
                out.push(role);
            }
            out.push(self.chat_chunk(json!({}), Some(finish)));
            self.finished = true;
        }
        out
    }
}

impl GeminiUpstreamSseState {
    /// Gemini usageMetadata → 三桶 token
    fn absorb_usage(&mut self, usage: &Value) {
        let prompt = usage
            .get("promptTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let total = usage
            .get("totalTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cached = usage
            .get("cachedContentTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        self.input_tokens = prompt;
        self.output_tokens = total.saturating_sub(prompt);
        self.cache_read = cached;
    }
}
