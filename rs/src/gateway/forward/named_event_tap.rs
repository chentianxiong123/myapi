//! 命名事件 SSE 流包装：把「上游 SSE 帧」喂给「命名事件状态机」。
//!
//! 背景：Responses / Anthropic 的 SSE 是**命名事件**模型
//! （`event: response.output_text.delta` + `data: {...}`），
//! 而现有的 `SseTransformer` 只处理裸 `data:` 行（chat 的 chunk 模型）。
//! 直转路径（anthropic ↔ responses）必须按事件名分派，所以需要这一层。
//!
//! 协议层与状态机层分开：协议层只管「切帧 + 取事件名」，状态机管「事件 → 事件」。

use serde_json::Value;
use std::pin::Pin;

/// Anthropic SSE → Responses SSE 状态机（命名事件接口适配）
pub(crate) struct AnthropicToResponsesAdapter(
    pub(crate) crate::protocol_stream::AnthropicToResponsesState,
);

impl NamedSseTransformer for AnthropicToResponsesAdapter {
    fn push_event(&mut self, event: &str, data: &str) -> Vec<String> {
        self.0.push_named(event, data)
    }
    fn finish_named(&mut self) -> Vec<String> {
        self.0.finish()
    }
}

/// Responses SSE → Anthropic SSE 状态机（命名事件接口适配）
pub(crate) struct ResponsesToAnthropicAdapter(
    pub(crate) crate::protocol_stream::ResponsesToAnthropicState,
);

impl NamedSseTransformer for ResponsesToAnthropicAdapter {
    fn push_event(&mut self, event: &str, data: &str) -> Vec<String> {
        self.0.push_named(event, data)
    }
    fn finish_named(&mut self) -> Vec<String> {
        self.0.finish_stream()
    }
}

/// 命名事件状态机接口
pub trait NamedSseTransformer {
    /// 处理一个事件，返回目标协议的 SSE 帧（完整字符串，可能多帧）
    fn push_event(&mut self, event: &str, data: &str) -> Vec<String>;
    /// 流结束时的收尾
    fn finish_named(&mut self) -> Vec<String>;
}

/// 上游 SSE 帧 → 命名事件状态机 → 目标 SSE 帧
pub(crate) struct NamedEventTap {
    pub(crate) inner: Pin<
        Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
    >,
    pub(crate) state: Box<dyn NamedSseTransformer + Send>,
    /// 按字节缓冲（防 UTF-8 跨 chunk 破坏）
    pub(crate) buf: Vec<u8>,
    /// 当前帧累积
    pub(crate) frame: String,
    /// 当前帧的事件名
    pub(crate) event: String,
    pub(crate) finished: bool,
}

impl NamedEventTap {
    pub(crate) fn new(
        inner: impl futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
        state: Box<dyn NamedSseTransformer + Send>,
    ) -> Self {
        Self {
            inner: Box::pin(inner),
            state,
            buf: Vec::new(),
            frame: String::new(),
            event: String::new(),
            finished: false,
        }
    }

    /// 处理一个完整帧的内部逻辑：抽出事件名与 data，交给状态机
    fn dispatch(&mut self, frame: &str) -> Vec<String> {
        let mut event = std::mem::take(&mut self.event);
        let mut data = String::new();
        for line in frame.lines() {
            let t = line.trim();
            if let Some(e) = t.strip_prefix("event:") {
                event = e.trim().to_string();
            } else if let Some(d) = t.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(d.trim());
            }
        }
        if data.is_empty() {
            return Vec::new();
        }
        self.state.push_event(&event, data.trim())
    }
}

impl futures_core::Stream for NamedEventTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            // 找帧边界（空行）或行边界
            if let Some(pos) = this.frame.find("\n\n") {
                let frame = this.frame[..pos].to_string();
                this.frame = this.frame[pos + 2..].to_string();
                let out = this.dispatch(&frame);
                if !out.is_empty() {
                    return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                }
                continue;
            }
            if let Some(pos) = this.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = this.buf.drain(..=pos).collect();
                // drain(..=pos) 已含行尾换行符，**不要再补 \n**（否则行尾变 \n\n，帧边界会被提前误判）
                this.frame.push_str(&String::from_utf8_lossy(&line));
                continue;
            }
            match this.inner.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.buf.extend_from_slice(&chunk);
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    // 流结束：处理残余帧 + 收尾
                    if !this.buf.is_empty() {
                        let rest = std::mem::take(&mut this.buf);
                        this.frame.push_str(&String::from_utf8_lossy(&rest));
                    }
                    if !this.frame.trim().is_empty() {
                        let frame = std::mem::take(&mut this.frame);
                        let out = this.dispatch(&frame);
                        if !out.is_empty() {
                            return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                        }
                    }
                    if !this.finished {
                        this.finished = true;
                        let out = this.state.finish_named();
                        if !out.is_empty() {
                            return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                        }
                    }
                    return std::task::Poll::Ready(None);
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

/// 让 `Value` 导入不被误判（状态机用 JSON 值做事件负载）
#[allow(dead_code)]
fn _value_placeholder(_v: &Value) {}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::json;

    struct Echo;
    impl NamedSseTransformer for Echo {
        fn push_event(&mut self, event: &str, data: &str) -> Vec<String> {
            vec![format!("event: out.{event}\ndata: {data}\n\n")]
        }
        fn finish_named(&mut self) -> Vec<String> {
            vec!["event: out.end\ndata: {}\n\n".to_string()]
        }
    }

    #[tokio::test]
    async fn frames_are_dispatched_by_event_name() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![Ok(bytes::Bytes::from(
            "event: response.created\ndata: {\"type\":\"response.created\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\"}\n\n",
        ))];
        let tap = NamedEventTap::new(futures_util::stream::iter(chunks), Box::new(Echo));
        let out: Vec<String> = futures_util::StreamExt::map(tap, |r| {
            String::from_utf8_lossy(&r.unwrap()).to_string()
        })
        .collect::<Vec<_>>()
        .await;
        let merged = out.join("");
        assert!(merged.contains("event: out.response.created"));
        assert!(merged.contains("event: out.response.completed"));
    }

    #[tokio::test]
    async fn truncated_stream_gets_finish() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![Ok(bytes::Bytes::from(
            "event: response.created\ndata: {\"type\":\"response.created\"}\n\n",
        ))];
        let tap = NamedEventTap::new(futures_util::stream::iter(chunks), Box::new(Echo));
        let out: Vec<String> = futures_util::StreamExt::map(tap, |r| {
            String::from_utf8_lossy(&r.unwrap()).to_string()
        })
        .collect::<Vec<_>>()
        .await;
        assert!(out.join("").contains("event: out.end"));
    }

    #[test]
    fn json_placeholder_is_used() {
        let _ = json!({"a":1});
    }
}
