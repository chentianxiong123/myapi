//! reasoning_guard_tap（思维链退化看门狗 Tap）
//!
//! 从 SSE 流里**只抽 reasoning 通道**的文本（`reasoning_content` / `reasoning` / `thinking`），
//! 喂给 [`RepetitionGuard`] 检测退化。
//!
//! # 为什么必须单独抽 reasoning 通道
//!
//! 实测证据：
//! - Roo Code：只检查 tool call 不检查 reasoning content → reasoning-only 退化漏检
//! - Cursor 官方：Auto 模式下 loop detection「sometimes doesn't catch a loop in the thinking block」
//! - DSH #10993：8 个严重退化 step 全是 CoT 复读，content 正常
//!
//! 如果对整个 SSE 字节流做检测，JSON 结构（`{"choices":[{"delta":{"reasoning_content":"` ）
//! 会淹没有效信号——所以必须先解析出纯 reasoning 文本。
//!
//! # 为什么用「缓冲探测」而不是「流内掐断」
//!
//! 流内掐断的问题：客户端已经收到一部分 reasoning，**污染阈值未知**
//! （多少字符的循环会重新播种模型，没有公开数据）。
//!
//! 缓冲探测：先缓冲 N 个字符再放行。退化时**客户端一个字节都没收到**，
//! 网关可以完整丢弃并换模型重试 → 客户端无感、循环内容不落盘。
//! 代价是首字延迟增加 N 个字符的生成时间。

use crate::gateway::{RepetitionAction, RepetitionConfig};

/// 从一条 SSE data 的 JSON 里抽出 reasoning 通道的文本片段。
///
/// 覆盖各协议常见字段名：
/// - OpenAI 风格：`choices[].delta.reasoning_content`
/// - 部分中转：`choices[].delta.reasoning`
/// - Anthropic 风格：`delta.thinking` / `thinking_delta`
/// - Responses 风格：`response.reasoning_summary_text.delta` 等 reasoning 事件
pub fn extract_reasoning_text(data: &str) -> Vec<String> {
    let body = data.trim();
    if body.is_empty() || body == "[DONE]" {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    // chat 风格：choices[].delta.*
    if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
        for choice in choices {
            let Some(delta) = choice.get("delta") else { continue };
            for key in ["reasoning_content", "reasoning", "thinking"] {
                if let Some(s) = delta.get(key).and_then(|x| x.as_str()) {
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                }
            }
            // reasoning_summary 数组
            if let Some(arr) = delta.get("reasoning_summary").and_then(|x| x.as_array()) {
                for item in arr {
                    if let Some(s) = item.get("text").and_then(|x| x.as_str()) {
                        if !s.is_empty() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
        }
    }

    // Anthropic 风格：content_block_delta.delta.thinking / thinking_delta
    if let Some(delta) = v.get("delta") {
        for key in ["thinking", "thinking_delta"] {
            if let Some(s) = delta.get(key).and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }
    // Anthropic content_block_start 的 thinking 块
    if let Some(cb) = v.get("content_block") {
        if cb.get("type").and_then(|t| t.as_str()) == Some("thinking") {
            if let Some(s) = cb.get("thinking").and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }

    // Responses 风格：只认 reasoning 事件，绝不把 output_text.delta 当 reasoning。
    match v.get("type").and_then(|t| t.as_str()) {
        Some("response.reasoning_summary_text.delta") => {
            if let Some(s) = v.get("delta").and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
        Some("response.reasoning_summary_text.done") => {
            if let Some(s) = v.get("text").and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
        Some("response.reasoning_summary_part.added") => {
            if let Some(s) = v.pointer("/part/text").and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
        Some("response.output_item.added" | "response.output_item.done") => {
            if v.pointer("/item/type").and_then(|x| x.as_str()) == Some("reasoning") {
                if let Some(arr) = v.pointer("/item/summary").and_then(|x| x.as_array()) {
                    for item in arr {
                        if let Some(s) = item.get("text").and_then(|x| x.as_str()) {
                            if !s.is_empty() {
                                out.push(s.to_string());
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }

    out
}

/// 判断一条 SSE data 是否已经进入**可见内容 / 工具调用**阶段。
///
/// 用途：不产出 reasoning 的模型（纯 content 流）不能被探测缓冲到整条流结束，
/// 否则会把真流式变成一次性返回。role、metadata、usage 不算内容阶段。
fn has_content_payload(data: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
        for choice in choices {
            let Some(delta) = choice.get("delta") else { continue };
            if delta.get("content").and_then(|x| x.as_str()).is_some_and(|s| !s.is_empty()) {
                return true;
            }
            if delta.get("tool_calls").and_then(|x| x.as_array()).is_some_and(|a| !a.is_empty()) {
                return true;
            }
            if delta.get("function_call").is_some() {
                return true;
            }
        }
    }
    match v.get("type").and_then(|t| t.as_str()) {
        Some("response.output_text.delta" | "response.function_call_arguments.delta") => true,
        Some("content_block_delta") => {
            matches!(v.pointer("/delta/type").and_then(|x| x.as_str()), Some("text_delta" | "input_json_delta"))
        }
        Some("content_block_start") => {
            matches!(v.pointer("/content_block/type").and_then(|x| x.as_str()), Some("text" | "tool_use"))
        }
        _ => false,
    }
}

/// 探测裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeVerdict {
    /// 未见退化：放行（附已缓冲的前缀）。
    Pass,
    /// 退化：应丢弃整个响应并换模型重试。
    Degenerate { reason: String, chars: usize },
}

/// 思维链退化看门狗 Tap。
///
/// 行为取决于 `probe_tokens`：
/// - `> 0`：**缓冲模式** —— 累积到 probe_tokens 字符、或进入 content/tool 阶段后放行
/// - `== 0`：**流内模式** —— 第一条 SSE data 后即放行，后续不再检测
///
/// 一旦放行就不再检测：网关已经不能无感重试，只能把后续退化留给客户端/引擎层处理。
pub struct ReasoningGuardTap {
    pub(crate) inner: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    pub(crate) guard: crate::protocol_stream::RepetitionGuard,
    pub(crate) action: RepetitionAction,
    /// 探测阈值：累积多少 reasoning 字符后放行（0 = 不缓冲）。
    pub(crate) probe_tokens: usize,
    /// 缓冲模式下已缓冲的原始字节。
    pub(crate) pending: Vec<u8>,
    /// pending 中已扫描到的位置（完整 SSE 行不重复检测）。
    pub(crate) scan_pos: usize,
    /// 已释放字节数（>0 表示已过探测期）。
    pub(crate) released_bytes: usize,
    /// 检测到的 reasoning 字符数。
    pub(crate) reasoning_chars: usize,
    /// 是否已进入可见内容 / 工具调用阶段。
    pub(crate) saw_content: bool,
    /// 探测定性：None = 尚未出结论；Some = 已判定（Pass 或 Degenerate）。
    pub(crate) verdict: Option<ProbeVerdict>,
    /// 是否已结束（退化时截断）。
    pub(crate) done: bool,
    /// flag 模式是否已经记录过（避免每个字符重复刷日志）。
    pub(crate) flagged: bool,
}

impl ReasoningGuardTap {
    pub fn new(
        stream: impl futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
        cfg: &RepetitionConfig,
    ) -> Self {
        Self {
            inner: Box::pin(stream),
            guard: crate::protocol_stream::RepetitionGuard::new(cfg.clone()),
            action: cfg.action,
            probe_tokens: cfg.probe_tokens,
            pending: Vec::new(),
            scan_pos: 0,
            released_bytes: 0,
            reasoning_chars: 0,
            saw_content: false,
            verdict: None,
            done: false,
            flagged: false,
        }
    }

    /// 是否已判定为退化。
    pub fn is_degenerate(&self) -> bool {
        matches!(self.verdict, Some(ProbeVerdict::Degenerate { .. }))
    }

    /// 退化裁决（若有）。
    pub fn degenerate_reason(&self) -> Option<(String, usize)> {
        match &self.verdict {
            Some(ProbeVerdict::Degenerate { reason, chars }) => Some((reason.clone(), *chars)),
            _ => None,
        }
    }

    /// 处理一条 SSE data 行，喂给检测器。
    fn inspect_line(&mut self, line: &str) {
        if self.verdict.is_none() && !self.flagged {
            for text in extract_reasoning_text(line) {
                self.reasoning_chars += text.chars().count();
                if let Some(ev) = self.guard.feed(&text) {
                    if self.action == RepetitionAction::Flag {
                        if !self.flagged {
                            crate::gateway_logs::sys_log("warn", "degeneration", &format!(
                                "reasoning degeneration detected: {} (chars={})",
                                ev.reason.as_str(), ev.chars_seen
                            ));
                            self.flagged = true;
                        }
                        break;
                    }
                    self.verdict = Some(ProbeVerdict::Degenerate {
                        reason: ev.reason.as_str().to_string(),
                        chars: ev.chars_seen,
                    });
                    self.done = true;
                    return;
                }
            }
        }
        if has_content_payload(line) {
            self.saw_content = true;
        }
    }
}

impl futures_core::Stream for ReasoningGuardTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        if this.done {
            return std::task::Poll::Ready(None);
        }

        // 缓冲模式：已过探测期就直接放行 pending 剩余部分。
        if this.released_bytes > 0 {
            if !this.pending.is_empty() {
                let out = std::mem::take(&mut this.pending);
                this.scan_pos = 0;
                return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
            }
            return this.inner.as_mut().poll_next(cx);
        }

        loop {
            // 从 pending 的未扫描部分找完整 SSE 行；只 peek，不 drain。
            // 已扫描的原始字节必须保留到放行，否则 reasoning/content 行会丢失。
            if let Some(rel) = this.pending[this.scan_pos..].iter().position(|&b| b == b'\n') {
                let pos = this.scan_pos + rel;
                let line_str = String::from_utf8_lossy(&this.pending[this.scan_pos..=pos]).to_string();
                if let Some(d) = line_str.trim().strip_prefix("data:") {
                    this.inspect_line(d);
                }
                this.scan_pos = pos + 1;
                if this.done {
                    // 退化：丢弃已缓冲内容，一个字节都不发。
                    // 返回一个空分片（而非 None）——让调用方能从 stream 状态读到退化裁决，
                    // 而不是误判为「流正常结束」。
                    this.pending.clear();
                    this.scan_pos = 0;
                    return std::task::Poll::Ready(Some(Ok(bytes::Bytes::new())));
                }
                // 探测期：reasoning 达到阈值、或已经进入 content/tool 阶段、或字节数兜底 → 放行。
                const MAX_PROBE_BYTES: usize = 256 * 1024;
                if this.reasoning_chars >= this.probe_tokens
                    || this.saw_content
                    || this.pending.len() >= MAX_PROBE_BYTES
                {
                    this.released_bytes = 1;
                    let out = std::mem::take(&mut this.pending);
                    this.scan_pos = 0;
                    if !out.is_empty() {
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
                    }
                    continue;
                }
                continue;
            }

            match this.inner.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.pending.extend_from_slice(&chunk);
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    // 流结束：最后一行可能没有换行，先检测再放行。
                    if !this.pending.is_empty() {
                        if this.scan_pos < this.pending.len() {
                            let line = String::from_utf8_lossy(&this.pending[this.scan_pos..]).to_string();
                            if let Some(d) = line.trim().strip_prefix("data:") {
                                this.inspect_line(d);
                            }
                        }
                        if this.done {
                            this.pending.clear();
                            this.scan_pos = 0;
                            return std::task::Poll::Ready(Some(Ok(bytes::Bytes::new())));
                        }
                        let out = std::mem::take(&mut this.pending);
                        this.scan_pos = 0;
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
                    }
                    this.verdict.get_or_insert(ProbeVerdict::Pass);
                    return std::task::Poll::Ready(None);
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_openai_reasoning_content() {
        let line = r#"{"choices":[{"delta":{"reasoning_content":"好。执行。"}}]}"#;
        let got = extract_reasoning_text(line);
        assert_eq!(got, vec!["好。执行。".to_string()]);
    }

    #[test]
    fn extracts_anthropic_thinking() {
        let line = r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hmm"}}"#;
        let got = extract_reasoning_text(line);
        assert_eq!(got, vec!["hmm".to_string()]);
    }

    #[test]
    fn ignores_content_channel() {
        let line = r#"{"choices":[{"delta":{"content":"hello"}}]}"#;
        assert!(extract_reasoning_text(line).is_empty(), "content 通道不参与退化检测");
    }

    #[test]
    fn extracts_reasoning_alias() {
        let line = r#"{"choices":[{"delta":{"reasoning":"thinking here"}}]}"#;
        let got = extract_reasoning_text(line);
        assert_eq!(got, vec!["thinking here".to_string()]);
    }

    #[test]
    fn extracts_responses_reasoning_delta() {
        let line = r#"{"type":"response.reasoning_summary_text.delta","delta":"thinking"}"#;
        assert_eq!(extract_reasoning_text(line), vec!["thinking".to_string()]);
    }

    #[test]
    fn ignores_responses_output_text_delta() {
        let line = r#"{"type":"response.output_text.delta","delta":"visible answer"}"#;
        assert!(extract_reasoning_text(line).is_empty(), "Responses 正文不是 reasoning");
    }

    #[test]
    fn recognizes_content_phase_without_treating_it_as_reasoning() {
        assert!(has_content_payload(r#"{"choices":[{"delta":{"content":"answer"}}]}"#));
        assert!(has_content_payload(r#"{"type":"response.output_text.delta","delta":"answer"}"#));
        assert!(!has_content_payload(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#));
    }
}
