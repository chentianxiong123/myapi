//! 断流续写 tap（L2 缺口填充）—— 已发内容后断流，换模型接着写。
//!
//! ## 为什么
//!
//! L1（PrimingTap）管首包前：挂了 → 换通道，下游连失败都没看到。
//! L3（TerminalTap）管首包后：断了 → 补结束符，下游看到「生成完了」（内容短）。
//!
//! L2 管中间：**已发了一半，上游挂了** → 不补结束符收场，而是换模型续写：
//!
//! ```text
//! 上游A 吐了 "你好，我来帮你" → 挂了
//!   → ContinuationTap 捕获已发文本
//!   → 调续写的闭包：把已发文本作为 assistant 前缀，要求新模型「接着写」
//!   → 上游B 吐 "分析这个问题" → 直接给客户端
//!   → 客户端看到："你好，我来帮你分析这个问题"（一次完整生成）
//! ```
//!
//! ## 与 L3 的分工
//!
//! - 续写成功 → 内容连续，L3 不介入
//! - 续写也失败 → 退回 L3（补结束符）
//!
//! ## 闭包契约
//!
//! `resume` 收到「已发文本」，返回新上游流；返回 None = 无法续写（退回 L3）。
//! 闭包内部负责：改 payload（加 assistant 消息）+ 选下一个候选 + 发请求。

use std::pin::Pin;
use std::task::{Context, Poll};

/// 续写闭包：已发文本 → 新上游流
pub(crate) type ResumeFn = Arc<
    dyn Fn(String) -> Pin<Box<dyn futures_core::Future<Output = Option<Stream>> + Send>>
        + Send
        + Sync,
>;

pub(crate) type Stream = Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>;

use std::sync::Arc;

/// 断流续写 tap
pub(crate) struct ContinuationTap {
    inner: Stream,
    resume: Option<ResumeFn>,
    /// 已发给客户端的文本（续写时作为上下文）
    sent_text: String,
    /// 原始字节缓冲（用于检测结束符 / 拼接）
    buf: Vec<u8>,
    /// 是否已尝试续写
    resumed: bool,
    /// 续写中的 future（await 后得到流）
    resuming: Option<Pin<Box<dyn futures_core::Future<Output = Option<Stream>> + Send>>>,
    /// 续写后的流
    resumed_stream: Option<Stream>,
    /// 上游是否已正常结束
    upstream_done: bool,
    /// 续写失败 → 退回 L3
    fallback_terminal: bytes::Bytes,
}

impl ContinuationTap {
    pub fn new(
        inner: Stream,
        resume: Option<ResumeFn>,
        fallback_terminal: bytes::Bytes,
    ) -> Self {
        Self {
            inner,
            resume,
            sent_text: String::new(),
            buf: Vec::new(),
            resumed: false,
            resuming: None,
            resumed_stream: None,
            upstream_done: false,
            fallback_terminal,
        }
    }

    /// 从 SSE 字节里抽文本增量（chat 的 choices[].delta.content）
    fn extract_text(bytes: &[u8]) -> String {
        let s = String::from_utf8_lossy(bytes);
        let mut out = String::new();
        for line in s.lines() {
            let Some(rest) = line.strip_prefix("data: ") else { continue };
            if rest.trim() == "[DONE]" {
                continue;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(rest) else { continue };
            if let Some(d) = v.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first()) {
                if let Some(t) = d.get("delta").and_then(|d| d.get("content")).and_then(|c| c.as_str()) {
                    out.push_str(t);
                }
            }
        }
        out
    }

    fn has_terminal(&self, bytes: &[u8]) -> bool {
        let s = String::from_utf8_lossy(bytes);
        s.contains("[DONE]")
    }
}

impl futures_core::Stream for ContinuationTap {
    type Item = Result<bytes::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // 续写 future 完成 → 拿到流
        if let Some(fut) = self.resuming.as_mut() {
            if let Poll::Ready(opt) = fut.as_mut().poll(cx) {
                self.resuming = None;
                self.resumed_stream = opt;
                if self.resumed_stream.is_none() {
                    // 续写失败 → L3
                    return Poll::Ready(Some(Ok(self.fallback_terminal.clone())));
                }
            } else {
                return Poll::Pending;
            }
        }
        // 续写流优先
        if let Some(s) = self.resumed_stream.as_mut() {
            return match s.as_mut().poll_next(cx) {
                Poll::Ready(Some(Ok(b))) => Poll::Ready(Some(Ok(b))),
                Poll::Ready(Some(Err(_))) | Poll::Ready(None) => {
                    // 续写流也挂了 → 退回 L3
                    self.resumed_stream = None;
                    self.upstream_done = true;
                    Poll::Ready(Some(Ok(self.fallback_terminal.clone())))
                }
                Poll::Pending => Poll::Pending,
            };
        }

        if self.upstream_done {
            return Poll::Ready(None);
        }

        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if !chunk.is_empty() {
                    self.sent_text.push_str(&Self::extract_text(&chunk));
                    if self.has_terminal(&chunk) {
                        self.upstream_done = true;
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    self.buf.extend_from_slice(&chunk);
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(_))) => {
                // 上游挂了：尝试续写
                self.upstream_done = true;
                if !self.resumed {
                    self.resumed = true;
                    if let Some(f) = self.resume.clone() {
                        let text = self.sent_text.clone();
                        self.resuming = Some(Box::pin(f(text)));
                        return self.poll_next(cx);
                    }
                }
                Poll::Ready(Some(Ok(self.fallback_terminal.clone())))
            }
            Poll::Ready(None) => {
                self.upstream_done = true;
                if !self.resumed && !self.sent_text.is_empty() {
                    self.resumed = true;
                    if let Some(f) = self.resume.clone() {
                        let text = self.sent_text.clone();
                        self.resuming = Some(Box::pin(f(text)));
                        return self.poll_next(cx);
                    }
                }
                Poll::Ready(Some(Ok(self.fallback_terminal.clone())))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn sse(text: &str) -> bytes::Bytes {
        bytes::Bytes::from(format!(
            "data: {}\n\n",
            serde_json::json!({"choices":[{"delta":{"content":text}}]})
        ))
    }

    fn done() -> bytes::Bytes {
        bytes::Bytes::from_static(b"data: [DONE]\n\n")
    }

    fn terminal() -> bytes::Bytes {
        bytes::Bytes::from_static(b"data: [DONE]\n\n")
    }

    async fn collect(t: ContinuationTap) -> String {
        let mut out = Vec::new();
        let mut s = Box::pin(t);
        while let Some(item) = s.next().await {
            if let Ok(b) = item {
                out.extend_from_slice(&b);
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn no_resume_when_upstream_completes() {
        // 正常结束 → 不续写
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c2 = called.clone();
        let resume: ResumeFn = Arc::new(move |_| {
            c2.store(true, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { None })
        });
        let inner: Stream = Box::pin(futures_util::stream::iter(vec![
            Ok(sse("你好")),
            Ok(done()),
        ]));
        let out = collect(ContinuationTap::new(inner, Some(resume), terminal())).await;
        assert!(out.contains("你好"));
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst), "正常结束不该续写");
    }

    #[tokio::test]
    async fn resumes_after_truncation() {
        // 上游吐了半句就断 → 续写
        let resume: ResumeFn = Arc::new(|text: String| {
            Box::pin(async move {
                assert_eq!(text, "你好，我来");
                let s: Stream = Box::pin(futures_util::stream::iter(vec![
                    Ok(sse("帮你分析")),
                    Ok(done()),
                ]));
                Some(s)
            })
        });
        let inner: Stream = Box::pin(futures_util::stream::iter(vec![
            Ok(sse("你好，我来")),
            Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset")),
        ]));
        let out = collect(ContinuationTap::new(inner, Some(resume), terminal())).await;
        assert!(out.contains("你好，我来"), "已发内容保留: {out}");
        assert!(out.contains("帮你分析"), "续写内容接上: {out}");
    }

    #[tokio::test]
    async fn falls_back_to_terminal_when_resume_fails() {
        // 续写也失败 → 补结束符
        let resume: ResumeFn = Arc::new(|_| Box::pin(async { None }));
        let inner: Stream = Box::pin(futures_util::stream::iter(vec![
            Ok(sse("半句")),
            Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset")),
        ]));
        let out = collect(ContinuationTap::new(inner, Some(resume), terminal())).await;
        assert!(out.contains("半句"));
        assert!(out.contains("[DONE]"), "续写失败退回 L3: {out}");
    }

    #[tokio::test]
    async fn no_resume_fn_falls_back() {
        // 没有续写闭包 → 直接 L3
        let inner: Stream = Box::pin(futures_util::stream::iter(vec![
            Ok(sse("半句")),
            Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset")),
        ]));
        let out = collect(ContinuationTap::new(inner, None, terminal())).await;
        assert!(out.contains("[DONE]"));
    }
}