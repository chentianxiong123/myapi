//! 协议路径决策：决定一个请求该怎么送到上游。
//!
//! 移植自 cc-switch 的多路思路（`providers/mod.rs` 的 `needs_transform` +
//! `providers/codex.rs` 的 `should_convert_*`），按本项目链模型重写。
//!
//! # 为什么要多路
//!
//! 早期实现是"入口无条件转 chat"——好处是内核只写一套（熔断/重试/整流/评分/缓存只实现一次），
//! 代价是**协议独有语义被降级丢掉**（`previous_response_id`、内置工具、加密 reasoning、签名块）。
//!
//! 实测转换开销可忽略（11.5KB 请求体，debug 构建：Responses→chat 7µs、Anthropic→chat 104µs，
//! 而一次 LLM 请求 1~10 秒 → 占比 0.001%~0.01%），**所以问题从来不是性能，是语义**。
//!
//! # 三条路径
//!
//! | 路径 | 何时用 | 代价 |
//! |---|---|---|
//! | `Native` 原生直通 | 候选上游原生支持客户端协议 | **零损耗** |
//! | `Direct` 直接转换 | 有该协议对的转换实现 | 只丢该协议特有部分 |
//! | `ChatFallback` 兜底转 chat | 上游只支持 chat | 已知损耗清单 |
//!
//! # 与链模型的关系
//!
//! 决策是**逐候选**做的：同一条链里可以有 chat 候选和 responses 候选，
//! 网关对每个候选独立选路，选到哪条就用哪条路径发。

use serde_json::Value;

/// 客户端协议（下游说的方言）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientProtocol {
    /// OpenAI Chat Completions
    Chat,
    /// Anthropic Messages
    Anthropic,
    /// OpenAI Responses
    Responses,
    /// 其它（embeddings 等，不参与协议转换）
    Other,
}

impl ClientProtocol {
    /// 从请求体 + 入口判断客户端方言
    pub fn detect(entry: &str, body: &Value) -> Self {
        match entry {
            "messages" => ClientProtocol::Anthropic,
            "responses" => ClientProtocol::Responses,
            "chat" | "completions" => ClientProtocol::Chat,
            _ => ClientProtocol::Other,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ClientProtocol::Chat => "chat",
            ClientProtocol::Anthropic => "anthropic",
            ClientProtocol::Responses => "responses",
            ClientProtocol::Other => "other",
        }
    }
}

/// 上游候选的原生协议
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamProtocol {
    /// OpenAI Chat Completions（默认）
    Chat,
    /// OpenAI Responses
    Responses,
    /// Anthropic Messages
    Anthropic,
    /// 未知/其它（gemini、ollama 等——目前按 chat 处理）
    Other,
}

impl UpstreamProtocol {
    /// 从通道模型的 protocol 字段解析（None/空/"chat"/"openai_chat" → Chat）
    pub fn from_model_protocol(protocol: Option<&str>) -> Self {
        match protocol.map(|p| p.trim().to_lowercase()).as_deref() {
            None | Some("") | Some("chat") | Some("openai_chat") => UpstreamProtocol::Chat,
            Some("response") | Some("responses") | Some("openai_responses") => UpstreamProtocol::Responses,
            Some("anthropic") | Some("claude") => UpstreamProtocol::Anthropic,
            Some(_) => UpstreamProtocol::Other,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            UpstreamProtocol::Chat => "chat",
            UpstreamProtocol::Responses => "responses",
            UpstreamProtocol::Anthropic => "anthropic",
            UpstreamProtocol::Other => "other",
        }
    }
}

/// 选出的路径
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolPath {
    /// 原生直通：客户端方言 == 上游方言（零转换）
    Native,
    /// 直接转换：客户端方言 → 上游方言（有对应转换实现）
    Direct,
    /// 兜底转 chat：上游只支持 chat
    ChatFallback,
}

impl ProtocolPath {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProtocolPath::Native => "native",
            ProtocolPath::Direct => "direct",
            ProtocolPath::ChatFallback => "chat_fallback",
        }
    }

    /// 该路径是否需要转换请求体
    pub fn needs_request_transform(&self) -> bool {
        !matches!(self, ProtocolPath::Native)
    }
}

/// 决策结果（含路径 + 是否需要响应回转）
#[derive(Debug, Clone, Copy)]
pub struct PathDecision {
    pub path: ProtocolPath,
    /// 响应需要转回客户端方言（Native 时为 false）
    pub needs_response_transform: bool,
}

/// 选出路径。
///
/// 规则：
/// 1. 上游方言 == 客户端方言 → **Native**（直通，零损耗）
/// 2. 上游方言与客户端方言之间有直接转换对 → **Direct**
/// 3. 否则 → **ChatFallback**（转 chat 再发）
pub fn decide(client: ClientProtocol, upstream: UpstreamProtocol) -> PathDecision {
    if client == ClientProtocol::Other {
        // embeddings 等不走协议转换
        return PathDecision {
            path: ProtocolPath::Native,
            needs_response_transform: false,
        };
    }
    // 1) 原生直通
    if client_matches_upstream(client, upstream) {
        return PathDecision {
            path: ProtocolPath::Native,
            needs_response_transform: false,
        };
    }
    // 2) 直接转换：目前已实现 Anthropic ↔ Responses
    if has_direct_pair(client, upstream) {
        return PathDecision {
            path: ProtocolPath::Direct,
            needs_response_transform: true,
        };
    }
    // 3) 兜底转 chat
    PathDecision {
        path: ProtocolPath::ChatFallback,
        needs_response_transform: true,
    }
}

/// 客户端方言与上游方言是否一致（可直接直通）
fn client_matches_upstream(client: ClientProtocol, upstream: UpstreamProtocol) -> bool {
    matches!(
        (client, upstream),
        (ClientProtocol::Chat, UpstreamProtocol::Chat)
            | (ClientProtocol::Responses, UpstreamProtocol::Responses)
            | (ClientProtocol::Anthropic, UpstreamProtocol::Anthropic)
    )
}

/// 是否存在该协议对的直接转换实现
fn has_direct_pair(client: ClientProtocol, upstream: UpstreamProtocol) -> bool {
    matches!(
        (client, upstream),
        (ClientProtocol::Anthropic, UpstreamProtocol::Responses)
            | (ClientProtocol::Responses, UpstreamProtocol::Anthropic)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_protocol_goes_native() {
        for (c, u) in [
            (ClientProtocol::Chat, UpstreamProtocol::Chat),
            (ClientProtocol::Responses, UpstreamProtocol::Responses),
            (ClientProtocol::Anthropic, UpstreamProtocol::Anthropic),
        ] {
            let d = decide(c, u);
            assert_eq!(d.path, ProtocolPath::Native, "{:?}→{:?}", c, u);
            assert!(!d.path.needs_request_transform());
            assert!(!d.needs_response_transform);
        }
    }

    #[test]
    fn anthropic_responses_pair_goes_direct() {
        let d = decide(ClientProtocol::Anthropic, UpstreamProtocol::Responses);
        assert_eq!(d.path, ProtocolPath::Direct);
        assert!(d.path.needs_request_transform());
        assert!(d.needs_response_transform);
        let d2 = decide(ClientProtocol::Responses, UpstreamProtocol::Anthropic);
        assert_eq!(d2.path, ProtocolPath::Direct);
    }

    #[test]
    fn chat_upstream_falls_back_to_chat() {
        // 客户端 Responses/Anthropic，上游只有 chat → 兜底
        let d = decide(ClientProtocol::Responses, UpstreamProtocol::Chat);
        assert_eq!(d.path, ProtocolPath::ChatFallback);
        let d2 = decide(ClientProtocol::Anthropic, UpstreamProtocol::Chat);
        assert_eq!(d2.path, ProtocolPath::ChatFallback);
    }

    #[test]
    fn upstream_protocol_parsing() {
        assert_eq!(UpstreamProtocol::from_model_protocol(None), UpstreamProtocol::Chat);
        assert_eq!(UpstreamProtocol::from_model_protocol(Some("chat")), UpstreamProtocol::Chat);
        assert_eq!(UpstreamProtocol::from_model_protocol(Some("openai_chat")), UpstreamProtocol::Chat);
        assert_eq!(
            UpstreamProtocol::from_model_protocol(Some("openai_responses")),
            UpstreamProtocol::Responses
        );
        assert_eq!(
            UpstreamProtocol::from_model_protocol(Some("anthropic")),
            UpstreamProtocol::Anthropic
        );
        // 未知协议按 chat 处理（保守：现有上游都兼容 chat）
        assert_eq!(UpstreamProtocol::from_model_protocol(Some("gemini")), UpstreamProtocol::Other);
    }

    #[test]
    fn client_protocol_detection_by_entry() {
        let body = serde_json::json!({});
        assert_eq!(ClientProtocol::detect("messages", &body), ClientProtocol::Anthropic);
        assert_eq!(ClientProtocol::detect("responses", &body), ClientProtocol::Responses);
        assert_eq!(ClientProtocol::detect("chat", &body), ClientProtocol::Chat);
        assert_eq!(ClientProtocol::detect("embeddings", &body), ClientProtocol::Other);
    }
}
