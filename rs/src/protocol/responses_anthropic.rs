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

/// Responses 请求 → Anthropic 请求
///
/// 用于“客户端说 Responses（Codex）、上游说原生 Anthropic”的直接转换路径。
/// 映射要点：
/// - instructions → system
/// - input items → messages（message / function_call / function_call_output / reasoning）
/// - max_output_tokens → max_tokens
/// - tools（function）→ Anthropic tools
/// - tool_choice（字符串）→ Anthropic tool_choice
pub fn responses_request_to_anthropic(body: &Value) -> Result<Value, String> {
    let mut result = json!({});

    if let Some(model) = body.get("model").and_then(|m| m.as_str()) {
        result["model"] = json!(model);
    }

    // instructions → system
    if let Some(inst) = body.get("instructions").and_then(|i| i.as_str()) {
        if !inst.is_empty() {
            result["system"] = json!(inst);
        }
    }

    // input items → messages
    if let Some(input) = body.get("input").and_then(|i| i.as_array()) {
        result["messages"] = json!(responses_input_to_anthropic_messages(input));
    }

    // max_output_tokens → max_tokens（Anthropic 必填，给个安全默认）
    let max_tokens = body
        .get("max_output_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(4096);
    result["max_tokens"] = json!(max_tokens);

    for key in ["temperature", "top_p", "stream"] {
        if let Some(v) = body.get(key) {
            result[key] = v.clone();
        }
    }

    // reasoning.effort → Anthropic thinking.budget_tokens（语义近似：effort 档位 → 预算）
    if let Some(effort) = body
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .and_then(|e| e.as_str())
    {
        let budget = match effort {
            "minimal" => 1024,
            "low" => 4096,
            "medium" => 8192,
            "high" => 16384,
            _ => 8192,
        };
        result["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
    }

    // tools（Responses function）→ Anthropic tools
    if let Some(tools) = body.get("tools").and_then(|t| t.as_array()) {
        let mut out = Vec::new();
        for tool in tools {
            // 只转 function 类型（hosted/内置工具 Anthropic 原生无对应 → 跳过）
            if tool.get("type").and_then(|t| t.as_str()) != Some("function") {
                continue;
            }
            if let Some(name) = tool.get("name").and_then(|n| n.as_str()) {
                out.push(json!({
                    "name": name,
                    "description": tool.get("description").cloned().unwrap_or(Value::Null),
                    "input_schema": tool.get("parameters").cloned().unwrap_or(json!({"type":"object"})),
                }));
            }
        }
        if !out.is_empty() {
            result["tools"] = json!(out);
        }
    }

    // tool_choice（字符串）→ Anthropic 对象
    if let Some(tc) = body.get("tool_choice").and_then(|t| t.as_str()) {
        let mapped = match tc {
            "auto" => json!({"type": "auto"}),
            "none" => json!({"type": "none"}),
            "required" => json!({"type": "any"}),
            other => json!({"type": "tool", "name": other}),
        };
        result["tool_choice"] = mapped;
    }

    Ok(result)
}

/// Responses input items → Anthropic messages
fn responses_input_to_anthropic_messages(input: &[Value]) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();

    for item in input {
        let itype = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match itype {
            "message" => {
                let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("user");
                let content = item.get("content").cloned().unwrap_or(Value::Null);
                let blocks = responses_content_to_anthropic_blocks(&content);
                if blocks.is_empty() {
                    continue;
                }
                // 同角色连续块合并（Anthropic 要求 user/assistant 交替，合并更安全）
                if let Some(last) = messages.last_mut() {
                    if last.get("role").and_then(|r| r.as_str()) == Some(role)
                        && last.get("content").and_then(|c| c.as_array()).is_some()
                    {
                        if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                            arr.extend(blocks);
                            continue;
                        }
                    }
                }
                messages.push(json!({"role": role, "content": blocks}));
            }
            "function_call" => {
                // → assistant 的 tool_use 块
                let id = item
                    .get("call_id")
                    .and_then(|c| c.as_str())
                    .or_else(|| item.get("id").and_then(|i| i.as_str()))
                    .unwrap_or("call_0");
                let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let arguments = item.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
                let input: Value = serde_json::from_str(arguments).unwrap_or(json!({}));
                messages.push(json!({
                    "role": "assistant",
                    "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]
                }));
            }
            "function_call_output" => {
                // → user 的 tool_result 块
                let call_id = item
                    .get("call_id")
                    .and_then(|c| c.as_str())
                    .unwrap_or("call_0");
                let output = item.get("output").cloned().unwrap_or(Value::Null);
                let content_text = match &output {
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string(other).unwrap_or_default(),
                };
                messages.push(json!({
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "content": content_text
                    }]
                }));
            }
            "reasoning" => {
                // → assistant 的 thinking 块（带密文时走思考桥，回放时能还原 reasoning item）
                if let Some(block) = crate::protocol::anthropic_block_from_openai_reasoning_item(item) {
                    messages.push(json!({"role": "assistant", "content": [block]}));
                }
            }
            _ => {}
        }
    }

    messages
}

/// Responses content → Anthropic content blocks
fn responses_content_to_anthropic_blocks(content: &Value) -> Vec<Value> {
    let mut blocks = Vec::new();
    let items: Vec<Value> = match content {
        Value::String(s) => vec![json!({"type": "input_text", "text": s})],
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    };
    for part in items {
        let ptype = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match ptype {
            "input_text" | "output_text" | "text" => {
                if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                    if !t.is_empty() {
                        blocks.push(json!({"type": "text", "text": t}));
                    }
                }
            }
            "input_image" => {
                if let Some(url) = part.get("image_url").and_then(|u| u.as_str()) {
                    if url.starts_with("data:") {
                        // base64 data URL → Anthropic source
                        if let Some(rest) = url.strip_prefix("data:") {
                            if let Some((media_type, b64)) = rest.split_once(";base64,") {
                                blocks.push(json!({
                                    "type": "image",
                                    "source": {"type": "base64", "media_type": media_type, "data": b64}
                                }));
                                continue;
                            }
                        }
                    }
                    blocks.push(json!({
                        "type": "image",
                        "source": {"type": "url", "url": url}
                    }));
                }
            }
            "input_file" => {
                if let Some(file_data) = part.get("file_data").and_then(|f| f.as_str()) {
                    blocks.push(json!({
                        "type": "document",
                        "source": {"type": "base64", "media_type": "application/pdf", "data": file_data}
                    }));
                }
            }
            _ => {}
        }
    }
    blocks
}

/// Anthropic 响应 → Responses 响应
///
/// 用于“客户端说 Responses（Codex）、上游说原生 Anthropic”的直接转换路径（非流式）。
pub fn anthropic_response_to_responses(body: &Value) -> Result<Value, String> {
    let mut output: Vec<Value> = Vec::new();

    if let Some(content) = body.get("content").and_then(|c| c.as_array()) {
        for block in content {
            let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match btype {
                "text" => {
                    let text = block.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    output.push(json!({
                        "id": format!("msg_{}", output.len()),
                        "type": "message",
                        "role": "assistant",
                        "status": "completed",
                        "content": [{"type": "output_text", "text": text, "annotations": []}]
                    }));
                }
                "tool_use" => {
                    let id = block.get("id").and_then(|i| i.as_str()).unwrap_or("call_0");
                    let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let input = block.get("input").cloned().unwrap_or(json!({}));
                    output.push(json!({
                        "id": format!("fc_{id}"),
                        "type": "function_call",
                        "status": "completed",
                        "call_id": id,
                        "name": name,
                        "arguments": serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string()),
                    }));
                }
                "thinking" | "redacted_thinking" => {
                    if let Some(item) = openai_reasoning_item_from_anthropic_block(block) {
                        output.push(item);
                    }
                }
                _ => {}
            }
        }
    }

    let status = match body.get("stop_reason").and_then(|s| s.as_str()) {
        Some("max_tokens") => "incomplete",
        _ => "completed",
    };

    let mut result = json!({
        "id": body.get("id").and_then(|i| i.as_str()).unwrap_or("resp_myapi"),
        "object": "response",
        "created_at": 0,
        "model": body.get("model").and_then(|m| m.as_str()).unwrap_or(""),
        "status": status,
        "output": output,
    });

    if let Some(u) = body.get("usage") {
        result["usage"] = anthropic_usage_to_responses(Some(u));
    }

    Ok(result)
}

/// Anthropic usage → Responses usage（Responses SSE / Responses 响应的格式）
///
/// Responses 格式：
/// ```json
/// {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 3},
///  "output_tokens": 20, "output_tokens_details": {"reasoning_tokens": 0},
///  "total_tokens": 30}
/// ```
pub fn anthropic_usage_to_responses(usage: Option<&Value>) -> Value {
    let u = usage.cloned().unwrap_or(Value::Null);
    let get = |k: &str| u.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let input = get("input_tokens");
    let output = get("output_tokens");
    let cached = get("cache_read_input_tokens");
    let cache_creation = get("cache_creation_input_tokens");
    let total = input + output;
    json!({
        "input_tokens": input,
        "input_tokens_details": {
            "cached_tokens": cached,
            "cache_creation_tokens": cache_creation,
        },
        "output_tokens": output,
        "output_tokens_details": {"reasoning_tokens": 0},
        "total_tokens": total,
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
    fn responses_request_to_anthropic_maps_items() {
        let req = json!({
            "model": "m",
            "instructions": "你是助手",
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "你好"}]},
                {"type": "function_call", "call_id": "call_1", "name": "search", "arguments": "{\"q\":1}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "结果"},
            ],
            "max_output_tokens": 100,
            "tools": [{"type": "function", "name": "search", "parameters": {"type": "object"}}]
        });
        let out = responses_request_to_anthropic(&req).unwrap();
        assert_eq!(out["system"], "你是助手");
        assert_eq!(out["max_tokens"], 100);
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["content"][0]["text"], "你好");
        // function_call → assistant tool_use
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["content"][0]["type"], "tool_use");
        assert_eq!(msgs[1]["content"][0]["id"], "call_1");
        // function_call_output → user tool_result
        assert_eq!(msgs[2]["role"], "user");
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "call_1");
        // tools → Anthropic input_schema
        assert_eq!(out["tools"][0]["input_schema"]["type"], "object");
    }

    #[test]
    fn anthropic_response_to_responses_maps_blocks() {
        let resp = json!({
            "id": "msg_1", "model": "m", "stop_reason": "end_turn",
            "content": [
                {"type": "text", "text": "答案"},
                {"type": "tool_use", "id": "call_1", "name": "search", "input": {"q": 1}},
                {"type": "thinking", "thinking": "想了一下", "signature": "SIG"},
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        });
        let out = anthropic_response_to_responses(&resp).unwrap();
        assert_eq!(out["status"], "completed");
        let items = out["output"].as_array().unwrap();
        assert_eq!(items[0]["type"], "message");
        assert_eq!(items[0]["content"][0]["text"], "答案");
        assert_eq!(items[1]["type"], "function_call");
        assert_eq!(items[1]["call_id"], "call_1");
        assert_eq!(items[1]["arguments"], "{\"q\":1}");
        assert_eq!(items[2]["type"], "reasoning");
        assert_eq!(out["usage"]["input_tokens"], 10);
    }

    #[test]
    fn anthropic_usage_becomes_responses_shape() {
        let u = anthropic_usage_to_responses(Some(&json!({
            "input_tokens": 10, "output_tokens": 20, "cache_read_input_tokens": 3
        })));
        assert_eq!(u["input_tokens"], 10);
        assert_eq!(u["output_tokens"], 20);
        assert_eq!(u["total_tokens"], 30);
        // Responses 把缓存 token 放在 details 里
        assert_eq!(u["input_tokens_details"]["cached_tokens"], 3);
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
