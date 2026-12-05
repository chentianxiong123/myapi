//! reasoning（精确拆分）
use super::*;

/// 上游把思维链放在哪个字段，各家方言不同：
/// - `reasoning_content`：DeepSeek 系 / agnes（事实标准）
/// - `reasoning`：sensenova 等国产模型
/// - `thinking`：少数上游直接用这个名字
///
/// 读取时按顺序认全部方言（第一个非空即用）。
pub(crate) fn reasoning_text(msg: &Value) -> Option<&str> {
    for k in ["reasoning_content", "reasoning", "thinking"] {
        if let Some(s) = msg.get(k).and_then(|v| v.as_str()) {
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// **思维链字段归一化**：把上游方言统一成 `reasoning_content`（事实标准）。
///
/// 为什么必须做：sensenova 返回 `reasoning`，而下游只认 `reasoning_content`，
/// 不归一化就会**静默丢掉整条思维链**（不报错，所以很难发现）。
/// 而且链内候选方言不同会让下游看到的响应结构随路由漂移——违背“链是契约”。
///
/// 处理范围（只动明确是思维链的位置，避免误伤其它同名字段）：
/// - `choices[*].message.reasoning`
/// - `choices[*].delta.reasoning`
/// - 顶层 `message.reasoning`
///
/// 规则：目标字段已存在则不动（上游原生就是标准方言时保持原样）；否则把值搬过去。
pub(crate) fn normalize_reasoning_fields(v: &mut Value) -> bool {
    let mut changed = false;
    // 顶层 message
    if let Some(msg) = v.get_mut("message").and_then(|m| m.as_object_mut()) {
        changed |= move_reasoning(msg);
    }
    // choices[*].message / choices[*].delta
    if let Some(choices) = v.get_mut("choices").and_then(|c| c.as_array_mut()) {
        for choice in choices.iter_mut() {
            for key in ["message", "delta"] {
                if let Some(obj) = choice.get_mut(key).and_then(|m| m.as_object_mut()) {
                    changed |= move_reasoning(obj);
                }
            }
        }
    }
    changed
}

/// 把 obj 里的 `reasoning` 搬到 `reasoning_content`（已有则不动）
fn move_reasoning(obj: &mut serde_json::Map<String, Value>) -> bool {
    let has_target = obj
        .get("reasoning_content")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if has_target {
        return false;
    }
    let Some(val) = obj.get("reasoning").cloned() else { return false };
    let empty = val.as_str().map(|s| s.is_empty()).unwrap_or(true);
    if empty {
        return false;
    }
    obj.insert("reasoning_content".to_string(), val);
    true
}

pub(crate) fn resolve_reasoning_effort(body: &Value) -> Option<&'static str> {
    // 学 cc-switch resolve_reasoning_effort：模型感知的精细映射。
    let model = body.get("model").and_then(|m| m.as_str()).unwrap_or_default();
    resolve_requested_reasoning_effort(body, model)
        .map(|effort| clamp_reasoning_effort_for_model(model, effort))
}

/// 优先级：
/// 1. 显式 `output_config.effort`（low/medium/high/xhigh/max；max 仅模型支持保留，否则回退 xhigh；thinking off 时 floor 到 low）
/// 2. `thinking.type` + `budget_tokens`（adaptive→xhigh；enabled+<4000→low/<16000→medium/其余→high；无 budget→high；disabled/缺→None）
pub(crate) fn resolve_requested_reasoning_effort(body: &Value, model: &str) -> Option<&'static str> {
    if let Some(effort) = body.pointer("/output_config/effort").and_then(|v| v.as_str()) {
        let mapped = match effort {
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "xhigh" => Some("xhigh"),
            "max" if supports_max_reasoning_effort(model) => Some("max"),
            "max" => Some("xhigh"),
            _ => None, // 未知值不注入
        };
        // 学 cc-switch make_default_adaptive_thinking_explicit：Claude 5.x 省略 thinking = adaptive 默认（不算 off）；
        // 否则省略或显式 disabled 都视为 off → effort floor 到 low。
        let thinking_omitted = body.get("thinking").is_none_or(|t| t.is_null());
        let thinking_off = if thinking_omitted {
            !adaptive_thinking_is_default(model)
        } else {
            matches!(
                body.pointer("/thinking/type").and_then(|t| t.as_str()),
                Some("disabled")
            )
        };
        return if thinking_off {
            mapped.map(|_| "low")
        } else {
            mapped
        };
    }
    let thinking = body.get("thinking")?;
    match thinking.get("type").and_then(|t| t.as_str()) {
        Some("adaptive") => Some("xhigh"),
        Some("enabled") => {
            let budget = thinking.get("budget_tokens").and_then(|b| b.as_u64());
            match budget {
                Some(b) if b < 4_000 => Some("low"),
                Some(b) if b < 16_000 => Some("medium"),
                Some(_) => Some("high"),
                None => Some("high"), // enabled 无 budget — 假设强推理
            }
        }
        _ => None, // disabled 或缺失
    }
}

/// Claude 5.x 系模型省略 thinking 时默认 adaptive（学 cc-switch adaptive_thinking_is_default）
pub(crate) fn adaptive_thinking_is_default(model: &str) -> bool {
    let n = model.to_ascii_lowercase();
    ["fable-5", "mythos-5", "mythos-preview", "opus-5", "sonnet-5"]
        .iter()
        .any(|needle| n.contains(needle))
}

/// 模型是否支持独立的 max 推理档（学 cc-switch supports_max_reasoning_effort）
pub(crate) fn supports_max_reasoning_effort(model: &str) -> bool {
    let n = model.to_ascii_lowercase();
    matches!(n.as_str(), "gpt-5.6" | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-5.6-luna")
        || matches!(n.as_str(), "gpt-6-astra" | "gpt-6-sol" | "gpt-6-luna")
}

/// 模型感知钳制（学 cc-switch clamp_reasoning_effort_for_model）
pub(crate) fn clamp_reasoning_effort_for_model(model: &str, effort: &'static str) -> &'static str {
    let n = model.to_ascii_lowercase();
    if n == "gpt-5-pro" || n.starts_with("gpt-5-pro-") {
        return "high";
    }
    let is_gpt_pro = n.starts_with("gpt-") && (n.ends_with("-pro") || n.contains("-pro-"));
    if is_gpt_pro && effort == "low" {
        return "medium";
    }
    effort
}