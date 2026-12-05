//! 方言无关的 usage 抓取 tap：原样透传上游字节流，同时抽取 usage。
//!
//! 为什么需要：多路协议路径下，chat 中枢路径（上游 chat）由 `SseUsageTap` /
//! `AnthropicUpstreamTap` / `ResponsesUpstreamTap` 在**转换过程中**抓 usage；
//! 但 Native（透传）与直连（anthropic↔responses）路径不经过这些转换器，
//! 就没有人抓 usage → token 统计会丢。
//!
//! 这个 tap 在**上游方言**上工作：不管后面怎么转，usage 已经在上游字节流里，
//! 在源头抓最准（转过之后各方言字段名不同，容易抓错）。
//!
//! 抓取位置：
//! - chat：`data:` 行里的 `usage`
//! - anthropic：`message_start` / `message_delta` 事件里的 `usage`
//! - responses：`response.created` / `response.completed` 事件里的 `response.usage`

use serde_json::Value;
use std::pin::Pin;

/// usage 四元组：(input, output, cache_read, cache_creation)
pub(crate) type Usage4 = (Option<i64>, Option<i64>, Option<i64>, Option<i64>);

/// 透传 + 跨方言 usage 抓取
pub(crate) struct DialectUsageTap {
    pub(crate) inner: Pin<
        Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>,
    >,
    /// 按行缓冲（防 UTF-8 多字节字符跨 chunk 破坏）
    pub(crate) buf: Vec<u8>,
    pub(crate) usage: Usage4,
    pub(crate) usage_tx: Option<tokio::sync::oneshot::Sender<Usage4>>,
}

impl DialectUsageTap {
    pub(crate) fn new(
        inner: impl futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static,
        usage_tx: tokio::sync::oneshot::Sender<Usage4>,
    ) -> Self {
        Self {
            inner: Box::pin(inner),
            buf: Vec::new(),
            usage: (None, None, None, None),
            usage_tx: Some(usage_tx),
        }
    }

    /// 处理一条完整 SSE 行，抽取 usage（不改字节，原样透传由调用方做）
    fn scan_line(&mut self, line: &[u8]) {
        let s = String::from_utf8_lossy(line);
        let trimmed = s.trim();
        let Some(body) = trimmed.strip_prefix("data:") else {
            return;
        };
        let body = body.trim();
        if body.is_empty() || body == "[DONE]" {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return;
        };
        let vtype = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        // chat：usage 在顶层
        if vtype.is_empty() || vtype == "response.completed" || vtype == "response.incomplete" {
            if let Some(u) = v.get("usage") {
                self.absorb(u);
                return;
            }
        }
        // anthropic：message_start / message_delta
        if vtype == "message_start" {
            if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                self.absorb(u);
            }
            return;
        }
        if vtype == "message_delta" {
            if let Some(u) = v.get("usage") {
                self.absorb(u);
            }
            return;
        }
        // responses：usage 在 response 对象里
        if vtype == "response.created" || vtype == "response.in_progress" || vtype == "response.completed" {
            if let Some(u) = v.get("response").and_then(|r| r.get("usage")) {
                self.absorb(u);
            }
        }
    }

    /// 吸收一个 usage 对象（认各方言字段名）
    fn absorb(&mut self, u: &Value) {
        let get = |k: &str| u.get(k).and_then(|x| x.as_i64());
        let input = get("input_tokens")
            .or_else(|| get("prompt_tokens"))
            .or_else(|| get("promptTokenCount"));
        let output = get("output_tokens")
            .or_else(|| get("completion_tokens"))
            .or_else(|| get("candidatesTokenCount"));
        let cache_read = get("cache_read_input_tokens")
            .or_else(|| get("cachedContentTokenCount"))
            .or_else(|| {
                u.get("prompt_tokens_details")
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(|x| x.as_i64())
            })
            .or_else(|| {
                u.get("input_tokens_details")
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(|x| x.as_i64())
            });
        let cache_creation = get("cache_creation_input_tokens")
            .or_else(|| {
                u.get("prompt_tokens_details")
                    .and_then(|d| d.get("cache_creation_tokens"))
                    .and_then(|x| x.as_i64())
            })
            .or_else(|| {
                u.get("input_tokens_details")
                    .and_then(|d| d.get("cache_creation_tokens"))
                    .and_then(|x| x.as_i64())
            });
        if input.is_some() {
            self.usage.0 = input;
        }
        if output.is_some() {
            self.usage.1 = output;
        }
        if cache_read.is_some() {
            self.usage.2 = cache_read;
        }
        if cache_creation.is_some() {
            self.usage.3 = cache_creation;
        }
    }
}

impl futures_core::Stream for DialectUsageTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(pos) = this.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = this.buf.drain(..=pos).collect();
                this.scan_line(&line);
                return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(line))));
            }
            match this.inner.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.buf.extend_from_slice(&chunk);
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    if !this.buf.is_empty() {
                        let rest = std::mem::take(&mut this.buf);
                        this.scan_line(&rest);
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(rest))));
                    }
                    if let Some(tx) = this.usage_tx.take() {
                        let _ = tx.send(this.usage);
                    }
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
    use serde_json::json;

    fn scan(tap: &mut DialectUsageTap, line: &str) {
        tap.scan_line(line.as_bytes());
    }

    fn new_tap() -> DialectUsageTap {
        DialectUsageTap::new(
            futures_util::stream::empty::<Result<bytes::Bytes, reqwest::Error>>(),
            tokio::sync::oneshot::channel().0,
        )
    }

    #[test]
    fn chat_usage_is_captured() {
        let mut tap = new_tap();
        scan(
            &mut tap,
            r#"data: {"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":3}}}"#,
        );
        assert_eq!(tap.usage.0, Some(10));
        assert_eq!(tap.usage.1, Some(5));
        assert_eq!(tap.usage.2, Some(3));
    }

    #[test]
    fn anthropic_usage_is_captured() {
        let mut tap = new_tap();
        scan(
            &mut tap,
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":20,"output_tokens":0,"cache_read_input_tokens":7}}}"#,
        );
        assert_eq!(tap.usage.0, Some(20));
        assert_eq!(tap.usage.2, Some(7));
    }

    #[test]
    fn responses_usage_is_captured() {
        let mut tap = new_tap();
        scan(
            &mut tap,
            r#"data: {"type":"response.completed","response":{"usage":{"input_tokens":30,"output_tokens":8,"input_tokens_details":{"cached_tokens":12}}}}"#,
        );
        assert_eq!(tap.usage.0, Some(30));
        assert_eq!(tap.usage.1, Some(8));
        assert_eq!(tap.usage.2, Some(12));
    }

    #[test]
    fn non_data_lines_ignored() {
        let mut tap = new_tap();
        scan(&mut tap, "event: response.created");
        scan(&mut tap, ": comment");
        assert_eq!(tap.usage, (None, None, None, None));
    }
}
