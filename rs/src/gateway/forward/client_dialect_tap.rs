//! chat SSE → 客户端方言 SSE 的字节流 tap。
//!
//! 多路协议路径的第二段：上游响应先在 forward 内过 chat 内核 tap 链
//! （usage 抓取 / 思维链归一 / 工具整流 / 退化预读），得到 chat SSE，
//! 再由本 tap 转成客户端要的方言（Anthropic 或 Responses）。
//!
//! 原生直通（Native）路径不走本 tap——上游方言 == 客户端方言时原样透传，零损耗。

use crate::protocol_stream::SseTransformer;
use futures_core::Stream;
use std::pin::Pin;

/// 客户端方言流式转换器（按方言选具体状态机）
pub(crate) enum ClientDialectTransformer {
    /// chat SSE → Anthropic SSE
    Anthropic(crate::protocol_stream::AnthropicSseState),
    /// chat SSE → Responses SSE
    Responses(crate::protocol_stream::ResponsesSseState),
}

impl ClientDialectTransformer {
    fn push(&mut self, data: &str) -> Vec<String> {
        match self {
            ClientDialectTransformer::Anthropic(s) => s.push(data),
            ClientDialectTransformer::Responses(s) => s.push(data),
        }
    }

    fn finish(&mut self) -> Vec<String> {
        match self {
            ClientDialectTransformer::Anthropic(s) => s.finish(),
            ClientDialectTransformer::Responses(s) => s.finish(),
        }
    }
}

/// 把 chat SSE 流转成客户端方言 SSE 流
pub(crate) struct ClientDialectTap {
    pub(crate) inner: Pin<
        Box<dyn Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>,
    >,
    pub(crate) state: ClientDialectTransformer,
    pub(crate) buf: String,
    pub(crate) finished: bool,
}

impl ClientDialectTap {
    pub(crate) fn new(
        inner: impl Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
        state: ClientDialectTransformer,
    ) -> Self {
        Self {
            inner: Box::pin(inner),
            state,
            buf: String::new(),
            finished: false,
        }
    }
}

impl Stream for ClientDialectTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(pos) = this.buf.find('\n') {
                let line = this.buf[..pos].trim().to_string();
                this.buf = this.buf[pos + 1..].to_string();
                if let Some(data) = line.strip_prefix("data:") {
                    let trimmed = data.trim();
                    if trimmed == "[DONE]" {
                        // chat 的 [DONE] → 目标方言的收尾
                        let out = this.state.finish();
                        this.finished = true;
                        if !out.is_empty() {
                            return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                        }
                        return std::task::Poll::Ready(None);
                    }
                    let out = this.state.push(trimmed);
                    if !out.is_empty() {
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                    }
                }
                continue;
            }
            match this.inner.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.buf.push_str(&String::from_utf8_lossy(&chunk));
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    // 流结束：收尾
                    let out = if this.finished {
                        Vec::new()
                    } else {
                        this.finished = true;
                        this.state.finish()
                    };
                    if !out.is_empty() {
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                    }
                    return std::task::Poll::Ready(None);
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

/// 客户端方言 → 流式转换器
pub(crate) fn client_dialect_transformer(
    proto: crate::gateway::protocol_path::ClientProtocol,
) -> Option<ClientDialectTransformer> {
    use crate::gateway::protocol_path::ClientProtocol;
    match proto {
        ClientProtocol::Anthropic => Some(ClientDialectTransformer::Anthropic(
            crate::protocol_stream::AnthropicSseState::new(),
        )),
        ClientProtocol::Responses => Some(ClientDialectTransformer::Responses(
            crate::protocol_stream::ResponsesSseState::new(),
        )),
        ClientProtocol::Chat | ClientProtocol::Other => None,
    }
}

/// 让 `SseTransformer` 的 `push` 可用（状态机实现了该 trait）
fn _assert_impl(_t: &dyn SseTransformer) {}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::Value;
    use serde_json::json;

    fn chat_chunk(delta: Value) -> String {
        format!(
            "data: {}\n\n",
            serde_json::to_string(&json!({"choices": [{"delta": delta, "index": 0}]})).unwrap()
        )
    }

    #[tokio::test]
    async fn chat_stream_becomes_anthropic_stream() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![
            Ok(bytes::Bytes::from(chat_chunk(json!({"role": "assistant"})))),
            Ok(bytes::Bytes::from(chat_chunk(json!({"content": "你好"})))),
            Ok(bytes::Bytes::from("data: [DONE]\n\n")),
        ];
        let stream = futures_util::stream::iter(chunks);
        let tap = ClientDialectTap::new(
            stream,
            ClientDialectTransformer::Anthropic(crate::protocol_stream::AnthropicSseState::new()),
        );
        let out: Vec<String> = futures_util::StreamExt::map(tap, |r| {
            String::from_utf8_lossy(&r.unwrap()).to_string()
        })
        .collect::<Vec<_>>()
        .await;
        let merged = out.join("");
        assert!(merged.contains("event: message_start"));
        assert!(merged.contains("你好"));
        assert!(merged.contains("event: message_stop"));
    }

    #[tokio::test]
    async fn chat_stream_becomes_responses_stream() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![
            Ok(bytes::Bytes::from(chat_chunk(json!({"role": "assistant"})))),
            Ok(bytes::Bytes::from(chat_chunk(json!({"content": "hi"})))),
            Ok(bytes::Bytes::from("data: [DONE]\n\n")),
        ];
        let stream = futures_util::stream::iter(chunks);
        let tap = ClientDialectTap::new(
            stream,
            ClientDialectTransformer::Responses(crate::protocol_stream::ResponsesSseState::new()),
        );
        let out: Vec<String> = futures_util::StreamExt::map(tap, |r| {
            String::from_utf8_lossy(&r.unwrap()).to_string()
        })
        .collect::<Vec<_>>()
        .await;
        let merged = out.join("");
        assert!(merged.contains("response.created"));
        assert!(merged.contains("hi"));
        assert!(merged.contains("response.completed"));
    }

    #[tokio::test]
    async fn chat_dialect_has_no_transformer() {
        assert!(client_dialect_transformer(crate::gateway::protocol_path::ClientProtocol::Chat).is_none());
    }
}
