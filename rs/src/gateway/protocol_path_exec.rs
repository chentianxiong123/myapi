//! 协议路径执行器：把「决策」变成「实际的动作」。
//!
//! 决策在 `protocol_path::decide`（纯函数，可测）；执行在这里。
//!
//! 三种路径的实际动作：
//!
//! | 路径 | 请求 | 上游端点 | 响应 |
//! |---|---|---|---|
//! | Native | 原样（只换模型名） | 上游方言自己的端点 | 原样 |
//! | Direct | 客户端方言 → 上游方言 | 上游方言自己的端点 | 上游方言 → 客户端方言 |
//! | ChatFallback | 客户端方言 → chat | chat 端点 | chat → 客户端方言 |
//!
//! 流式与非流式都走同一套决策，只是转换器不同（流式用 SSE 状态机，非流式用 JSON 函数）。

use super::protocol_path::{ClientProtocol, PathDecision, ProtocolPath, UpstreamProtocol};
use serde_json::Value;

/// 路径执行结果：告诉 forward 层该怎么发、该怎么收
pub struct PathPlan {
    /// 上游端点路径（相对 base_url）
    pub upstream_path: String,
    /// 发给上游的请求体（已转换）
    pub request_body: Value,
    /// 响应是否需要转回客户端方言
    pub transform_response: bool,
    /// 流式响应是否需要转换（native 时 false）
    pub transform_stream: bool,
}

/// 按决策把请求转换好
///
/// `chat_path` 是 chat 类上游的端点（由调用方给出，因为不同入口路径不同：
/// `/chat/completions` / `/embeddings`）。
/// `model` / `stream` 只有 Gemini 用得上（它的端点含模型名，且流式与非流式端点不同）。
pub fn plan_request(
    decision: &PathDecision,
    client: ClientProtocol,
    upstream: UpstreamProtocol,
    body: &Value,
    chat_path: &str,
    model: &str,
    stream: bool,
) -> Result<PathPlan, String> {
    // 畸形工具历史整流（防会话毒化）：
    // agent 历史里一条参数非法的 tool_call，严格上游会 400 拒整个请求，
    // 而 agent 不会丢弃历史 → 每一轮都失败。先把畸形调用降级成文本上下文。
    //
    // 只在**客户端方言是 chat** 时做：Responses 原生的 function_call.arguments
    // 也是字符串，但 Responses 协议没有“文本形态的 function_call”，无法优雅降级
    // （官方上游能容忍）；Anthropic 的 tool_use.input 是结构化对象，不会畸形。
    let body = if client == ClientProtocol::Chat {
        let mut cleaned = body.clone();
        if let Some(messages) = cleaned.get_mut("messages").and_then(|v| v.as_array_mut()) {
            crate::protocol::preserve_invalid_tool_calls_as_text(messages);
        }
        cleaned
    } else {
        body.clone()
    };
    let body = &body;

    // Gemini 只做**上游**方言（agent 不说 Gemini），所以路径固定为：
    // 客户端方言 → chat → Gemini；响应回来 Gemini → chat → 客户端方言。
    if upstream == UpstreamProtocol::Gemini {
        let chat_body = convert_request(client, UpstreamProtocol::Chat, body)?;
        let request_body = crate::protocol::chat_to_gemini(&chat_body, model)?;
        return Ok(PathPlan {
            upstream_path: crate::protocol::gemini_endpoint(model, stream),
            request_body,
            transform_response: true,
            transform_stream: true,
        });
    }

    let upstream_path = match upstream {
        UpstreamProtocol::Chat => chat_path.to_string(),
        other => other.endpoint_path().to_string(),
    };
    match decision.path {
        ProtocolPath::Native => Ok(PathPlan {
            upstream_path,
            request_body: body.clone(),
            transform_response: false,
            transform_stream: false,
        }),
        ProtocolPath::Direct => {
            let request_body = convert_request(client, upstream, body)?;
            Ok(PathPlan {
                upstream_path,
                request_body,
                transform_response: true,
                transform_stream: true,
            })
        }
        ProtocolPath::ChatFallback => {
            let request_body = convert_request(client, UpstreamProtocol::Chat, body)?;
            Ok(PathPlan {
                upstream_path: chat_path.to_string(),
                request_body,
                transform_response: true,
                transform_stream: true,
            })
        }
    }
}

/// 客户端方言 → 上游方言（请求方向）
pub fn convert_request(
    client: ClientProtocol,
    upstream: UpstreamProtocol,
    body: &Value,
) -> Result<Value, String> {
    use ClientProtocol as C;
    use UpstreamProtocol as U;
    match (client, upstream) {
        // 原样（防御性，正常不会走到）
        (C::Chat, U::Chat) => Ok(body.clone()),
        (C::Anthropic, U::Anthropic) => Ok(body.clone()),
        (C::Responses, U::Responses) => Ok(body.clone()),
        // → chat
        (C::Anthropic, U::Chat) => {
            let mut chat = crate::protocol::anthropic_to_openai(body)?;
            if let Some(messages) = chat.get_mut("messages").and_then(|v| v.as_array_mut()) {
                crate::protocol::preserve_invalid_tool_calls_as_text(messages);
            }
            Ok(chat)
        }
        (C::Responses, U::Chat) => {
            let mut chat = crate::protocol::responses_to_chat(body)?;
            if let Some(messages) = chat.get_mut("messages").and_then(|v| v.as_array_mut()) {
                crate::protocol::preserve_invalid_tool_calls_as_text(messages);
            }
            Ok(chat)
        }
        // → anthropic
        (C::Chat, U::Anthropic) => crate::protocol::chat_to_anthropic_request(body),
        (C::Responses, U::Anthropic) => crate::protocol::responses_request_to_anthropic(body),
        // → responses
        (C::Chat, U::Responses) => crate::protocol::chat_to_responses(body),
        (C::Anthropic, U::Responses) => crate::protocol::anthropic_to_responses(body),
        // 其它（embeddings 等不走这里）
        _ => Ok(body.clone()),
    }
}

/// 上游方言 → 客户端方言（响应方向）
///
/// `model` 是回退模型名（Gemini 响应自带 `modelVersion`，缺失时用它）。
pub fn convert_response(
    upstream: UpstreamProtocol,
    client: ClientProtocol,
    body: &Value,
    model: &str,
) -> Result<Value, String> {
    use ClientProtocol as C;
    use UpstreamProtocol as U;
    match (upstream, client) {
        (U::Chat, C::Chat) => Ok(body.clone()),
        (U::Anthropic, C::Anthropic) => Ok(body.clone()),
        (U::Responses, C::Responses) => Ok(body.clone()),
        // chat → 客户端
        (U::Chat, C::Anthropic) => crate::protocol::openai_to_anthropic(body),
        (U::Chat, C::Responses) => crate::protocol::chat_to_responses(body),
        // anthropic → 客户端
        (U::Anthropic, C::Chat) => crate::protocol::anthropic_to_openai_response(body),
        (U::Anthropic, C::Responses) => crate::protocol::anthropic_response_to_responses(body),
        // responses → 客户端
        (U::Responses, C::Chat) => crate::protocol::responses_to_chat_response(body),
        (U::Responses, C::Anthropic) => crate::protocol::responses_to_anthropic(body),
        // gemini → chat → 客户端
        (U::Gemini, C::Chat) => crate::protocol::gemini_to_chat(body, model),
        (U::Gemini, C::Anthropic) => {
            let chat = crate::protocol::gemini_to_chat(body, model)?;
            crate::protocol::openai_to_anthropic(&chat)
        }
        (U::Gemini, C::Responses) => {
            let chat = crate::protocol::gemini_to_chat(body, model)?;
            crate::protocol::chat_to_responses(&chat)
        }
        _ => Ok(body.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_path_keeps_body_untouched() {
        let body = serde_json::json!({"model": "m", "messages": []});
        let d = super::super::protocol_path::decide(
            ClientProtocol::Responses,
            UpstreamProtocol::Responses,
        );
        let plan = plan_request(&d, ClientProtocol::Responses, UpstreamProtocol::Responses, &body, "/chat/completions", "m", false).unwrap();
        assert_eq!(plan.request_body, body);
        assert_eq!(plan.upstream_path, "/responses");
        assert!(!plan.transform_response);
        assert!(!plan.transform_stream);
    }

    #[test]
    fn direct_path_converts_request_and_marks_response() {
        let body = serde_json::json!({
            "model": "m", "max_tokens": 100,
            "messages": [{"role": "user", "content": "hi"}]
        });
        let d = super::super::protocol_path::decide(
            ClientProtocol::Anthropic,
            UpstreamProtocol::Responses,
        );
        let plan = plan_request(&d, ClientProtocol::Anthropic, UpstreamProtocol::Responses, &body, "/chat/completions", "m", false).unwrap();
        assert_eq!(plan.upstream_path, "/responses");
        // system/messages → instructions/input
        assert!(plan.request_body.get("input").is_some());
        assert!(plan.request_body.get("messages").is_none());
        assert!(plan.transform_response);
        assert!(plan.transform_stream);
    }

    #[test]
    fn response_conversion_round_trips_through_chat() {
        // chat 响应 → anthropic
        let chat = serde_json::json!({
            "id": "c1", "model": "m",
            "choices": [{"message": {"role": "assistant", "content": "答案"}, "finish_reason": "stop"}]
        });
        let anth = convert_response(UpstreamProtocol::Chat, ClientProtocol::Anthropic, &chat, "m").unwrap();
        assert_eq!(anth["content"][0]["text"], "答案");
        assert_eq!(anth["content"][0]["type"], "text");
        assert_eq!(anth["stop_reason"], "end_turn");

        // chat 响应 → responses
        let resp = convert_response(UpstreamProtocol::Chat, ClientProtocol::Responses, &chat, "m").unwrap();
        assert_eq!(resp["object"], "response");
        assert!(resp["output"].is_array());
    }

    #[test]
    fn anthropic_response_becomes_responses() {
        let anth = serde_json::json!({
            "id": "msg_1", "model": "m", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "答案"}]
        });
        let resp =
            convert_response(UpstreamProtocol::Anthropic, ClientProtocol::Responses, &anth, "m").unwrap();
        assert_eq!(resp["output"][0]["content"][0]["text"], "答案");
    }
}
