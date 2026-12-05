//! Responses SSE 上游 → chat SSE 转换（上游说 Responses、下游说 chat 时用）。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/streaming_codex_chat.rs` 的
//! 反方向思路，MIT License, Copyright (c) 2025 Jason Young）。
//!
//! 为什么需要：多路协议路径下，“客户端 chat + 上游 Responses”要走这条，
//! 不能再全转 chat（那会把 Responses 独有语义降级）。

use crate::protocol_stream::SseTransformer;
use serde_json::{Value, json};

/// Responses SSE → chat SSE 状态机
pub struct ResponsesUpstreamSseState {
    /// 已发出的文本累积（用于 finish 时补 role 块）
    pub(crate) started: bool,
    pub(crate) role_sent: bool,
    pub(crate) finished: bool,
    /// output_index → function_call 的 id/name/arguments
    pub(crate) tools: std::collections::HashMap<u64, (String, String, String)>,
    /// output_index → reasoning 累积文本
    pub(crate) reasoning: std::collections::HashMap<u64, String>,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_creation: u64,
    pub(crate) model: String,
    pub(crate) response_id: String,
}

impl ResponsesUpstreamSseState {
    pub fn new() -> Self {
        Self {
            started: false,
            role_sent: false,
            finished: false,
            tools: std::collections::HashMap::new(),
            reasoning: std::collections::HashMap::new(),
            input_tokens: 0,
            output_tokens: 0,
            cache_read: 0,
            cache_creation: 0,
            model: String::new(),
            response_id: String::new(),
        }
    }

    pub fn usage(&self) -> (Option<i64>, Option<i64>, Option<i64>, Option<i64>) {
        (
            Some(self.input_tokens as i64),
            Some(self.output_tokens as i64),
            Some(self.cache_read as i64),
            Some(self.cache_creation as i64),
        )
    }

    fn chat_delta(delta: &Value) -> String {
        format!(
            "data: {}\n\n",
            serde_json::to_string(&json!({"choices": [{"delta": delta.clone(), "index": 0}]}))
                .unwrap_or_default()
        )
    }

    /// chat 角色块（第一个 delta 前发）
    fn role_chunk(&mut self) -> Option<String> {
        if self.role_sent {
            return None;
        }
        self.role_sent = true;
        Some(Self::chat_delta(&json!({"role": "assistant"})))
    }
}

impl Default for ResponsesUpstreamSseState {
    fn default() -> Self {
        Self::new()
    }
}

impl SseTransformer for ResponsesUpstreamSseState {
    fn push(&mut self, data: &str) -> Vec<String> {
        let mut out = Vec::new();
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return out;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            return out;
        };
        let etype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");

        match etype {
            "response.created" | "response.in_progress" => {
                let resp = v.get("response").unwrap_or(&v);
                if let Some(m) = resp.get("model").and_then(|x| x.as_str()) {
                    self.model = m.to_string();
                }
                if let Some(id) = resp.get("id").and_then(|x| x.as_str()) {
                    self.response_id = id.to_string();
                }
                if let Some(u) = resp.get("usage") {
                    self.absorb_usage(u);
                }
            }
            "response.output_item.added" => {
                let oi = v.get("output_index").and_then(|x| x.as_u64()).unwrap_or(0);
                let item = v.get("item").unwrap_or(&Value::Null);
                if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                    let id = item
                        .get("call_id")
                        .and_then(|x| x.as_str())
                        .or_else(|| item.get("id").and_then(|x| x.as_str()))
                        .unwrap_or("")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    self.tools.insert(oi, (id, name, String::new()));
                }
            }
            "response.output_text.delta" => {
                let delta = v.get("delta").and_then(|x| x.as_str()).unwrap_or("");
                if !delta.is_empty() {
                    if let Some(role) = self.role_chunk() {
                        out.push(role);
                    }
                    out.push(Self::chat_delta(&json!({"content": delta})));
                }
            }
            "response.reasoning_summary_text.delta" => {
                let delta = v.get("delta").and_then(|x| x.as_str()).unwrap_or("");
                if !delta.is_empty() {
                    let oi = v.get("output_index").and_then(|x| x.as_u64()).unwrap_or(0);
                    self.reasoning.entry(oi).or_default().push_str(delta);
                }
            }
            "response.function_call_arguments.delta" => {
                let delta = v.get("delta").and_then(|x| x.as_str()).unwrap_or("");
                if !delta.is_empty() {
                    let oi = v.get("output_index").and_then(|x| x.as_u64()).unwrap_or(0);
                    if let Some(t) = self.tools.get_mut(&oi) {
                        t.2.push_str(delta);
                    }
                }
            }
            "response.output_item.done" => {
                let oi = v.get("output_index").and_then(|x| x.as_u64()).unwrap_or(0);
                let item = v.get("item").unwrap_or(&Value::Null);
                // 有些上游把完整 arguments 放在 done 里（没发过 delta）
                if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                    let args = item.get("arguments").and_then(|x| x.as_str()).unwrap_or("");
                    if let Some(t) = self.tools.get_mut(&oi) {
                        if t.2.trim().is_empty() && !args.trim().is_empty() {
                            t.2 = args.to_string();
                        }
                    }
                }
                // 思考文本转成 chat 的 reasoning_content
                if item.get("type").and_then(|t| t.as_str()) == Some("reasoning") {
                    let text = crate::protocol::reasoning_summary_text(item);
                    if !text.is_empty() {
                        self.reasoning.entry(oi).or_default().push_str(&text);
                    }
                }
            }
            "response.completed" | "response.incomplete" => {
                let resp = v.get("response").unwrap_or(&v);
                if let Some(u) = resp.get("usage") {
                    self.absorb_usage(u);
                }
                // 收尾：思考文本 + 工具调用
                let reasoning_text: String = self.reasoning.values().cloned().collect();
                if !reasoning_text.is_empty() {
                    if let Some(role) = self.role_chunk() {
                        out.push(role);
                    }
                    out.push(Self::chat_delta(
                        &json!({"reasoning_content": reasoning_text}),
                    ));
                }
                let tools: Vec<Value> = self
                    .tools
                    .values()
                    .map(|(id, name, args)| {
                        json!({
                            "id": id,
                            "type": "function",
                            "function": {"name": name, "arguments": if args.trim().is_empty() { "{}".to_string() } else { args.clone() }}
                        })
                    })
                    .collect();
                if !tools.is_empty() {
                    if let Some(role) = self.role_chunk() {
                        out.push(role);
                    }
                    out.push(Self::chat_delta(&json!({"tool_calls": tools})));
                }
            }
            "response.failed" => {
                let resp = v.get("response").unwrap_or(&v);
                let msg = resp
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("upstream failed");
                out.push(format!(
                    "data: {}\n\n",
                    serde_json::to_string(&json!({
                        "error": {"message": msg, "type": "api_error"}
                    }))
                    .unwrap_or_default()
                ));
            }
            _ => {}
        }
        out
    }

    fn finish(&mut self) -> Vec<String> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;
        vec!["data: [DONE]\n\n".to_string()]
    }
}

impl ResponsesUpstreamSseState {
    /// 吸收 Responses usage（input_tokens / output_tokens / details.cached_tokens）
    fn absorb_usage(&mut self, u: &Value) {
        if let Some(v) = u.get("input_tokens").and_then(|x| x.as_u64()) {
            self.input_tokens = v;
        }
        if let Some(v) = u.get("output_tokens").and_then(|x| x.as_u64()) {
            self.output_tokens = v;
        }
        if let Some(v) = u
            .get("input_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(|x| x.as_u64())
        {
            self.cache_read = v;
        }
        if let Some(v) = u
            .get("input_tokens_details")
            .and_then(|d| d.get("cache_creation_tokens"))
            .and_then(|x| x.as_u64())
        {
            self.cache_creation = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_delta_becomes_chat_content() {
        let mut st = ResponsesUpstreamSseState::new();
        let out = st.push(r#"{"type":"response.output_text.delta","delta":"你好"}"#);
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("\"role\":\"assistant\""));
        assert!(out[1].contains("\"content\":\"你好\""));
    }

    #[test]
    fn function_call_args_accumulate() {
        let mut st = ResponsesUpstreamSseState::new();
        st.push(r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"c1","name":"search"}}"#);
        st.push(r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"q\":"}"#);
        st.push(r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"1}"}"#);
        let out = st.push(r#"{"type":"response.completed","response":{"usage":{"input_tokens":5,"output_tokens":2}}}"#);
        let merged = out.join("");
        assert!(merged.contains("\"name\":\"search\""));
        assert!(merged.contains("tool_calls"));
        assert_eq!(st.usage().0, Some(5));
        assert_eq!(st.usage().1, Some(2));
    }

    #[test]
    fn reasoning_delta_becomes_reasoning_content() {
        let mut st = ResponsesUpstreamSseState::new();
        st.push(r#"{"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"想一下"}"#);
        let out = st.push(r#"{"type":"response.completed","response":{}}"#);
        assert!(out.join("").contains("reasoning_content"));
        assert!(out.join("").contains("想一下"));
    }

    #[test]
    fn finish_emits_done() {
        let mut st = ResponsesUpstreamSseState::new();
        assert_eq!(st.finish(), vec!["data: [DONE]\n\n".to_string()]);
        // 幂等
        assert!(st.finish().is_empty());
    }
}
