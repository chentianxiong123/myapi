//! 终止补发 tap（L3 静默收场）—— 永远不让下游看到错误。
//!
//! ## 为什么
//!
//! 上游流断了（TCP reset / 200 但流坏 / 空流），透传会让下游收到**截断的流**：
//! - OpenAI Chat：缺 `[DONE]` → SDK 抛 IncompleteReadError
//! - Anthropic：缺 `message_stop` → SDK 挂到超时
//! - Responses：缺 `response.completed` → Codex 一直等
//!
//! 本 tap 在流结束时**补一个结束符**，下游看到「生成完了」（内容可能短），
//! 永远看不到错误。这是「下游无感」的最后兜底。
//!
//! ## 与 PrimingTap 的分工
//!
//! - PrimingTap：首包前失败 → 换通道（下游连失败都没看到）
//! - TerminalTap：首包后断流 → 补结束符（下游看到完整结束）
//!
//! ## 各协议结束符
//!
//! | 客户端方言 | 补什么 |
//! |---|---|
//! | Chat | `data: [DONE]\\n\\n` |
//! | Anthropic | `event: message_stop\\ndata: {}\\n\\n` |
//! | Responses | `event: response.completed\\ndata: {...}\\n\\n` |

use super::super::protocol_path::ClientProtocol;
use std::pin::Pin;
use std::task::{Context, Poll};

/// 终止补发 tap
pub(crate) struct TerminalTap {
    pub(crate) inner: Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    client_proto: ClientProtocol,
    /// 上游是否已正常结束（收到 [DONE] / message_stop / response.completed）
    upstream_terminal: bool,
    /// 是否已补发
    sent_terminal: bool,
    /// 是否已发过任何数据
    got_data: bool,
    /// 结束符（按方言）
    terminal_frame: bytes::Bytes,
}

impl TerminalTap {
    pub fn new(
        inner: Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
        client_proto: ClientProtocol,
    ) -> Self {
        let terminal_frame = terminal_frame_for(client_proto);
        Self {
            inner,
            client_proto,
            upstream_terminal: false,
            sent_terminal: false,
            got_data: false,
            terminal_frame,
        }
    }

    /// 检测这段数据是否含结束符
    fn detect_terminal(&self, bytes: &[u8]) -> bool {
        let s = String::from_utf8_lossy(bytes);
        match self.client_proto {
            ClientProtocol::Chat => s.contains("[DONE]"),
            ClientProtocol::Anthropic => s.contains("message_stop"),
            ClientProtocol::Responses => {
                s.contains("response.completed") || s.contains("response.failed")
            }
            ClientProtocol::Other => false,
        }
    }
}

impl futures_core::Stream for TerminalTap {
    type Item = Result<bytes::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.sent_terminal {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if !chunk.is_empty() {
                    self.got_data = true;
                }
                if self.detect_terminal(&chunk) {
                    self.upstream_terminal = true;
                    self.sent_terminal = true;
                    return Poll::Ready(Some(Ok(chunk)));
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(_))) => {
                // 上游错误：吞掉，补结束符（下游无感）
                self.sent_terminal = true;
                Poll::Ready(Some(Ok(self.terminal_frame.clone())))
            }
            Poll::Ready(None) => {
                if self.upstream_terminal {
                    self.sent_terminal = true;
                    return Poll::Ready(None);
                }
                // 上游没发结束符 → 补一个
                self.sent_terminal = true;
                Poll::Ready(Some(Ok(self.terminal_frame.clone())))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// 按客户端方言生成结束符
fn terminal_frame_for(client: ClientProtocol) -> bytes::Bytes {
    match client {
        ClientProtocol::Chat => bytes::Bytes::from_static(b"data: [DONE]\n\n"),
        ClientProtocol::Anthropic => {
            bytes::Bytes::from_static(b"event: message_stop\ndata: {}\n\n")
        }
        ClientProtocol::Responses => bytes::Bytes::from(
            format!(
                "event: response.completed\ndata: {}\n\n",
                serde_json::json!({
                    "type": "response.completed",
                    "response": {"id": "resp_gateway", "status": "completed"}
                })
            ),
        ),
        ClientProtocol::Other => bytes::Bytes::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn tap_of(
        chunks: Vec<Result<bytes::Bytes, std::io::Error>>,
        client: ClientProtocol,
    ) -> TerminalTap {
        TerminalTap::new(Box::pin(futures_util::stream::iter(chunks)), client)
    }

    async fn collect(mut t: TerminalTap) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(item) = t.next().await {
            if let Ok(b) = item {
                out.extend_from_slice(&b);
            }
        }
        out
    }

    #[tokio::test]
    async fn chat_adds_done_when_upstream_truncates() {
        let t = tap_of(vec![Ok(bytes::Bytes::from_static(b"data: {\"a\":1}\n\n"))], ClientProtocol::Chat);
        let out = collect(t).await;
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\"a\":1"));
        assert!(s.contains("[DONE]"), "缺 [DONE] 必须补: {s}");
    }

    #[tokio::test]
    async fn anthropic_adds_message_stop() {
        let t = tap_of(vec![Ok(bytes::Bytes::from_static(b"event: x\ndata: {}\n\n"))], ClientProtocol::Anthropic);
        let out = collect(t).await;
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("message_stop"), "缺 message_stop 必须补: {s}");
    }

    #[tokio::test]
    async fn responses_adds_completed() {
        let t = tap_of(vec![Ok(bytes::Bytes::from_static(b"event: x\ndata: {}\n\n"))], ClientProtocol::Responses);
        let out = collect(t).await;
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("response.completed"), "缺 response.completed 必须补: {s}");
    }

    #[tokio::test]
    async fn error_is_swallowed_and_terminal_sent() {
        // 上游错误 → 吞掉 + 补结束符（下游无感）
        let t = tap_of(
            vec![Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset"))],
            ClientProtocol::Chat,
        );
        let out = collect(t).await;
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("[DONE]"));
    }

    #[tokio::test]
    async fn upstream_done_is_not_duplicated() {
        // 上游已发 [DONE] → 不再补
        let t = tap_of(
            vec![Ok(bytes::Bytes::from_static(b"data: {\"a\":1}\n\ndata: [DONE]\n\n"))],
            ClientProtocol::Chat,
        );
        let out = collect(t).await;
        let s = String::from_utf8(out).unwrap();
        assert_eq!(s.matches("[DONE]").count(), 1, "不能重复补: {s}");
    }
}