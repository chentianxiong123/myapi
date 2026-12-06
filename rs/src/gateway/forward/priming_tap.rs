//! 首包缓冲 tap（Stream Priming）—— 端到端可控流的第一步。
//!
//! ## 为什么
//!
//! 透传 = 上游 chunk 到了立刻写给客户端 → 上游首包前挂了（TCP reset / 200 但吐 error），
//! 客户端立刻断，网关救不了。
//!
//! 缓冲到**首个语义 chunk**再放行：
//! - 首包前失败 → 还没写给客户端 → 返回 Err → 外层 failover 换通道，**下游无感**
//! - 首包正常 → 缓冲的 chunk 原样接回 + 剩余直透（客户端看到的流和没缓冲一样）
//!
//! ## 与完整缓冲池的关系
//!
//! 这是「池」的最小形态：只缓冲首包，不换写入方。
//! 完整形态（`buffer_pool.rs` + `pump.rs`）还要支持中途换模型续写。
//!
//! ## 上限
//!
//! - 字节上限：防内存爆（256KB）
//! - 时间上限：防首字延迟无限（`first_byte_timeout`）
//! - 超限 → 放弃缓冲，提交（宁可透传也不卡死）

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

/// 首包缓冲 tap
pub(crate) struct StreamPrimingTap {
    pub(crate) inner: Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    /// 缓冲的 chunk（首包前）
    held: Vec<bytes::Bytes>,
    held_bytes: usize,
    /// 是否已放行（首个语义 chunk 已过 / 超上限）
    released: bool,
    /// 上游是否结束
    upstream_done: bool,
    /// 结束前是否拿到过数据
    got_any: bool,
    max_bytes: usize,
    first_byte_timeout: Duration,
    start: std::time::Instant,
}

impl StreamPrimingTap {
    pub fn new(
        inner: Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
        first_byte_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            held: Vec::new(),
            held_bytes: 0,
            released: false,
            upstream_done: false,
            got_any: false,
            max_bytes: 256 * 1024,
            first_byte_timeout,
            start: std::time::Instant::now(),
        }
    }

    /// 这段 chunk 是否算「语义输出」（非空、非纯 SSE 注释/心跳）
    fn is_semantic(bytes: &[u8]) -> bool {
        let s = String::from_utf8_lossy(bytes);
        let t = s.trim();
        if t.is_empty() {
            return false;
        }
        // SSE 注释行（`: keepalive`）不算语义输出
        t.lines().all(|l| l.starts_with(':'))
    }

    fn release(&mut self) -> Vec<bytes::Bytes> {
        self.released = true;
        std::mem::take(&mut self.held)
    }
}

impl futures_core::Stream for StreamPrimingTap {
    type Item = Result<bytes::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.upstream_done {
            return Poll::Ready(None);
        }
        // 已放行 → 直透
        if self.released {
            return self.inner.as_mut().poll_next(cx);
        }
        // 超时 → 放弃缓冲，提交已缓冲的
        if self.start.elapsed() >= self.first_byte_timeout {
            let held = self.release();
            if !held.is_empty() {
                // 先吐缓冲的，下个 poll 再直透
                let mut out = Vec::new();
                for h in held {
                    out.extend_from_slice(&h);
                }
                return Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
            }
            return self.inner.as_mut().poll_next(cx);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                self.got_any = true;
                if Self::is_semantic(&chunk) {
                    // 首个语义 chunk → 缓冲的 + 这个一起吐，之后直透
                    let mut out = Vec::new();
                    for h in self.held.drain(..) {
                        out.extend_from_slice(&h);
                    }
                    out.extend_from_slice(&chunk);
                    self.released = true;
                    return Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
                }
                // 非语义（注释/心跳）→ 继续缓冲
                self.held_bytes += chunk.len();
                self.held.push(chunk);
                if self.held_bytes >= self.max_bytes {
                    // 超上限 → 提交
                    let held = self.release();
                    let mut out = Vec::new();
                    for h in held {
                        out.extend_from_slice(&h);
                    }
                    return Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
                }
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            Poll::Ready(Some(Err(e))) => {
                // 首包前上游错误 → Err 给外层 → failover（下游无感）
                self.upstream_done = true;
                Poll::Ready(Some(Err(e)))
            }
            Poll::Ready(None) => {
                // 上游结束但没吐任何语义内容 → Err → failover
                self.upstream_done = true;
                if !self.got_any {
                    return Poll::Ready(Some(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "上游流在产出任何内容前结束",
                    ))));
                }
                // 有内容但无语义（全是注释）→ 提交缓冲后结束
                let held = self.release();
                if !held.is_empty() {
                    let mut out = Vec::new();
                    for h in held {
                        out.extend_from_slice(&h);
                    }
                    return Poll::Ready(Some(Ok(bytes::Bytes::from(out))));
                }
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn sse(data: &str) -> bytes::Bytes {
        bytes::Bytes::from(format!("data: {}\n\n", data))
    }

    fn tap_of(
        chunks: Vec<Result<bytes::Bytes, std::io::Error>>,
    ) -> StreamPrimingTap {
        StreamPrimingTap::new(
            Box::pin(futures_util::stream::iter(chunks)),
            Duration::from_secs(5),
        )
    }

    async fn collect(mut t: StreamPrimingTap) -> (Vec<u8>, Option<std::io::Error>) {
        let mut out = Vec::new();
        let mut err = None;
        while let Some(item) = t.next().await {
            match item {
                Ok(b) => out.extend_from_slice(&b),
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        (out, err)
    }

    #[tokio::test]
    async fn passes_through_when_first_chunk_semantic() {
        let t = tap_of(vec![Ok(sse(r#"{"a":1}"#)), Ok(sse(r#"{"a":2}"#))]);
        let (out, err) = collect(t).await;
        assert!(err.is_none());
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains(r#"{"a":1}"#));
        assert!(s.contains(r#"{"a":2}"#));
    }

    #[tokio::test]
    async fn error_before_first_chunk_propagates() {
        // 首包前上游错误 → Err（外层可 failover）
        let t = tap_of(vec![Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset",
        ))]);
        let (out, err) = collect(t).await;
        assert!(out.is_empty());
        assert!(err.is_some(), "首包前错误必须上抛，让外层换通道");
    }

    #[tokio::test]
    async fn empty_stream_errors() {
        // 上游 200 但什么都不吐 → Err → failover
        let t = tap_of(vec![]);
        let (out, err) = collect(t).await;
        assert!(out.is_empty());
        assert!(err.is_some(), "空流必须上抛");
    }

    #[tokio::test]
    async fn keepalive_only_then_semantic() {
        // 先心跳（注释）后语义 → 心跳缓冲，语义到时一起吐
        let t = tap_of(vec![
            Ok(bytes::Bytes::from_static(b": keepalive\n\n")),
            Ok(sse(r#"{"x":1}"#)),
        ]);
        let (out, err) = collect(t).await;
        assert!(err.is_none());
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains(": keepalive"));
        assert!(s.contains(r#"{"x":1}"#));
    }
}