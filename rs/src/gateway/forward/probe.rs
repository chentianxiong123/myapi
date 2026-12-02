//! probe（流式退化预读裁决）
//!
//! 目的：让「思维链退化 → 换模型重试」在客户端**完全无感**的前提下成立。
//!
//! # 机制
//!
//! `forward_one` 返回 `Response` 时，流还没向客户端发出任何字节（axum 的 body 是懒的）。
//! 所以可以在返回之前**预读一段流**做裁决：
//!
//! ```text
//! 上游 SSE ──► ReasoningGuardTap（只抽 reasoning 通道喂检测器）
//!            │
//!            ├─ 未退化 → 放行：预读的前缀 + 剩余流 → 客户端
//!            └─ 退化   → forward_one 返回 Err(Retryable)
//!                        → 外层 failover 循环换通道/换模型重试
//! ```
//!
//! 退化时**一个字节都没发给客户端** → 客户端只看到重试后的干净响应，
//! 循环内容不进会话历史、不重新播种模型。
//!
//! # 代价
//!
//! 首字延迟增加（要等 probe_tokens 个 reasoning 字符生成完）。
//! `probe_tokens: 0` 时不做预读，改为流内掐断（客户端会收到前缀 + error）。

use crate::protocol_stream::{ProbeVerdict, ReasoningGuardTap};
use futures_util::StreamExt;

/// 预读裁决结果。
pub(crate) struct ProbeResult {
    /// 裁决：退化 or 通过。
    pub(crate) verdict: ProbeVerdict,
    /// 通过时：已预读的前缀字节（要接回客户端）。
    pub(crate) prefix: Vec<u8>,
    /// 通过时：剩余流。
    pub(crate) rest: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
}

/// 对上游流做预读裁决。
///
/// - 退化 → 返回 `ProbeVerdict::Degenerate`，调用方应丢弃整个响应并重试
/// - 通过 → 返回前缀 + 剩余流，调用方把它们拼起来发给客户端
pub(crate) async fn probe_reasoning(
    stream: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    cfg: &crate::gateway::RepetitionConfig,
) -> ProbeResult {
    let mut tap = ReasoningGuardTap::new(stream, cfg);
    let mut prefix: Vec<u8> = Vec::new();

    // 预读：逐块拉，直到 tap 放行（released_bytes > 0）或流结束或检出退化
    loop {
        // tap 自身判定退化（可能发生在刚处理完一个 chunk 时）
        if tap.is_degenerate() {
            return ProbeResult {
                verdict: tap
                    .degenerate_reason()
                    .map(|(r, c)| ProbeVerdict::Degenerate { reason: r, chars: c })
                    .unwrap_or(ProbeVerdict::Degenerate { reason: "unknown".into(), chars: 0 }),
                prefix: Vec::new(),
                rest: Box::pin(futures_util::stream::empty()),
            };
        }
        match tap.next().await {
            Some(Ok(chunk)) => {
                // 退化截断时 tap 返回空分片
                if tap.is_degenerate() {
                    return ProbeResult {
                        verdict: tap
                            .degenerate_reason()
                            .map(|(r, c)| ProbeVerdict::Degenerate { reason: r, chars: c })
                            .unwrap_or(ProbeVerdict::Degenerate { reason: "unknown".into(), chars: 0 }),
                        prefix: Vec::new(),
                        rest: Box::pin(futures_util::stream::empty()),
                    };
                }
                if !chunk.is_empty() {
                    prefix.extend_from_slice(&chunk);
                }
                // tap 放行后（released_bytes > 0）后续不再缓冲
                if tap.released_bytes > 0 {
                    return ProbeResult {
                        verdict: ProbeVerdict::Pass,
                        prefix,
                        rest: Box::pin(tap),
                    };
                }
            }
            Some(Err(e)) => {
                // 上游中途出错：按通过处理，把错误交给上层
                return ProbeResult {
                    verdict: ProbeVerdict::Pass,
                    prefix,
                    rest: Box::pin(futures_util::stream::once(async move {
                        Err(std::io::Error::other(e.to_string()))
                    })),
                };
            }
            None => {
                // 流结束：剩余部分都在 prefix 里
                return ProbeResult { verdict: ProbeVerdict::Pass, prefix, rest: Box::pin(futures_util::stream::empty()) };
            }
        }
    }
}

/// 把「预读前缀 + 剩余流」拼成一个流。
pub(crate) struct PrefixedStream {
    pub(crate) prefix: Option<Vec<u8>>,
    pub(crate) rest: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
}

impl futures_core::Stream for PrefixedStream {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        if let Some(p) = this.prefix.take() {
            if !p.is_empty() {
                return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(p))));
            }
        }
        this.rest.as_mut().poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{RepetitionAction, RepetitionConfig};

    fn cfg(probe: usize) -> RepetitionConfig {
        RepetitionConfig { enabled: true, probe_tokens: probe, action: RepetitionAction::Terminate, ..Default::default() }
    }

    fn sse_chunk(reasoning: &str) -> Vec<u8> {
        format!("data: {}\n\n", serde_json::json!({
            "choices": [{"delta": {"reasoning_content": reasoning}}]
        })).into_bytes()
    }

    #[tokio::test]
    async fn degenerate_reasoning_is_rejected_before_release() {
        // 构造退化的 reasoning 流
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = (0..40)
            .map(|_| Ok(bytes::Bytes::from(sse_chunk("好。执行。OK。"))))
            .collect();
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let r = probe_reasoning(stream, &cfg(4096)).await;
        assert!(
            matches!(r.verdict, ProbeVerdict::Degenerate { .. }),
            "退化流应被判为退化，实际 {:?}",
            r.verdict
        );
        assert!(r.prefix.is_empty(), "退化时不应放行任何字节");
    }

    #[tokio::test]
    async fn tap_detects_reasoning_before_releasing_bytes() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = (0..40)
            .map(|_| Ok(bytes::Bytes::from(sse_chunk("好。执行。OK。"))))
            .collect();
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut tap = ReasoningGuardTap::new(stream, &cfg(4096));
        while let Some(item) = tap.next().await {
            if item.is_err() || tap.is_degenerate() {
                break;
            }
        }
        assert!(tap.reasoning_chars > 0, "应从 SSE 中抽出 reasoning 文本");
        assert!(tap.is_degenerate(), "应判定为退化");
        assert_eq!(tap.released_bytes, 0, "退化前不能放行任何字节");
    }

    #[tokio::test]
    async fn content_only_stream_releases_without_waiting_for_eof() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = (0..3)
            .map(|i| Ok(bytes::Bytes::from(format!(
                "data: {}\n\n",
                serde_json::json!({"choices": [{"delta": {"content": format!("chunk-{i}")}}]})
            ))))
            .collect();
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let mut r = probe_reasoning(stream, &cfg(4096)).await;
        assert_eq!(r.verdict, ProbeVerdict::Pass);
        assert!(!r.prefix.is_empty(), "纯 content 流应迅速放行前缀");
        let next = r.rest.next().await.expect("后续流应继续可读").unwrap();
        assert!(String::from_utf8_lossy(&next).contains("chunk-1"), "放行后应继续透传剩余流");
    }

    #[tokio::test]
    async fn normal_reasoning_passes_and_releases_prefix() {
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = (0..5)
            .map(|i| Ok(bytes::Bytes::from(sse_chunk(&format!(
                "第 {i} 步需要检查文件系统的挂载状态并确认对应的设备节点是否存在，继续验证。"
            )))))
            .collect();
        let stream = Box::pin(futures_util::stream::iter(chunks));
        let r = probe_reasoning(stream, &cfg(64)).await;
        assert_eq!(r.verdict, ProbeVerdict::Pass);
        assert!(!r.prefix.is_empty(), "正常流应放行前缀");
    }
}
