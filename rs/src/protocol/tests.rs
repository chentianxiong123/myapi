//! 单元测试（从内联 mod tests 整段拆出）
#![allow(unused_imports)]
use super::*;

#[test]
fn anthropic_basic_to_chat() {
    let body = json!({
        "model": "claude-3-5-sonnet",
        "system": "你是助手",
        "messages": [{"role": "user", "content": "你好"}],
        "max_tokens": 1000,
        "stream": true,
    });
    let out = anthropic_to_openai(&body).unwrap();
    assert_eq!(out["model"], "claude-3-5-sonnet");
    assert_eq!(out["messages"][0]["role"], "system");
    assert_eq!(out["messages"][0]["content"], "你是助手");
    assert_eq!(out["messages"][1]["role"], "user");
    assert_eq!(out["messages"][1]["content"], "你好");
    assert_eq!(out["max_tokens"], 1000);
    assert_eq!(out["stream"], true);
}

#[test]
fn anthropic_tool_use_to_chat() {
    let body = json!({
        "model": "m",
        "messages": [{"role": "assistant", "content": [
            {"type": "tool_use", "id": "call_1", "name": "search", "input": {"q": "rust"}}
        ]}],
        "max_tokens": 100,
    });
    let out = anthropic_to_openai(&body).unwrap();
    let msg = &out["messages"][0];
    assert_eq!(msg["tool_calls"][0]["id"], "call_1");
    assert_eq!(msg["tool_calls"][0]["function"]["name"], "search");
    assert!(msg["tool_calls"][0]["function"]["arguments"].as_str().unwrap().contains("rust"));
}

#[test]
fn anthropic_tool_result_to_chat() {
    let body = json!({
        "model": "m",
        "messages": [{"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "call_1", "content": "结果"}
        ]}],
        "max_tokens": 100,
    });
    let out = anthropic_to_openai(&body).unwrap();
    assert_eq!(out["messages"][0]["role"], "tool");
    assert_eq!(out["messages"][0]["tool_call_id"], "call_1");
    assert_eq!(out["messages"][0]["content"], "结果");
}

#[test]
fn chat_response_to_anthropic() {
    let body = json!({
        "id": "chatcmpl-1",
        "model": "m",
        "choices": [{"message": {"role": "assistant", "content": "你好"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5},
    });
    let out = openai_to_anthropic(&body).unwrap();
    assert_eq!(out["role"], "assistant");
    assert_eq!(out["content"][0]["type"], "text");
    assert_eq!(out["content"][0]["text"], "你好");
    assert_eq!(out["stop_reason"], "end_turn");
    assert_eq!(out["usage"]["input_tokens"], 10);
    assert_eq!(out["usage"]["output_tokens"], 5);
}

#[test]
fn reasoning_dialects_all_become_thinking_block() {
    // 上游方言不统一：agnes/DeepSeek 系用 reasoning_content，sensenova 用 reasoning。
    // 三种字段名都要能转成 Anthropic thinking 块（否则思维链被静默丢掉）。
    for field in ["reasoning_content", "reasoning", "thinking"] {
        let mut msg = json!({"role": "assistant", "content": "答案"});
        msg[field] = json!("思考过程");
        let body = json!({"choices": [{"message": msg, "finish_reason": "stop"}]});
        let out = openai_to_anthropic(&body).unwrap();
        let types: Vec<&str> = out["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(types, vec!["thinking", "text"], "字段 {} 应转成 thinking 块", field);
        assert_eq!(out["content"][0]["thinking"], "思考过程");
    }
}

#[test]
fn normalize_reasoning_fields_moves_sensenova_dialect() {
    // 归一化：reasoning → reasoning_content（保留原字段，不丢数据）
    let mut v = json!({"choices": [{"message": {"role": "assistant", "reasoning": "思考"}}]});
    assert!(normalize_reasoning_fields(&mut v));
    assert_eq!(v["choices"][0]["message"]["reasoning_content"], "思考");
    assert_eq!(v["choices"][0]["message"]["reasoning"], "思考", "原字段保留，不破坏透传语义");

    // 已有标准字段则不动
    let mut v2 = json!({"choices": [{"message": {"reasoning_content": "标准", "reasoning": "方言"}}]});
    assert!(!normalize_reasoning_fields(&mut v2));

    // delta 也认（流式）
    let mut v3 = json!({"choices": [{"delta": {"reasoning": "流式思考"}}]});
    assert!(normalize_reasoning_fields(&mut v3));
    assert_eq!(v3["choices"][0]["delta"]["reasoning_content"], "流式思考");
}

#[test]
fn chat_tool_calls_to_anthropic() {
    let body = json!({
        "choices": [{"message": {"role": "assistant", "content": null,
            "tool_calls": [{"id": "call_1", "type": "function",
                "function": {"name": "search", "arguments": "{\"q\":\"rust\"}"}}]},
            "finish_reason": "tool_calls"}],
    });
    let out = openai_to_anthropic(&body).unwrap();
    assert_eq!(out["stop_reason"], "tool_use");
    assert_eq!(out["content"][0]["type"], "tool_use");
    assert_eq!(out["content"][0]["name"], "search");
    assert_eq!(out["content"][0]["input"]["q"], "rust");
}

#[test]
fn inject_usage_on_stream() {
    let mut body = json!({"model": "m", "stream": true, "messages": []});
    inject_stream_include_usage(&mut body);
    assert_eq!(body["stream_options"]["include_usage"], true);
}

#[test]
fn responses_message_to_chat() {
    let body = json!({
        "model": "gpt-5",
        "instructions": "你是助手",
        "input": [{"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "你好"}]}],
        "max_output_tokens": 1000,
    });
    let out = responses_to_chat(&body).unwrap();
    assert_eq!(out["messages"][0]["role"], "system");
    assert_eq!(out["messages"][0]["content"], "你是助手");
    assert_eq!(out["messages"][1]["role"], "user");
    assert_eq!(out["messages"][1]["content"], "你好");
    assert_eq!(out["max_tokens"], 1000);
}

#[test]
fn responses_reasoning_to_chat() {
    // 思考模式：responses `reasoning: {effort}` → chat `reasoning_effort`
    let body = json!({
        "model": "gpt-5",
        "reasoning": {"effort": "high"},
        "input": [{"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "hi"}]}],
    });
    let out = responses_to_chat(&body).unwrap();
    assert_eq!(out["reasoning_effort"], "high", "responses reasoning.effort 应转 chat reasoning_effort");
}

#[test]
fn responses_function_call_to_chat() {
    let body = json!({
        "model": "gpt-5",
        "input": [
            {"type": "function_call", "call_id": "call_1", "name": "search",
             "arguments": "{\"q\":\"rust\"}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "结果"},
        ],
    });
    let out = responses_to_chat(&body).unwrap();
    assert_eq!(out["messages"][0]["role"], "assistant");
    assert_eq!(out["messages"][0]["tool_calls"][0]["function"]["name"], "search");
    assert_eq!(out["messages"][1]["role"], "tool");
    assert_eq!(out["messages"][1]["tool_call_id"], "call_1");
    assert_eq!(out["messages"][1]["content"], "结果");
}

#[test]
fn chat_response_to_responses() {
    let body = json!({
        "id": "chatcmpl-1", "model": "m", "created": 123,
        "choices": [{"message": {"role": "assistant", "content": "你好"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5},
    });
    let out = chat_to_responses(&body).unwrap();
    assert_eq!(out["object"], "response");
    assert_eq!(out["status"], "completed");
    assert_eq!(out["output"][0]["type"], "message");
    assert_eq!(out["output"][0]["content"][0]["text"], "你好");
    assert_eq!(out["usage"]["input_tokens"], 10);
}

#[test]
fn chat_tool_calls_to_responses() {
    let body = json!({
        "choices": [{"message": {"role": "assistant", "content": null,
            "tool_calls": [{"id": "call_1", "type": "function",
                "function": {"name": "search", "arguments": "{\"q\":\"rust\"}"}}]},
            "finish_reason": "tool_calls"}],
    });
    let out = chat_to_responses(&body).unwrap();
    assert_eq!(out["output"][0]["type"], "function_call");
    assert_eq!(out["output"][0]["name"], "search");
    assert_eq!(out["output"][0]["call_id"], "call_1");
}

#[test]
fn chat_to_anthropic_request_basic() {
    let body = json!({
        "model": "m", "max_tokens": 100, "temperature": 0.5,
        "messages": [
            {"role": "system", "content": "你是助手"},
            {"role": "user", "content": "你好"},
            {"role": "assistant", "content": "好的",
             "tool_calls": [{"id": "call_1", "type": "function",
                 "function": {"name": "search", "arguments": "{\"q\":\"r\"}"}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "结果"},
        ],
        "tools": [{"type": "function", "function": {"name": "search",
            "description": "搜索", "parameters": {"type": "object", "properties": {}}}}],
    });
    let out = chat_to_anthropic_request(&body).unwrap();
    assert_eq!(out["system"], "你是助手");
    assert_eq!(out["messages"][0]["role"], "user");
    assert_eq!(out["messages"][0]["content"][0]["type"], "text");
    assert_eq!(out["messages"][1]["role"], "assistant");
    assert_eq!(out["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(out["messages"][1]["content"][1]["name"], "search");
    assert_eq!(out["messages"][2]["role"], "user");
    assert_eq!(out["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(out["max_tokens"], 100);
    assert_eq!(out["tools"][0]["type"], "tool");
    assert_eq!(out["tools"][0]["name"], "search");
}

#[test]
fn anthropic_response_to_chat() {
    let body = json!({
        "id": "msg_1", "model": "claude-x",
        "content": [
            {"type": "text", "text": "你好"},
            {"type": "tool_use", "id": "call_1", "name": "search", "input": {"q": "r"}},
        ],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 3},
    });
    let out = anthropic_to_openai_response(&body).unwrap();
    assert_eq!(out["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(out["choices"][0]["message"]["content"], "你好");
    assert_eq!(out["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "search");
    assert_eq!(out["usage"]["prompt_tokens"], 13);
    assert_eq!(out["usage"]["completion_tokens"], 5);
}

#[test]
fn anthropic_response_thinking_to_reasoning() {
    let body = json!({
        "content": [{"type": "thinking", "thinking": "思考中"}],
        "stop_reason": "end_turn",
    });
    let out = anthropic_to_openai_response(&body).unwrap();
    assert_eq!(out["choices"][0]["message"]["reasoning_content"], "思考中");
}

#[test]
fn thinking_object_enabled_maps_by_budget() {
    // 学 cc-switch：Anthropic thinking 是**对象**（{type, budget_tokens}），不是数组。
    // enabled + budget 分段：<4000 low / <16000 medium / 其余 high。
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "enabled", "budget_tokens": 2048}})), Some("low"));
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "enabled", "budget_tokens": 8192}})), Some("medium"));
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "enabled", "budget_tokens": 24576}})), Some("high"));
}

#[test]
fn thinking_adaptive_maps_xhigh() {
    // adaptive（Claude 5.x 默认）→ xhigh（最大推理）
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "adaptive"}})), Some("xhigh"));
}

#[test]
fn thinking_disabled_or_missing_is_none() {
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "disabled"}})), None);
    assert_eq!(resolve_reasoning_effort(&json!({})), None);
}

#[test]
fn output_config_effort_wins_and_floor_when_thinking_off() {
    // Priority 1：output_config.effort 优先（thinking on 时原样保留）
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "enabled"}, "output_config": {"effort": "high"}})), Some("high"));
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "enabled"}, "output_config": {"effort": "xhigh"}})), Some("xhigh"));
    // Claude 5.x 省略 thinking = adaptive 默认（不 floor）
    assert_eq!(resolve_reasoning_effort(&json!({"model": "claude-opus-5", "output_config": {"effort": "high"}})), Some("high"));
    // 显式 thinking: disabled + effort → floor low
    assert_eq!(resolve_reasoning_effort(&json!({"thinking": {"type": "disabled"}, "output_config": {"effort": "high"}})), Some("low"));
    // 非 Claude 模型省略 thinking（=off）+ effort → floor low
    assert_eq!(resolve_reasoning_effort(&json!({"model": "gpt-5", "output_config": {"effort": "high"}})), Some("low"));
}

#[test]
fn effort_max_clamped_by_model() {
    // max 仅支持模型的模型保留，否则回退 xhigh（均带 thinking on）
    assert_eq!(resolve_reasoning_effort(&json!({"model": "gpt-5.6", "thinking": {"type": "enabled"}, "output_config": {"effort": "max"}})), Some("max"));
    assert_eq!(resolve_reasoning_effort(&json!({"model": "gpt-5", "thinking": {"type": "enabled"}, "output_config": {"effort": "max"}})), Some("xhigh"));
}

#[test]
fn gpt_pro_effort_clamped() {
    // gpt-5-pro 强制 high；其他 gpt-pro 最低 medium（带 thinking on）
    assert_eq!(resolve_reasoning_effort(&json!({"model": "gpt-5-pro", "thinking": {"type": "enabled"}, "output_config": {"effort": "low"}})), Some("high"));
    assert_eq!(resolve_reasoning_effort(&json!({"model": "gpt-4-pro", "thinking": {"type": "enabled"}, "output_config": {"effort": "low"}})), Some("medium"));
}

#[test]
fn chat_effort_to_anthropic_thinking_budget() {
    // 学 cc-switch effort_to_thinking_budget：2048/8192/16384/24576
    let out = chat_to_anthropic_request(&json!({"model": "m", "reasoning_effort": "high"})).unwrap();
    assert_eq!(out["thinking"]["type"], "enabled");
    assert_eq!(out["thinking"]["budget_tokens"], 16384);
    let out2 = chat_to_anthropic_request(&json!({"model": "m", "reasoning_effort": "xhigh"})).unwrap();
    assert_eq!(out2["thinking"]["budget_tokens"], 24576);
}
// ==================== Gemini（chat ↔ Gemini Native）====================

#[test]
fn chat_to_gemini_maps_system_messages_and_contents() {
    let chat = json!({
        "model": "gemini-2.5-pro",
        "messages": [
            {"role": "system", "content": "你是助手"},
            {"role": "user", "content": "你好"}
        ],
        "max_tokens": 128,
        "temperature": 0.7
    });

    let g = chat_to_gemini(&chat, "gemini-2.5-pro").unwrap();
    assert_eq!(g["systemInstruction"]["parts"][0]["text"], "你是助手");
    assert_eq!(g["contents"][0]["role"], "user");
    assert_eq!(g["contents"][0]["parts"][0]["text"], "你好");
    assert_eq!(g["generationConfig"]["maxOutputTokens"], 128);
    assert_eq!(g["generationConfig"]["temperature"], 0.7);
}

#[test]
fn chat_to_gemini_maps_assistant_to_model_role() {
    let chat = json!({
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "hello"}
        ]
    });
    let g = chat_to_gemini(&chat, "gemini-2.5-pro").unwrap();
    assert_eq!(g["contents"][1]["role"], "model");
    assert_eq!(g["contents"][1]["parts"][0]["text"], "hello");
}

#[test]
fn chat_to_gemini_maps_tool_calls_and_results() {
    let chat = json!({
        "messages": [
            {"role": "user", "content": "查天气"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"BJ\"}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "sunny"}
        ],
        "tools": [
            {"type": "function", "function": {"name": "get_weather", "description": "查天气", "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}}
        ],
        "tool_choice": "auto"
    });

    let g = chat_to_gemini(&chat, "gemini-2.5-pro").unwrap();
    // assistant → model + functionCall
    assert_eq!(g["contents"][1]["role"], "model");
    assert_eq!(g["contents"][1]["parts"][0]["functionCall"]["name"], "get_weather");
    assert_eq!(g["contents"][1]["parts"][0]["functionCall"]["args"]["city"], "BJ");
    // tool 结果 → functionResponse（带函数名）
    assert_eq!(g["contents"][2]["role"], "user");
    assert_eq!(g["contents"][2]["parts"][0]["functionResponse"]["name"], "get_weather");
    assert_eq!(g["contents"][2]["parts"][0]["functionResponse"]["response"]["content"], "sunny");
    // tools → functionDeclarations
    assert_eq!(g["tools"][0]["functionDeclarations"][0]["name"], "get_weather");
    // tool_choice → toolConfig
    assert_eq!(g["toolConfig"]["functionCallingConfig"]["mode"], "AUTO");
}

#[test]
fn chat_to_gemini_tool_result_without_known_call_id_errors() {
    let chat = json!({
        "messages": [{"role": "tool", "tool_call_id": "unknown", "content": "x"}]
    });
    assert!(chat_to_gemini(&chat, "gemini-2.5-pro").is_err());
}

#[test]
fn chat_to_gemini_maps_thinking_budget_from_effort() {
    let chat = json!({
        "messages": [{"role": "user", "content": "hi"}],
        "reasoning_effort": "high"
    });
    let g = chat_to_gemini(&chat, "gemini-2.5-pro").unwrap();
    assert_eq!(g["generationConfig"]["thinkingConfig"]["thinkingBudget"], 24_576);
}

#[test]
fn chat_to_gemini_strips_unsupported_schema_keywords() {
    let chat = json!({
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{"type": "function", "function": {
            "name": "f",
            "parameters": {"$schema": "https://json-schema.org/draft/2020-12/schema", "additionalProperties": false, "type": "object"}
        }}]
    });
    let g = chat_to_gemini(&chat, "gemini-2.5-pro").unwrap();
    let params = &g["tools"][0]["functionDeclarations"][0]["parameters"];
    assert!(params.get("$schema").is_none());
    assert!(params.get("additionalProperties").is_none());
    assert_eq!(params["type"], "object");
}

#[test]
fn gemini_to_chat_maps_text_and_usage() {
    let g = json!({
        "responseId": "resp_1",
        "modelVersion": "gemini-2.5-pro",
        "candidates": [{
            "content": {"parts": [{"text": "你好"}], "role": "model"},
            "finishReason": "STOP"
        }],
        "usageMetadata": {
            "promptTokenCount": 100,
            "candidatesTokenCount": 20,
            "totalTokenCount": 120,
            "cachedContentTokenCount": 40
        }
    });

    let chat = gemini_to_chat(&g, "gemini-2.5-pro").unwrap();
    assert_eq!(chat["object"], "chat.completion");
    assert_eq!(chat["choices"][0]["message"]["content"], "你好");
    assert_eq!(chat["choices"][0]["finish_reason"], "stop");
    assert_eq!(chat["usage"]["prompt_tokens"], 100);
    assert_eq!(chat["usage"]["completion_tokens"], 20);
    assert_eq!(chat["usage"]["total_tokens"], 120);
    assert_eq!(chat["usage"]["prompt_tokens_details"]["cached_tokens"], 40);
}

#[test]
fn gemini_to_chat_separates_thought_parts_into_reasoning() {
    let g = json!({
        "candidates": [{
            "content": {"parts": [
                {"text": "先想想", "thought": true},
                {"text": "答案"}
            ]}
        }]
    });
    let chat = gemini_to_chat(&g, "gemini-2.5-pro").unwrap();
    assert_eq!(chat["choices"][0]["message"]["reasoning_content"], "先想想");
    assert_eq!(chat["choices"][0]["message"]["content"], "答案");
}

#[test]
fn gemini_to_chat_maps_function_call_to_tool_calls() {
    let g = json!({
        "candidates": [{
            "content": {"parts": [{"functionCall": {"name": "get_weather", "args": {"city": "BJ"}}}]},
            "finishReason": "STOP"
        }]
    });
    let chat = gemini_to_chat(&g, "gemini-2.5-pro").unwrap();
    assert_eq!(chat["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(chat["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "get_weather");
    assert_eq!(
        chat["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"city\":\"BJ\"}"
    );
}

#[test]
fn gemini_to_chat_handles_safety_block() {
    let g = json!({
        "promptFeedback": {"blockReason": "SAFETY"},
        "candidates": []
    });
    let chat = gemini_to_chat(&g, "gemini-2.5-pro").unwrap();
    assert_eq!(chat["choices"][0]["finish_reason"], "content_filter");
    assert!(chat["choices"][0]["message"]["content"]
        .as_str()
        .unwrap()
        .contains("safety filters"));
}

#[test]
fn gemini_finish_reason_mapping() {
    assert_eq!(gemini_finish_reason(Some("MAX_TOKENS"), false), "length");
    assert_eq!(gemini_finish_reason(Some("STOP"), false), "stop");
    assert_eq!(gemini_finish_reason(Some("STOP"), true), "tool_calls");
    assert_eq!(gemini_finish_reason(Some("SAFETY"), false), "content_filter");
    assert_eq!(gemini_finish_reason(None, false), "stop");
}

#[test]
fn gemini_url_dedups_version_segment() {
    // base_url 已含 /v1beta，endpoint 也带 → 只留一份
    let url = build_gemini_url(
        "https://generativelanguage.googleapis.com/v1beta",
        "/v1beta/models/gemini-2.5-pro:generateContent",
    );
    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
    );
    // base_url 不含版本段 → 直接拼
    let url2 = build_gemini_url("https://gw.example.com", "/v1beta/models/gemini-2.5-pro:generateContent");
    assert_eq!(
        url2,
        "https://gw.example.com/v1beta/models/gemini-2.5-pro:generateContent"
    );
}

#[test]
fn gemini_endpoint_switches_on_stream() {
    assert_eq!(gemini_endpoint("gemini-2.5-pro", false), "/models/gemini-2.5-pro:generateContent");
    assert_eq!(
        gemini_endpoint("gemini-2.5-pro", true),
        "/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
    );
}

#[test]
fn debug_convert_request_responses_to_chat() {
    let body = json!({
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "查天气"}]},
            {"type": "function_call", "call_id": "fc_1", "name": "get_weather", "arguments": "{oops"},
            {"type": "function_call_output", "call_id": "fc_1", "output": "sunny"}
        ]
    });
    let chat = crate::gateway::protocol_path_exec::convert_request(
        crate::gateway::protocol_path::ClientProtocol::Responses,
        crate::gateway::protocol_path::UpstreamProtocol::Chat,
        &body,
    ).unwrap();
    println!("CONVERTED={}", serde_json::to_string(&chat).unwrap());
}
