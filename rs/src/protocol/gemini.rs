//! chat ↔ Gemini Native（generateContent）方言转换
//!
//! 参考 cc-switch `proxy/providers/transform_gemini.rs`（MIT, Copyright (c) 2025 Jason Young）。
//! 与 cc-switch 的差异：cc-switch 做的是 **Anthropic ↔ Gemini**（它的主链路是 Anthropic 客户端），
//! myapi 内部统一 **chat**，所以这里做 **chat ↔ Gemini**。方言映射规则一致。
//!
//! 不抄的部分：cc-switch 的 Gemini shadow（影子历史，用于回放 thoughtSignature）——
//! 那需要跨请求的状态存储，myapi 不做（上一阶段已明确"不抄 Gemini shadow"）。

use serde_json::{json, Value};
use std::collections::HashMap;

// ==================== 请求：chat → Gemini ====================

/// OpenAI Chat 请求 → Gemini Native `generateContent` 请求。
///
/// 映射要点：
/// - `system` 消息 → `systemInstruction.parts[].text`
/// - `messages[]` → `contents[]`（assistant → role `model`）
/// - assistant 的 `tool_calls` → `functionCall` part
/// - tool 结果消息 → `functionResponse` part（需要工具名，从上文 tool_calls 反查）
/// - `tools[]` → `tools[].functionDeclarations[]`
/// - `tool_choice` → `toolConfig.functionCallingConfig.mode`
/// - 采样参数 → `generationConfig`
/// - `reasoning_effort` → `generationConfig.thinkingConfig.thinkingBudget`
pub fn chat_to_gemini(chat: &Value, model: &str) -> Result<Value, String> {
    let mut out = json!({ "model": model });

    // ---- systemInstruction ----
    let mut system_texts: Vec<String> = Vec::new();
    let messages = chat.get("messages").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    for msg in &messages {
        if msg.get("role").and_then(|v| v.as_str()) != Some("system") {
            continue;
        }
        if let Some(text) = msg.get("content").and_then(|v| v.as_str()) {
            if !text.is_empty() {
                system_texts.push(text.to_string());
            }
        }
    }
    if !system_texts.is_empty() {
        out["systemInstruction"] = json!({ "parts": [{ "text": system_texts.join("\n\n") }] });
    }

    // ---- contents ----
    // 工具名反查表：tool_call_id → 函数名（Gemini 的 functionResponse 只认名字，不认 id）
    let mut tool_name_by_id: HashMap<String, String> = HashMap::new();
    for msg in &messages {
        if let Some(calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
            for call in calls {
                let id = call.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let name = call
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !id.is_empty() && !name.is_empty() {
                    tool_name_by_id.insert(id.to_string(), name.to_string());
                }
            }
        }
    }

    let mut contents: Vec<Value> = Vec::new();
    for msg in &messages {
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        if role == "system" || role == "developer" {
            continue; // 已并入 systemInstruction
        }

        if role == "tool" {
            // tool 结果 → functionResponse
            let call_id = msg.get("tool_call_id").and_then(|v| v.as_str()).unwrap_or("");
            let name = tool_name_by_id
                .get(call_id)
                .cloned()
                .ok_or_else(|| format!("Gemini functionResponse 找不到 tool_call_id `{call_id}` 对应的函数名"))?;
            let response = tool_result_response(msg.get("content"));
            contents.push(json!({
                "role": "user",
                "parts": [{ "functionResponse": { "name": name, "response": response } }]
            }));
            continue;
        }

        let gemini_role = if role == "assistant" { "model" } else { "user" };
        let mut parts: Vec<Value> = Vec::new();

        // 文本内容
        match msg.get("content") {
            Some(Value::String(text)) if !text.is_empty() => {
                parts.push(json!({ "text": text }));
            }
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    match block.get("type").and_then(|v| v.as_str()) {
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                                if !text.is_empty() {
                                    parts.push(json!({ "text": text }));
                                }
                            }
                        }
                        Some("image_url") => {
                            if let Some(part) = chat_image_to_inline_data(block) {
                                parts.push(part);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        // 思考内容（chat 的 reasoning_content / reasoning）→ Gemini thought part
        if role == "assistant" {
            if let Some(thought) = crate::protocol::reasoning_text(msg) {
                if !thought.is_empty() {
                    parts.insert(0, json!({ "text": thought, "thought": true }));
                }
            }
        }

        // assistant 的工具调用 → functionCall
        if let Some(calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
            for call in calls {
                let name = call
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let args = call
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or_else(|| json!({}));
                let mut function_call = json!({ "name": name, "args": args });
                if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                    if !id.is_empty() {
                        function_call["id"] = json!(id);
                    }
                }
                parts.push(json!({ "functionCall": function_call }));
            }
        }

        if parts.is_empty() {
            parts.push(json!({ "text": "" }));
        }
        contents.push(json!({ "role": gemini_role, "parts": parts }));
    }
    out["contents"] = json!(contents);

    // ---- tools → functionDeclarations ----
    if let Some(tools) = chat.get("tools").and_then(|v| v.as_array()) {
        let mut declarations: Vec<Value> = Vec::new();
        for tool in tools {
            let Some(function) = tool.get("function") else { continue };
            let name = function.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                continue;
            }
            let mut declaration = json!({ "name": name });
            if let Some(desc) = function.get("description").and_then(|v| v.as_str()) {
                declaration["description"] = json!(desc);
            }
            if let Some(params) = function.get("parameters") {
                declaration["parameters"] = gemini_schema(params);
            }
            declarations.push(declaration);
        }
        if !declarations.is_empty() {
            out["tools"] = json!([{ "functionDeclarations": declarations }]);
        }
    }

    // ---- tool_choice → toolConfig ----
    if let Some(choice) = chat.get("tool_choice") {
        let config = match choice {
            Value::String(s) => match s.as_str() {
                "auto" => Some(json!({ "mode": "AUTO" })),
                "none" => Some(json!({ "mode": "NONE" })),
                "required" => Some(json!({ "mode": "ANY" })),
                _ => None,
            },
            Value::Object(obj) => match obj.get("type").and_then(|v| v.as_str()) {
                Some("auto") => Some(json!({ "mode": "AUTO" })),
                Some("none") => Some(json!({ "mode": "NONE" })),
                Some("any") | Some("required") => Some(json!({ "mode": "ANY" })),
                Some("function") => {
                    let name = obj
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if name.is_empty() {
                        None
                    } else {
                        Some(json!({ "mode": "ANY", "allowedFunctionNames": [name] }))
                    }
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(config) = config {
            out["toolConfig"] = json!({ "functionCallingConfig": config });
        }
    }

    // ---- generationConfig ----
    let mut generation_config = serde_json::Map::new();
    for (src, dst) in [
        ("max_tokens", "maxOutputTokens"),
        ("max_completion_tokens", "maxOutputTokens"),
        ("temperature", "temperature"),
        ("top_p", "topP"),
    ] {
        if let Some(v) = chat.get(src) {
            generation_config.insert(dst.to_string(), v.clone());
        }
    }
    if let Some(stop) = chat.get("stop").or_else(|| chat.get("stop_sequences")) {
        generation_config.insert("stopSequences".to_string(), stop.clone());
    }
    // 思考预算：reasoning_effort 档位 → thinkingBudget（学 cc-switch 的 effort 档位思路）
    if let Some(budget) = gemini_thinking_budget(chat) {
        generation_config.insert(
            "thinkingConfig".to_string(),
            json!({ "thinkingBudget": budget, "includeThoughts": true }),
        );
    }
    if !generation_config.is_empty() {
        out["generationConfig"] = Value::Object(generation_config);
    }

    if let Some(stream) = chat.get("stream") {
        out["stream"] = json!(stream);
    }

    Ok(out)
}

/// Gemini 不接受 JSON Schema 里的部分关键字（$schema / additionalProperties 等），
/// 直接透传会 400。裁掉这些非必需关键字，保留结构约束本身。
fn gemini_schema(schema: &Value) -> Value {
    fn strip(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    // Gemini 不认这些 JSON Schema 关键字
                    if matches!(k.as_str(), "$schema" | "additionalProperties" | "$id" | "$defs" | "definitions") {
                        continue;
                    }
                    out.insert(k.clone(), strip(v));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    strip(schema)
}

/// chat 图片块 → Gemini `inlineData`（只支持 base64 data URL；远程 URL Gemini 不认）
fn chat_image_to_inline_data(block: &Value) -> Option<Value> {
    let url = block.get("image_url").and_then(|v| v.get("url")).and_then(|v| v.as_str())?;
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mime = meta.strip_prefix("base64").map(|_| meta.split(';').next().unwrap_or("image/png"))?;
    let mime = if mime.is_empty() { "image/png" } else { mime };
    Some(json!({ "inlineData": { "mimeType": mime, "data": data } }))
}

/// tool 结果内容 → Gemini functionResponse.response（必须是 object）
fn tool_result_response(content: Option<&Value>) -> Value {
    match content {
        Some(Value::String(text)) => json!({ "content": text }),
        Some(Value::Array(blocks)) => {
            let text = blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n");
            json!({ "content": text })
        }
        Some(other) => json!({ "content": other.to_string() }),
        None => json!({ "content": "" }),
    }
}

/// reasoning_effort / reasoning.budget_tokens → Gemini thinkingBudget
fn gemini_thinking_budget(chat: &Value) -> Option<i64> {
    if let Some(budget) = chat
        .get("reasoning")
        .and_then(|v| v.get("budget_tokens"))
        .and_then(|v| v.as_i64())
    {
        return Some(budget);
    }
    let effort = chat
        .get("reasoning_effort")
        .and_then(|v| v.as_str())
        .or_else(|| {
            chat.get("reasoning")
                .and_then(|v| v.get("effort"))
                .and_then(|v| v.as_str())
        })?;
    // 档位映射（与项目内其它协议档位保持同一量级）
    let budget = match effort {
        "none" => 0,
        "minimal" => 512,
        "low" => 2_048,
        "medium" => 8_192,
        "high" => 24_576,
        "xhigh" => 32_768,
        _ => return None,
    };
    Some(budget)
}

// ==================== 响应：Gemini → chat ====================

/// Gemini Native 响应 → OpenAI Chat 响应。
pub fn gemini_to_chat(gemini: &Value, model: &str) -> Result<Value, String> {
    // 安全拦截：Gemini 有时直接返回 blockReason 而没有 candidates
    if let Some(block_reason) = gemini
        .get("promptFeedback")
        .and_then(|v| v.get("blockReason"))
        .and_then(|v| v.as_str())
    {
        let text = format!("Request blocked by Gemini safety filters: {block_reason}");
        return Ok(json!({
            "id": gemini.get("responseId").and_then(|v| v.as_str()).unwrap_or(""),
            "object": "chat.completion",
            "created": crate::protocol::now_secs(),
            "model": model,
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": text },
                "finish_reason": "content_filter"
            }],
            "usage": gemini_usage_to_chat(gemini.get("usageMetadata")),
        }));
    }

    let candidate = gemini
        .get("candidates")
        .and_then(|v| v.as_array())
        .and_then(|v| v.first())
        .ok_or_else(|| "Gemini 响应里没有 candidates".to_string())?;

    let parts = candidate
        .get("content")
        .and_then(|v| v.get("parts"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut content_text = String::new();
    let mut reasoning_text = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();

    for part in &parts {
        // 思考 part：{text, thought: true}
        if part.get("thought").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                reasoning_text.push_str(text);
            }
            continue;
        }
        if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
            content_text.push_str(text);
            continue;
        }
        if let Some(call) = part.get("functionCall") {
            let name = call.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                continue;
            }
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("call_{}", tool_calls.len()));
            tool_calls.push(json!({
                "id": id,
                "type": "function",
                "function": { "name": name, "arguments": serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string()) }
            }));
        }
    }

    let mut message = json!({ "role": "assistant", "content": content_text });
    if !reasoning_text.is_empty() {
        message["reasoning_content"] = json!(reasoning_text);
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = json!(tool_calls);
    }

    let has_tool_use = !message
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .map(|v| v.is_empty())
        .unwrap_or(true);
    let finish_reason = gemini_finish_reason(
        candidate.get("finishReason").and_then(|v| v.as_str()),
        has_tool_use,
    );

    Ok(json!({
        "id": gemini.get("responseId").and_then(|v| v.as_str()).unwrap_or(""),
        "object": "chat.completion",
        "created": crate::protocol::now_secs(),
        "model": gemini.get("modelVersion").and_then(|v| v.as_str()).unwrap_or(model),
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason
        }],
        "usage": gemini_usage_to_chat(gemini.get("usageMetadata")),
    }))
}

/// Gemini `finishReason` → OpenAI `finish_reason`
pub fn gemini_finish_reason(reason: Option<&str>, has_tool_use: bool) -> &'static str {
    match reason {
        Some("MAX_TOKENS") => "length",
        Some("STOP") | Some("FINISH_REASON_UNSPECIFIED") | None => {
            if has_tool_use {
                "tool_calls"
            } else {
                "stop"
            }
        }
        Some("SAFETY") | Some("RECITATION") | Some("SPII") | Some("BLOCKLIST")
        | Some("PROHIBITED_CONTENT") => "content_filter",
        Some("MALFORMED_FUNCTION_CALL") => "tool_calls",
        Some(_) => "stop",
    }
}

/// Gemini `usageMetadata` → OpenAI `usage`
///
/// 注意：Gemini 的 `promptTokenCount` **含**缓存命中（`cachedContentTokenCount`），
/// 与 OpenAI 的 `prompt_tokens`（也含缓存）语义一致，所以直接映射，不做扣减。
/// `totalTokenCount` 含 thoughts token，故 completion = total - prompt。
pub fn gemini_usage_to_chat(usage: Option<&Value>) -> Value {
    let Some(usage) = usage else {
        return json!({
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "total_tokens": 0
        });
    };
    let prompt_tokens = usage
        .get("promptTokenCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let total_tokens = usage
        .get("totalTokenCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cached_tokens = usage
        .get("cachedContentTokenCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let completion_tokens = total_tokens.saturating_sub(prompt_tokens);
    let mut out = json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": total_tokens
    });
    if cached_tokens > 0 {
        out["prompt_tokens_details"] = json!({ "cached_tokens": cached_tokens });
    }
    out
}

// ==================== URL ====================

/// Gemini 端点路径（相对 base_url）。
///
/// base_url 约定（学 cc-switch）：`https://generativelanguage.googleapis.com/v1beta`
/// —— base_url 自带版本段，endpoint 只给相对部分。
pub fn gemini_endpoint(model: &str, stream: bool) -> String {
    if stream {
        format!("/models/{}:streamGenerateContent?alt=sse", model)
    } else {
        format!("/models/{}:generateContent", model)
    }
}

/// 拼 Gemini 完整 URL，并去掉重复的版本段。
///
/// base_url 已含 `/v1beta` 而 endpoint 又带 `/v1beta` 时只保留一份
/// （学 cc-switch `GeminiAdapter::build_url` 的去重逻辑）。
pub fn build_gemini_url(base: &str, endpoint: &str) -> String {
    let base = base.trim_end_matches('/');
    let endpoint = endpoint.trim_start_matches('/');
    for version in ["/v1beta", "/v1"] {
        let version_trimmed = version.trim_start_matches('/');
        if base.ends_with(version) && endpoint.starts_with(version_trimmed) {
            // 余下部分自带前导 `/`，直接拼接避免双斜杠
            return format!("{}{}", base, &endpoint[version_trimmed.len()..]);
        }
    }
    format!("{}/{}", base, endpoint)
}
