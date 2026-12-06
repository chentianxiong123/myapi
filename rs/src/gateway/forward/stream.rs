//! stream（精确拆分）
use super::super::*;

/// 转发失败分类（学 LiteLLM AttemptError）：区分可重试/不可重试
#[derive(Debug, Clone)]
pub(crate) enum ForwardError {
    /// 可重试：连接失败 / 408 409 429 / 5xx。重试退避后可试其他通道。
    Retryable { status: Option<u16>, retry_after: Option<std::time::Duration>, msg: String },
    /// 不可重试：其他 4xx（鉴权/参数/找不到）。重试也没用，直接透传。
    Fatal { status: Option<u16>, msg: String },
    /// 上下文不足（context_length_exceeded）：模型窗口装不下请求。可换更大窗口通道重试，豁免 max_retries。
    Context { status: Option<u16>, msg: String },
    /// reasoning 退化：整个响应尚未发给客户端，可无感重试，但**必须换模型**。
    Degenerate { upstream_model: String, reason: String, chars: usize },
}

impl ForwardError {
    pub(crate) fn is_retryable(&self) -> bool {
        matches!(self, ForwardError::Retryable { .. } | ForwardError::Degenerate { .. })
    }

    pub(crate) fn is_degenerate(&self) -> bool {
        matches!(self, ForwardError::Degenerate { .. })
    }

    pub(crate) fn degenerate_model(&self) -> Option<&str> {
        match self {
            ForwardError::Degenerate { upstream_model, .. } => Some(upstream_model),
            _ => None,
        }
    }
    pub(crate) fn is_context(&self) -> bool {
        matches!(self, ForwardError::Context { .. })
    }
    pub(crate) fn status(&self) -> Option<u16> {
        match self {
            ForwardError::Retryable { status, .. } | ForwardError::Fatal { status, .. } | ForwardError::Context { status, .. } => *status,
            ForwardError::Degenerate { .. } => Some(502),
        }
    }
    pub(crate) fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            ForwardError::Retryable { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
    pub(crate) fn message(&self) -> String {
        match self {
            ForwardError::Retryable { msg, .. } | ForwardError::Fatal { msg, .. } | ForwardError::Context { msg, .. } => msg.clone(),
            ForwardError::Degenerate { reason, chars, .. } => format!("思维链退化（{reason}，{chars} 字符）"),
        }
    }
}

/// SSE 流式 usage 捕获：包装字节流，逐 chunk 透传客户端的同时累积缓冲，
/// 扫描 `data:` 行里的 usage token（OpenAI 最后 chunk / Anthropic message_delta）。
/// 流结束后把 (input_tokens, output_tokens) 通过 oneshot channel 发给后台任务补记日志。
/// 模型最终结果 tap：普通 2xx 仅在流完整结束后记健康；传输异常/整流拒绝记失败。
pub(crate) struct ModelOutcomeTap {
    pub(crate) inner: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    pub(crate) outcome: Option<tokio::sync::oneshot::Sender<bool>>,
    pub(crate) failed: bool,
    pub(crate) tail: Vec<u8>,
}
impl futures_core::Stream for ModelOutcomeTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        match this.inner.as_mut().poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(chunk))) => {
                this.tail.extend_from_slice(&chunk);
                if this.tail.len() > 256 { let remove = this.tail.len() - 256; this.tail.drain(..remove); }
                if this.tail.windows(b"upstream_malformed".len()).any(|w| w == b"upstream_malformed") { this.failed = true; }
                std::task::Poll::Ready(Some(Ok(chunk)))
            }
            std::task::Poll::Ready(Some(Err(error))) => {
                this.failed = true;
                std::task::Poll::Ready(Some(Err(error)))
            }
            std::task::Poll::Ready(None) => {
                if let Some(tx) = this.outcome.take() { let _ = tx.send(!this.failed); }
                std::task::Poll::Ready(None)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

/// SSE 流式 usage 捕获：包装字节流，逐 chunk 透传客户端的同时累积缓冲，
/// 扫描 `data:` 行里的 usage token（OpenAI 最后 chunk / Anthropic message_delta）。
/// 流结束后把 (input_tokens, output_tokens) 通过 oneshot channel 发给后台任务补记日志。
pub(crate) struct SseUsageTap {
    pub(crate) inner: std::pin::Pin<Box<dyn futures_core::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>,
    pub(crate) buf: Vec<u8>,
    pub(crate) usage: (Option<i64>, Option<i64>, Option<i64>, Option<i64>),
    pub(crate) usage_tx: Option<tokio::sync::oneshot::Sender<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>>,
}

/// 思维链字段归一化 Tap：逐 SSE data 行把上游方言（`reasoning`）归一成 `reasoning_content`。
///
/// 为什么默认常开（不是可选项）：sensenova 等上游用 `reasoning` 字段，
/// 而下游（含我们自己的协议转换）只认 `reasoning_content`——不归一化就会静默丢整条思维链。
/// 链内候选方言不同还会让下游看到的响应结构随路由漂移，违背“链是契约”。
///
/// 实现：按行缓冲（防 UTF-8 多字节字符跨 chunk 被破坏），只改 `data:` 行里的 JSON。
pub(crate) struct ReasoningNormalizeTap {
    pub(crate) inner: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    pub(crate) buf: Vec<u8>,
}

impl ReasoningNormalizeTap {
    /// 处理一条完整 SSE 行。改动了就重发新行，没改动原样透传。
    fn process_line(&mut self, line: Vec<u8>) -> bytes::Bytes {
        let line_str = String::from_utf8_lossy(&line);
        let trimmed = line_str.trim();
        let Some(body) = trimmed.strip_prefix("data:") else {
            return bytes::Bytes::from(line);
        };
        // [DONE] 之类的非 JSON 行原样透传
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(body.trim()) else {
            return bytes::Bytes::from(line);
        };
        if !crate::protocol::normalize_reasoning_fields(&mut v) {
            return bytes::Bytes::from(line);
        }
        let out = format!("data: {}\n\n", serde_json::to_string(&v).unwrap_or_default());
        bytes::Bytes::from(out)
    }
}

impl futures_core::Stream for ReasoningNormalizeTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(pos) = this.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = this.buf.drain(..=pos).collect();
                return std::task::Poll::Ready(Some(Ok(this.process_line(line))));
            }
            match this.inner.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => this.buf.extend_from_slice(&chunk),
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    if !this.buf.is_empty() {
                        let rest = std::mem::take(&mut this.buf);
                        return std::task::Poll::Ready(Some(Ok(this.process_line(rest))));
                    }
                    return std::task::Poll::Ready(None);
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

/// 工具身份整流 Tap：逐 SSE data 行补全空 id/name、闭合截断 JSON。
///
/// 只在 `SanitizeConfig::active()` 时挂链（默认全关，零开销）。
/// 修不了且 `on_unrepairable: reject` 时，以 SSE error 事件结束并丢弃后续字节。
pub(crate) struct SanitizeTap {
    pub(crate) inner: std::pin::Pin<Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send>>,
    pub(crate) cfg: crate::gateway::SanitizeConfig,
    pub(crate) buf: Vec<u8>,
    pub(crate) response_id: String,
    pub(crate) failed: bool,
}

impl SanitizeTap {
    /// 处理一条完整 SSE 行。按字节缓冲，避免 UTF-8 多字节字符跨 chunk 被 lossy 转换破坏。
    fn process_line(&mut self, line: Vec<u8>) -> bytes::Bytes {
        let line_str = String::from_utf8_lossy(&line);
        let trimmed = line_str.trim();
        let Some(body) = trimmed.strip_prefix("data:") else {
            return bytes::Bytes::from(line);
        };
        match crate::protocol_stream::sanitize_data_with_id(body, &self.cfg, &mut self.response_id) {
            crate::protocol_stream::SanitizeOutcome::Pass => bytes::Bytes::from(line),
            crate::protocol_stream::SanitizeOutcome::Repaired(out) => bytes::Bytes::from(out),
            crate::protocol_stream::SanitizeOutcome::Reject(msg) => {
                self.failed = true;
                bytes::Bytes::from(format!(
                    "event: error\ndata: {}\n\n",
                    serde_json::json!({"error": {"message": msg, "type": "upstream_malformed"}})
                ))
            }
        }
    }
}

impl futures_core::Stream for SanitizeTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        if this.failed {
            return std::task::Poll::Ready(None);
        }
        loop {
            // 先吐出已缓冲的完整行
            if let Some(pos) = this.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = this.buf.drain(..=pos).collect();
                return std::task::Poll::Ready(Some(Ok(this.process_line(line))));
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
                        return std::task::Poll::Ready(Some(Ok(this.process_line(rest))));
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
    use futures_util::StreamExt;

    #[tokio::test]
    async fn sanitize_tap_preserves_utf8_split_across_chunks() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n".as_bytes().to_vec();
        let split = sse.windows(3).position(|w| w == "你".as_bytes()).unwrap() + 1;
        let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![
            Ok(bytes::Bytes::from(sse[..split].to_vec())),
            Ok(bytes::Bytes::from(sse[split..].to_vec())),
        ];
        let tap = SanitizeTap {
            inner: Box::pin(futures_util::stream::iter(chunks)),
            cfg: crate::gateway::SanitizeConfig::default(),
            buf: Vec::new(),
            response_id: String::new(),
            failed: false,
        };
        let got: Vec<u8> = tap.collect::<Vec<_>>().await.into_iter().flat_map(|r| r.unwrap()).collect();
        assert_eq!(got, sse, "UTF-8 字符跨 chunk 不能被破坏");
    }
}

/// Responses SSE 上游 → chat SSE 的字节流 tap。
///
/// 用于多路协议路径：“客户端 chat + 上游 Responses”。
/// 内部状态机（`ResponsesUpstreamSseState`）逐条 SSE 事件转成 chat delta。
pub(crate) struct ResponsesUpstreamTap {
    pub(crate) inner: std::pin::Pin<
        Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>,
    >,
    pub(crate) state: crate::protocol_stream::ResponsesUpstreamSseState,
    pub(crate) buf: String,
    pub(crate) usage_tx: Option<
        tokio::sync::oneshot::Sender<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>,
    >,
    pub(crate) finished: bool,
}

impl ResponsesUpstreamTap {
    pub fn new(
        stream: impl futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static,
        usage_tx: tokio::sync::oneshot::Sender<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>,
    ) -> Self {
        Self {
            inner: Box::pin(stream),
            state: crate::protocol_stream::ResponsesUpstreamSseState::new(),
            buf: String::new(),
            usage_tx: Some(usage_tx),
            finished: false,
        }
    }
}

impl futures_core::Stream for ResponsesUpstreamTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(pos) = this.buf.find('\n') {
                let line = this.buf[..pos].trim().to_string();
                this.buf = this.buf[pos + 1..].to_string();
                if let Some(data) = line.strip_prefix("data:") {
                    let out = crate::protocol_stream::SseTransformer::push(&mut this.state, data.trim());
                    if !out.is_empty() {
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                    }
                }
                continue;
            }
            match futures_core::Stream::poll_next(this.inner.as_mut(), cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.buf.push_str(&String::from_utf8_lossy(&chunk));
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    if let Some(tx) = this.usage_tx.take() {
                        let _ = tx.send(this.state.usage());
                    }
                    if !this.finished {
                        this.finished = true;
                        let out = crate::protocol_stream::SseTransformer::finish(&mut this.state);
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

impl futures_core::Stream for SseUsageTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        match this.inner.as_mut().poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(chunk))) => {
                // 透传给客户端，同时累积缓冲扫 usage
                this.buf.extend_from_slice(&chunk);
                if let Some(u) = sse_scan_usage(&this.buf) {
                    this.usage = u;
                }
                // 只保留未完成的最后一行（防 buf 无限涨）
                if let Some(pos) = this.buf.iter().rposition(|&b| b == b'\n') {
                    this.buf.drain(..=pos);
                }
                std::task::Poll::Ready(Some(Ok(chunk)))
            }
            std::task::Poll::Ready(Some(Err(e))) => {
                std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))))
            }
            std::task::Poll::Ready(None) => {
                // 流结束：把抓到的 usage 通过 channel 发给后台任务补记
                if let Some(tx) = this.usage_tx.take() {
                    let _ = tx.send(this.usage);
                }
                std::task::Poll::Ready(None)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}
/// Gemini Native SSE 上游 → chat SSE tap。
///
/// 与 `ResponsesUpstreamTap` 同构：把上游方言的 SSE 转成 chat SSE，
/// 让后面的 chat 中枢 tap 链（思维链归一 / 工具整流 / 退化预读）与
/// `ClientDialectTap`（转客户端方言）都能继续工作。
pub(crate) struct GeminiUpstreamTap {
    pub(crate) inner: std::pin::Pin<
        Box<dyn futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>,
    >,
    pub(crate) state: crate::protocol_stream::GeminiUpstreamSseState,
    pub(crate) buf: String,
    pub(crate) usage_tx: Option<
        tokio::sync::oneshot::Sender<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>,
    >,
    pub(crate) finished: bool,
}

impl GeminiUpstreamTap {
    pub fn new(
        stream: impl futures_core::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static,
        usage_tx: tokio::sync::oneshot::Sender<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>,
    ) -> Self {
        Self {
            inner: Box::pin(stream),
            state: crate::protocol_stream::GeminiUpstreamSseState::new(),
            buf: String::new(),
            usage_tx: Some(usage_tx),
            finished: false,
        }
    }
}

impl futures_core::Stream for GeminiUpstreamTap {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if let Some(pos) = this.buf.find('\n') {
                let line = this.buf[..pos].trim().to_string();
                this.buf = this.buf[pos + 1..].to_string();
                if let Some(data) = line.strip_prefix("data:") {
                    let out = crate::protocol_stream::SseTransformer::push(&mut this.state, data.trim());
                    if !out.is_empty() {
                        return std::task::Poll::Ready(Some(Ok(bytes::Bytes::from(out.join("")))));
                    }
                }
                continue;
            }
            match futures_core::Stream::poll_next(this.inner.as_mut(), cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    this.buf.push_str(&String::from_utf8_lossy(&chunk));
                }
                std::task::Poll::Ready(Some(Err(e))) => {
                    return std::task::Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))));
                }
                std::task::Poll::Ready(None) => {
                    if let Some(tx) = this.usage_tx.take() {
                        let _ = tx.send(this.state.usage());
                    }
                    if !this.finished {
                        this.finished = true;
                        let out = crate::protocol_stream::SseTransformer::finish(&mut this.state);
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

#[cfg(test)]
mod status_classify_tests {
    use crate::gateway::config::RetryConfig;

    fn cfg() -> RetryConfig {
        serde_yaml::from_str("max_retries: 3\nretry_on_status: [408,409,429,500,502,503,504]\nfatal_status: [400,401,403,404]\n").unwrap()
    }

    #[test]
    fn unclassified_4xx_is_fatal_not_retryable() {
        // 422/418 既不在 retry_on_status 也不在 fatal_status
        // 期望：透传（Fatal），不能让下游收到 502「重试 3 次全失败」
        let p = cfg();
        assert!(!p.is_retryable(422), "422 不该重试");
        assert!(!p.is_retryable(418), "418 不该重试");
    }

    #[test]
    fn classified_4xx_still_works() {
        let p = cfg();
        assert!(p.is_fatal(400));
        assert!(!p.is_retryable(400));
        assert!(p.is_retryable(429));
        assert!(p.is_retryable(503));
    }
}
