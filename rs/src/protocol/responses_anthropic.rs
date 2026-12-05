//! Anthropic Messages ↔ OpenAI Responses 协议转换。
//!
//! 移植自 cc-switch（`src-tauri/src/proxy/providers/transform_responses.rs`，
//! MIT License, Copyright (c) 2025 Jason Young），按本项目风格重写：
//! - 去掉 cc-switch 产品特例（Codex OAuth / xAI sanitize / Moonshot schema 补丁）
//! - 保留协议语义：system→instructions、messages→input、工具/多模态/思考块完整映射、
//!   max_output_tokens 下限钳制、reasoning effort 映射、usage 字段名回退
//!
//! 为什么需要这一对：Responses 客户端（Codex）与 Anthropic 客户端（Claude Code）
//! 之间要能互通，且**不能都退化成 chat**——那样会丢 `previous_response_id`、
//! 内置工具、加密 reasoning 等 Responses 独有语义。

use serde_json::{Value, json};

/// Responses API 拒绝 `max_output_tokens < 16`；Anthropic 客户端会发 `max_tokens=1`
/// 的探测请求（如 Claude Desktop 的模型可用性探测），所以低于下限时抬到最小值而不是整单失败。
const RESPONSES_MIN_MAX_OUTPUT_TOKENS: u64 = 16;

/// Anthropic 请求 → Responses 请求
pub fn anthropic_to_responses(body: &Value) -> Result<Value, String> {
    let mut result = json!({});

    if let Some(model) = body.get("model").and_then(|m| m.as_str()) {
        result["model"] = json!(model);
    }

    // system → instructions（Responses 用 instructions 字段）
    if let Some(system) = body.get("system") {
        let instructions = if let Some(text) = system.as_str() {
            text.to_string()
        } else if let Some(arr) = system.as_array() {
            arr.iter()
                .filter_map(|m| m.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            String::new()
        };
        if !instructions.is_empty() {
            result["instructions"] = json!(instructions);
        }
    }

    // messages → input
    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
        result["input"] = json!(convert_messages_to_input(msgs));
    }

    // max_tokens → max_output_tokens（低于下限则钳到下限）
    if let Some(v) = body.get("max_tokens") {
        result["max_output_tokens"] = match v.as_u64() {
            Some(n) if (1..RESPONSES_MIN_MAX_OUTPUT_TOKENS).contains(&n) => {
                json!(RESPONSES_MIN_MAX_OUTPUT_TOKENS)
            }
            _ => v.clone(),
        };
    }

    // 直接透传的参数
    for key in ["temperature", "top_p", "stream"] {
        if let Some(v) = body.get(key) {
            result[key] = v.clone();
        }
    }

    // Anthropic thinking → Responses reasoning.effort
    if let Some(effort) = crate::protocol::resolve_reasoning_effort(body) {
        result["reasoning"] = json!({"effort": effort});
    }

    // stop_sequences：Responses 不支持（丢弃）

    // tools → Responses 工具（function 类型直传；Anthropic 内置 web_search 转 hosted 工具）
    if let Some(tools) = body.get("tools").and_then(|t| t.as_array()) {
        let mut out = Vec::new();
        for tool in tools {
            if tool.get("type").and_then(|t| t.as_str()) == Some("BatchTool") {
                continue;
            }
            if is_anthropic_web_search_tool(tool) {
                if let Some(t) = anthropic_web_search_to_responses(tool) {
                    out.push(t);
                }
                continue;
            }
            if let Some(name) = tool.get("name").and_then(|n| n.as_str()) {
                out.push(json!({
                    "type": "function",
                    "name": name,
                    "description": tool.get("description").cloned().unwrap_or(Value::Null),
                    "parameters": tool.get("input_schema").cloned().unwrap_or(json!({"type":"object"})),
                }));
            }
        }
        if !out.is_empty() {
            result["tools"] = json!(out);
        }
    }

    // tool_choice：Responses 只认字符串
    if let Some(tc) = body.get("tool_choice") {
        let mapped = match tc.get("type").and_then(|t| t.as_str()) {
            Some("auto") => Some("auto".to_string()),
            Some("any") => Some("required".to_string()),
            Some("none") => Some("none".to_string()),
            Some("tool") => tc.get("name").and_then(|n| n.as_str()).map(String::from),
            _ => None,
        };
        if let Some(m) = mapped {
            result["tool_choice"] = json!(m);
        }
    }

    Ok(result)
}

/// messages → Responses input items
fn convert_messages_to_input(messages: &[Value]) -> Vec<Value> {
    let mut input = Vec::new();
    for msg in messages {
        let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
        let content = msg.get("content");
        let mut message_content: Vec<Value> = Vec::new();

        match content {
            // 字符串内容
            Some(Value::String(text)) => {
                let ctype = if role == "assistant" { "output_text" } else { "input_text" };
                input.push(json!({
                    "role": role,
                    "content": [{"type": ctype, "text": text}]
                }));
            }
            // 数组内容（多模态 / 工具 / 思考）
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    match block.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                                let ctype = if role == "assistant" { "output_text" } else { "input_text" };
                                message_content.push(json!({"type": ctype, "text": text}));
                            }
                        }
                        "image" => {
                            if let Some(part) = anthropic_image_to_responses_part(block) {
                                message_content.push(part);
                            }
                        }
                        "document" => {
                            if let Some(part) = anthropic_document_to_responses_part(block) {
                                message_content.push(part);
                            }
                        }
                        "tool_use" => {
                            // 工具调用提升为独立 function_call item
                            flush_message_content(&mut input, &mut message_content, role);
                            input.push(json!({
                                "type": "function_call",
                                "call_id": block.get("id").and_then(|i| i.as_str()).unwrap_or(""),
                                "name": block.get("name").and_then(|n| n.as_str()).unwrap_or(""),
                                "arguments": serde_json::to_string(
                                    &block.get("input").cloned().unwrap_or(json!({}))
                                ).unwrap_or_else(|_| "{}".to_string()),
                            }));
                        }
                        "tool_result" => {
                            // 工具结果提升为独立 function_call_output item
                            flush_message_content(&mut input, &mut message_content, role);
                            input.push(json!({
                                "type": "function_call_output",
                                "call_id": block.get("tool_use_id").and_then(|i| i.as_str()).unwrap_or(""),
                                "output": anthropic_tool_result_to_responses_output(block),
                            }));
                        }
                        "thinking" | "redacted_thinking" => {
                            if let Some(item) = openai_reasoning_item_from_anthropic_block(block) {
                                flush_message_content(&mut input, &mut message_content, role);
                                input.push(item);
                            }
                        }
                        _ => {}
                    }
                }
                flush_message_content(&mut input, &mut message_content, role);
            }
            _ => {}
        }
    }
    input
}

/// 把累积的文本/多模态内容作为一个 message item 落盘
fn flush_message_content(input: &mut Vec<Value>, message_content: &mut Vec<Value>, role: &str) {
    if !message_content.is_empty() {
        input.push(json!({"role": role, "content": message_content.clone()}));
        message_content.clear();
    }
}

/// Anthropic image 块 → Responses input_image
fn anthropic_image_to_responses_part(block: &Value) -> Option<Value> {
    let source = block.get("source")?;
    match source.get("type").and_then(|t| t.as_str()) {
        Some("url") => source
            .get("url")
            .and_then(|u| u.as_str())
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(|u| json!({"type": "input_image", "image_url": u})),
        Some("base64") | None => {
            let data = source.get("data").and_then(|d| d.as_str())?;
            if data.is_empty() {
                return None;
            }
            let media = source.get("media_type").and_then(|m| m.as_str()).unwrap_or("image/png");
            Some(json!({
                "type": "input_image",
                "image_url": format!("data:{};base64,{}", media, data)
            }))
        }
        _ => None,
    }
}

/// Anthropic document 块 → Responses input_file
fn anthropic_document_to_responses_part(block: &Value) -> Option<Value> {
    let source = block.get("source")?;
    match source.get("type").and_then(|t| t.as_str()) {
        Some("url") => {
            let url = source.get("url").and_then(|u| u.as_str())?;
            let filename = block
                .get("title")
                .or_else(|| block.get("filename"))
                .and_then(|f| f.as_str())
                .unwrap_or("document");
            Some(json!({"type": "input_file", "filename": filename, "file_url": url}))
        }
        Some("base64") | None => {
            let data = source.get("data").and_then(|d| d.as_str())?;
            if data.is_empty() {
                return None;
            }
            let media = source.get("media_type").and_then(|m| m.as_str()).unwrap_or("application/pdf");
            let filename = block
                .get("title")
                .or_else(|| block.get("filename"))
                .and_then(|f| f.as_str())
                .unwrap_or("document.pdf");
            Some(json!({
                "type": "input_file",
                "filename": filename,
                "file_data": format!("data:{};base64,{}", media, data)
            }))
        }
        _ => None,
    }
}

/// Anthropic tool_result → Responses function_call_output 的 output
fn anthropic_tool_result_to_responses_output(block: &Value) -> Value {
    match block.get("content") {
        Some(Value::String(s)) => json!(s),
        Some(Value::Array(blocks)) => {
            let texts: Vec<String> = blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()).map(String::from))
                .collect();
            if texts.is_empty() {
                json!("")
            } else {
                json!(texts.join("\n"))
            }
        }
        Some(other) => other.clone(),
        None => json!(""),
    }
}

/// Anthropic thinking 块 → Responses reasoning item（带 encrypted_content 时保留密文）
///
/// 若 thinking 块带**思考信封**（思考桥写入），优先按信封还原原始 reasoning item（无损）；
/// 否则退化为普通 reasoning item（summary 文本）。
fn openai_reasoning_item_from_anthropic_block(block: &Value) -> Option<Value> {
    if let Some(item) = crate::protocol::openai_reasoning_item_from_anthropic_block(block) {
        return Some(item);
    }
    let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
    if btype == "redacted_thinking" {
        let data = block.get("data").and_then(|d| d.as_str())?;
        return Some(json!({
            "type": "reasoning",
            "encrypted_content": data,
        }));
    }
    let thinking = block.get("thinking").and_then(|t| t.as_str())?;
    if thinking.is_empty() {
        return None;
    }
    let mut item = json!({
        "type": "reasoning",
        "summary": [{"type": "summary_text", "text": thinking}],
    });
    // Anthropic 的签名块（signature）相当于 Responses 的 encrypted_content 语义位
    if let Some(sig) = block.get("signature").and_then(|s| s.as_str()) {
        if !sig.is_empty() {
            item["encrypted_content"] = json!(sig);
        }
    }
    Some(item)
}

/// Anthropic 内置 web_search 工具 → Responses hosted 工具
fn is_anthropic_web_search_tool(tool: &Value) -> bool {
    let t = tool.get("type").and_then(|t| t.as_str()).unwrap_or("");
    t.starts_with("web_search")
}

fn anthropic_web_search_to_responses(tool: &Value) -> Option<Value> {
    let ttype = tool.get("type").and_then(|t| t.as_str())?;
    // Responses hosted 工具类型固定为 web_search_preview
    let mut out = json!({"type": "web_search_preview"});
    if let Some(max_uses) = tool.get("max_uses").and_then(|m| m.as_u64()) {
        out["max_uses"] = json!(max_uses);
    }
    let _ = ttype;
    Some(out)
}

/// Responses 响应 → Anthropic 响应
pub fn responses_to_anthropic(body: &Value) -> Result<Value, String> {
    let mut content: Vec<Value> = Vec::new();
    let mut stop_reason = "end_turn";

    for item in body.get("output").and_then(|o| o.as_array()).into_iter().flatten() {
        match item.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "reasoning" => {
                // reasoning item → thinking 块
                // 有密文时用思考桥（信封塞 signature/data）→ 客户端回放时能无损还原
                if let Some(block) = crate::protocol::anthropic_block_from_openai_reasoning_item(item) {
                    content.push(block);
                    continue;
                }
                // 无密文：只搬摘要文本
                let summary = item
                    .get("summary")
                    .and_then(|s| s.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|s| s.get("text").and_then(|t| t.as_str()))
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    })
                    .unwrap_or_default();
                if !summary.is_empty() {
                    content.push(json!({"type": "thinking", "thinking": summary}));
                }
            }
            "message" => {
                if let Some(parts) = item.get("content").and_then(|c| c.as_array()) {
                    for p in parts {
                        match p.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                            "output_text" | "text" => {
                                if let Some(text) = p.get("text").and_then(|t| t.as_str()) {
                                    content.push(json!({"type": "text", "text": text}));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            "function_call" => {
                let args = item.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
                let input: Value = serde_json::from_str(args).unwrap_or(json!({}));
                content.push(json!({
                    "type": "tool_use",
                    "id": item.get("call_id").or_else(|| item.get("id")).and_then(|i| i.as_str()).unwrap_or(""),
                    "name": item.get("name").and_then(|n| n.as_str()).unwrap_or(""),
                    "input": input,
                }));
                stop_reason = "tool_use";
            }
            _ => {}
        }
    }

    // usage → Anthropic 三桶
    let usage = responses_usage_to_anthropic(body.get("usage"));

    Ok(json!({
        "id": body.get("id").and_then(|i| i.as_str()).unwrap_or("msg_gateway"),
        "type": "message",
        "role": "assistant",
        "model": body.get("model").and_then(|m| m.as_str()).unwrap_or(""),
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": Value::Null,
        "usage": usage,
    }))
}

/// Responses usage → Anthropic usage（字段名回退：input_tokens/prompt_tokens…）
pub fn responses_usage_to_anthropic(usage: Option<&Value>) -> Value {
    let u = usage.cloned().unwrap_or(Value::Null);
    let get = |k: &str| u.get(k).and_then(|v| v.as_i64());
    let input = get("input_tokens").or_else(|| get("prompt_tokens")).unwrap_or(0);
    let output = get("output_tokens").or_else(|| get("completion_tokens")).unwrap_or(0);
    let cache_read = get("cache_read_input_tokens")
        .or_else(|| get("cached_tokens"))
        .or_else(|| {
            u.get("input_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .and_then(|x| x.as_i64())
        })
        .unwrap_or(0);
    let cache_creation = get("cache_creation_input_tokens")
        .or_else(|| {
            u.get("input_tokens_details")
                .and_then(|d| d.get("cache_creation_tokens"))
                .and_then(|x| x.as_i64())
        })
        .unwrap_or(0);
    json!({
        "input_tokens": input,
        "output_tokens": output,
        "cache_read_input_tokens": cache_read,
        "cache_creation_input_tokens": cache_creation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_request_to_responses_maps_core_fields() {
        let body = json!({
            "model": "m",
            "system": "你是助手",
            "messages": [{"role": "user", "content": "你好"}],
            "max_tokens": 1,
            "temperature": 0.7,
            "thinking": {"type": "enabled", "budget_tokens": 1024},
        });
        let out = anthropic_to_responses(&body).unwrap();
        assert_eq!(out["model"], "m");
        assert_eq!(out["instructions"], "你是助手");
        assert_eq!(out["input"][0]["role"], "user");
        assert_eq!(out["input"][0]["content"][0]["type"], "input_text");
        // Responses 拒绝 max_output_tokens < 16 → 钳到 16
        assert_eq!(out["max_output_tokens"], 16);
        assert_eq!(out["temperature"], 0.7);
        assert!(out.get("reasoning").is_some(), "thinking → reasoning.effort");
    }

    #[test]
    fn tool_use_and_result_become_function_items() {
        let body = json!({
            "model": "m",
            "messages": [
                {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "call_1", "name": "search", "input": {"q": "rust"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "结果"}
                ]}
            ],
            "max_tokens": 100,
        });
        let out = anthropic_to_responses(&body).unwrap();
        let input = out["input"].as_array().unwrap();
        assert_eq!(input[0]["type"], "function_call");
        assert_eq!(input[0]["call_id"], "call_1");
        assert_eq!(input[0]["name"], "search");
        assert_eq!(input[1]["type"], "function_call_output");
        assert_eq!(input[1]["call_id"], "call_1");
        assert_eq!(input[1]["output"], "结果");
    }

    #[test]
    fn image_block_becomes_input_image() {
        let body = json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}}
            ]}],
            "max_tokens": 100,
        });
        let out = anthropic_to_responses(&body).unwrap();
        let part = &out["input"][0]["content"][0];
        assert_eq!(part["type"], "input_image");
        assert_eq!(part["image_url"], "data:image/png;base64,AAA");
    }

    #[test]
    fn thinking_block_becomes_reasoning_item_with_signature() {
        let body = json!({
            "model": "m",
            "messages": [{"role": "assistant", "content": [
                {"type": "thinking", "thinking": "思考", "signature": "SIG"}
            ]}],
            "max_tokens": 100,
        });
        let out = anthropic_to_responses(&body).unwrap();
        assert_eq!(out["input"][0]["type"], "reasoning");
        assert_eq!(out["input"][0]["summary"][0]["text"], "思考");
        assert_eq!(out["input"][0]["encrypted_content"], "SIG");
    }

    #[test]
    fn responses_response_to_anthropic_maps_items() {
        let body = json!({
            "id": "resp_1",
            "model": "m",
            "output": [
                {"type": "reasoning", "summary": [{"type": "summary_text", "text": "思考"}], "encrypted_content": "ENC"},
                {"type": "message", "content": [{"type": "output_text", "text": "答案"}]},
                {"type": "function_call", "call_id": "c1", "name": "search", "arguments": "{\"q\":1}"}
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5, "input_tokens_details": {"cached_tokens": 3}}
        });
        let out = responses_to_anthropic(&body).unwrap();
        let content = out["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["thinking"], "思考");
        // 有密文时签名位放的是思考桥信封（可无损还原 reasoning item）
        assert!(content[0]["signature"]
            .as_str()
            .unwrap()
            .starts_with("myapi-openai-reasoning-v1:"));
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[2]["type"], "tool_use");
        assert_eq!(content[2]["input"]["q"], 1);
        assert_eq!(out["stop_reason"], "tool_use");
        assert_eq!(out["usage"]["input_tokens"], 10);
        assert_eq!(out["usage"]["cache_read_input_tokens"], 3);
    }

    #[test]
    fn usage_falls_back_to_openai_field_names() {
        let u = responses_usage_to_anthropic(Some(&json!({"prompt_tokens": 7, "completion_tokens": 2})));
        assert_eq!(u["input_tokens"], 7);
        assert_eq!(u["output_tokens"], 2);
    }

    #[test]
    fn reasoning_item_survives_anthropic_round_trip() {
        // 核心保证：Responses reasoning item（带密文）→ Anthropic thinking 块
        // → 客户端回放 → 还原成完整 reasoning item（不丢密文/摘要）
        let item = json!({
            "id": "rs_9",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "要调工具"}],
            "encrypted_content": "opaque-blob"
        });
        let resp = json!({"id": "resp_1", "model": "m", "output": [item.clone()]});

        // Responses → Anthropic
        let anth = responses_to_anthropic(&resp).unwrap();
        let block = &anth["content"][0];
        assert_eq!(block["type"], "thinking");
        assert!(block["signature"].as_str().unwrap().starts_with("myapi-openai-reasoning-v1:"));

        // 客户端把 assistant 消息回放 → Anthropic → Responses（应还原成原 item）
        let replay = json!({
            "model": "m",
            "messages": [{"role": "assistant", "content": [block.clone()]}],
            "max_tokens": 100,
        });
        let back = anthropic_to_responses(&replay).unwrap();
        assert_eq!(back["input"][0]["type"], "reasoning");
        assert_eq!(back["input"][0]["encrypted_content"], "opaque-blob");
        assert_eq!(back["input"][0]["summary"][0]["text"], "要调工具");
        assert_eq!(back["input"][0]["id"], "rs_9");
    }
}
