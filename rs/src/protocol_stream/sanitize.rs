//! sanitize（工具身份整流器）
//!
//! 目标：把上游偶发下发的**残缺 tool_call** 在转发前修好，让坏数据永远进不了客户端历史。
//!
//! 修两类：
//! 1. **空身份** —— `id` / `name` 为空串（OpenAI 兼容网关常见，见 dsh #14728 / #4704 / #10732）
//! 2. **截断 JSON** —— tool_call arguments 被 max_tokens 截断，缺闭合括号
//!
//! 设计约束：
//! - **纯函数、无状态**：同样输入永远同样输出，零误杀（与循环检测不同）
//! - **只在 finalize 时修**：流式 delta 逐个流过，累积到 block 结束才判定
//! - **修不了就拒**：`on_unrepairable: reject` 时整包失败，绝不转发垃圾
//!
//! 挂链方式：实现 `SseTransformer`，由 `forward.rs` 按配置可选包装。

use crate::gateway::OnUnrepairable;
use crate::gateway::SanitizeConfig;
use std::sync::atomic::{AtomicU64, Ordering};

/// 没有上游 response id 时的合成序号，避免跨请求生成相同 tool call id。
static SANITIZED_CALL_SEQ: AtomicU64 = AtomicU64::new(1);

/// 整流结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizeOutcome {
    /// 原样通过（无需修，或修好了）。
    Pass,
    /// 修好了，输出替换后的 data 行。
    Repaired(String),
    /// 修不了，且配置为 reject。
    Reject(String),
}

/// 判断字符串是否为「空身份」：None / 空串 / 纯空白。
fn blank(v: Option<&serde_json::Value>) -> bool {
    match v {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(s)) => s.trim().is_empty(),
        _ => false,
    }
}

/// 是否已经有非空身份。
fn nonblank(v: Option<&serde_json::Value>) -> bool {
    matches!(v, Some(serde_json::Value::String(s)) if !s.trim().is_empty())
}

/// 是否显式下发了空串身份（区别于后续 delta 里干脆不带 id/name）。
fn explicitly_blank(v: Option<&serde_json::Value>) -> bool {
    matches!(v, Some(serde_json::Value::String(s)) if s.trim().is_empty())
}

/// arguments 是否已经是完整 JSON（只有完整参数才能用来推断工具名）。
fn complete_arguments(block: &serde_json::Value) -> bool {
    block
        .get("arguments")
        .and_then(|v| v.as_str())
        .is_some_and(|s| serde_json::from_str::<serde_json::Value>(s).is_ok())
}

/// 从 arguments 的 JSON 对象里推断工具名（仅用于 name 完全缺失时）。
///
/// 只认**强信号**：单一必填字段且该字段是字符串/数字。
/// 不做模糊猜测——猜错比不猜更糟（会让模型调错工具）。
fn infer_tool_name(args: &serde_json::Value) -> Option<&'static str> {
    let obj = args.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    let (k, v) = obj.iter().next()?;
    if !matches!(v, serde_json::Value::String(_) | serde_json::Value::Number(_)) {
        return None;
    }
    match k.as_str() {
        "command" => Some("bash"),
        "file_path" => Some("read"),
        "pattern" => Some("glob"),
        _ => None,
    }
}

/// 尝试闭合被截断的 JSON：补齐未闭合的字符串 / 数组 / 对象。
///
/// 保守实现：只处理「截断」这一种情形（缺右括号），
/// 不修非法 token（那是另一类问题，交给 jsonrepair 层）。
fn close_truncated_json(s: &str) -> Option<String> {
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    for c in s.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.pop() != Some(c) {
                    return None; // 结构本身就不匹配，不是单纯截断
                }
            }
            _ => {}
        }
    }
    if !in_str && stack.is_empty() {
        return None; // 本来就是合法 JSON，无需修
    }
    let mut out = s.to_string();
    if in_str {
        out.push('"');
    }
    while let Some(want) = stack.pop() {
        out.push(want);
    }
    serde_json::from_str::<serde_json::Value>(&out).ok()?;
    Some(out)
}

/// 整流一个 tool_call 块。
///
/// 返回 `(新块, 是否改动, 是否可修)`。
fn repair_block(
    block: &serde_json::Value,
    cfg: &SanitizeConfig,
    response_id: &str,
    index: usize,
) -> (serde_json::Value, bool, bool) {
    let mut b = block.clone();
    let mut changed = false;
    let had_name = nonblank(b.get("name"));
    let args_complete = complete_arguments(&b);

    // 1) 空 id → 合成稳定 id。
    //    只在「能确认是 tool_call 首块」时修：已有 name，或 arguments 已完整。
    //    后续 arguments delta 通常 id/name 都缺失，不能每片都补，否则会破坏流式协议。
    if cfg.repair_tool_identity && blank(b.get("id")) && (explicitly_blank(b.get("id")) || had_name || args_complete) {
        let synth = if response_id.is_empty() {
            format!("call_sanitized_{}_{index}", SANITIZED_CALL_SEQ.fetch_add(1, Ordering::Relaxed))
        } else {
            format!("{response_id}-{index}")
        };
        b["id"] = serde_json::Value::String(synth);
        changed = true;
    }

    // 2) 空 name → 仅从**完整** arguments 推断。
    //    参数片段无法判断工具名，保持原样让后续 delta 继续；完整但歧义时才拒绝。
    if cfg.repair_tool_identity && blank(b.get("name")) && args_complete {
        let inferred = b
            .get("arguments")
            .and_then(|a| serde_json::from_str::<serde_json::Value>(a.as_str().unwrap_or("")).ok())
            .as_ref()
            .and_then(|a| infer_tool_name(a));
        match inferred {
            Some(n) => {
                b["name"] = serde_json::Value::String(n.to_string());
                changed = true;
            }
            None => return (b, changed, false), // name 拿不到 → 不可修
        }
    }

    // 3) 截断 arguments → 闭合
    if cfg.repair_truncated_json {
        if let Some(a) = b.get("arguments").and_then(|v| v.as_str()) {
            if serde_json::from_str::<serde_json::Value>(a).is_err() {
                if let Some(fixed) = close_truncated_json(a) {
                    b["arguments"] = serde_json::Value::String(fixed);
                    changed = true;
                }
            }
        }
    }

    (b, changed, true)
}

/// 整流一条 `data:` 行。
///
/// 非 tool_call 的 data 原样返回 `Pass`。
#[cfg(test)]
pub fn sanitize_data(data: &str, cfg: &SanitizeConfig, response_id: &str) -> SanitizeOutcome {
    let mut response_id = response_id.to_string();
    sanitize_data_with_id(data, cfg, &mut response_id)
}

/// 与 [`sanitize_data`] 相同，但把上游 response id 记回调用方，供后续 delta 合成稳定 id。
pub(crate) fn sanitize_data_with_id(
    data: &str,
    cfg: &SanitizeConfig,
    response_id: &mut String,
) -> SanitizeOutcome {
    // 兼容两种入参：已剥离的 data 本体，或完整 "data: {...}" 行。
    let body = data.trim();
    let body = body.strip_prefix("data:").map(str::trim).unwrap_or(body);
    if body.is_empty() || body == "[DONE]" {
        return SanitizeOutcome::Pass;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(body) else {
        return SanitizeOutcome::Pass; // 非 JSON 行不碰
    };

    // 先记住上游 response id；后面同一响应的 tool_call delta 用它合成稳定 id。
    if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
        if !id.is_empty() {
            *response_id = id.to_string();
        }
    }

    // 只处理 chat 格式的 choices[].delta.tool_calls[]
    let Some(choices) = v.get_mut("choices").and_then(|c| c.as_array_mut()) else {
        return SanitizeOutcome::Pass;
    };
    // 先收集 (choice_idx, call_idx, 新块)，避免同时可变借用 choices 与 delta。
    let mut repairs: Vec<(usize, usize, serde_json::Value)> = Vec::new();
    let mut unrepairable = false;

    for (ci, choice) in choices.iter().enumerate() {
        let Some(calls) = choice.get("delta").and_then(|d| d.get("tool_calls")).and_then(|c| c.as_array()) else {
            continue;
        };
        for (i, call) in calls.iter().enumerate() {
            let call_index = call.get("index").and_then(|x| x.as_u64()).unwrap_or(i as u64) as usize;
            let (nb, changed, ok) = repair_block(call, cfg, response_id, call_index);
            if !ok {
                unrepairable = true;
                continue;
            }
            if changed {
                repairs.push((ci, i, nb));
            }
        }
    }

    if unrepairable && cfg.on_unrepairable == OnUnrepairable::Reject {
        return SanitizeOutcome::Reject("tool_call 身份残缺且无法整流".to_string());
    }
    if repairs.is_empty() {
        return SanitizeOutcome::Pass;
    }
    for (ci, i, nb) in repairs {
        if let Some(call) = choices[ci]
            .get_mut("delta")
            .and_then(|d| d.get_mut("tool_calls"))
            .and_then(|c| c.as_array_mut())
            .and_then(|a| a.get_mut(i))
        {
            *call = nb;
        }
    }
    SanitizeOutcome::Repaired(format!("data: {}\n\n", serde_json::to_string(&v).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SanitizeConfig {
        SanitizeConfig {
            enabled: true,
            repair_tool_identity: true,
            repair_truncated_json: true,
            on_unrepairable: OnUnrepairable::Reject,
        }
    }

    fn line(d: &str) -> String {
        format!("data: {}\n\n", d)
    }

    #[test]
    fn empty_id_and_name_are_repaired() {
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"","name":"","arguments":"{\"command\":\"ls\"}"}]}}]}"#);
        match sanitize_data(&raw, &cfg(), "resp-1") {
            SanitizeOutcome::Repaired(out) => {
                assert!(out.contains("resp-1-0"), "id 应合成: {out}");
                assert!(out.contains("\"bash\""), "name 应推断为 bash: {out}");
            }
            other => panic!("期望 Repaired，实际 {other:?}"),
        }
    }

    #[test]
    fn missing_name_with_ambiguous_args_is_unrepairable() {
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","arguments":"{\"a\":1,\"b\":2}"}]}}]}"#);
        assert!(matches!(sanitize_data(&raw, &cfg(), "r"), SanitizeOutcome::Reject(_)));
    }

    #[test]
    fn truncated_arguments_are_closed() {
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","name":"bash","arguments":"{\"command\":\"ls\""}]}}]}"#);
        match sanitize_data(&raw, &cfg(), "r") {
            SanitizeOutcome::Repaired(out) => assert!(out.contains(r#"{\"command\":\"ls\"}"#), "应闭合: {out}"),
            other => panic!("期望 Repaired，实际 {other:?}"),
        }
    }

    #[test]
    fn valid_call_passes_through() {
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","name":"bash","arguments":"{}"}]}}]}"#);
        assert_eq!(sanitize_data(&raw, &cfg(), "r"), SanitizeOutcome::Pass);
    }

    #[test]
    fn non_tool_data_passes_through() {
        let raw = line(r#"{"choices":[{"delta":{"content":"hi"}}]}"#);
        assert_eq!(sanitize_data(&raw, &cfg(), "r"), SanitizeOutcome::Pass);
    }

    #[test]
    fn passthrough_mode_does_not_reject() {
        let c = SanitizeConfig { on_unrepairable: OnUnrepairable::Passthrough, ..cfg() };
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","arguments":"{\"a\":1,\"b\":2}"}]}}]}"#);
        assert_eq!(sanitize_data(&raw, &c, "r"), SanitizeOutcome::Pass);
    }

    #[test]
    fn disabled_repairs_leave_bad_data_untouched() {
        let c = SanitizeConfig { repair_tool_identity: false, repair_truncated_json: false, ..cfg() };
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"","name":"","arguments":"{}"}]}}]}"#);
        assert_eq!(sanitize_data(&raw, &c, "r"), SanitizeOutcome::Pass);
    }

    #[test]
    fn streaming_argument_delta_without_identity_is_left_alone() {
        // 正常 OpenAI 流：首个 delta 之后，arguments 分片通常不再携带 id/name。
        // 整流器不能把后续分片误判成「身份缺失」并拒绝整条流。
        let raw = line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"arguments":"{\"command\":"}]}}]}"#);
        assert_eq!(sanitize_data(&raw, &cfg(), "r"), SanitizeOutcome::Pass);
    }

    #[test]
    fn response_id_is_captured_for_stable_synthetic_ids() {
        let mut response_id = String::new();
        let first = r#"{"id":"resp-42","choices":[{"delta":{"tool_calls":[{"index":0,"id":"","name":"","arguments":"{\"command\":\"ls\"}"}]}}]}"#;
        assert!(matches!(sanitize_data_with_id(first, &cfg(), &mut response_id), SanitizeOutcome::Repaired(_)));
        assert_eq!(response_id, "resp-42");
        let second = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"","arguments":"}"}]}}]}"#;
        match sanitize_data_with_id(second, &cfg(), &mut response_id) {
            SanitizeOutcome::Repaired(out) => assert!(out.contains("resp-42-0")),
            other => panic!("期望 Repaired，实际 {other:?}"),
        }
    }

    #[test]
    fn close_truncated_handles_nested() {
        assert_eq!(
            close_truncated_json(r#"{"a":{"b":[1,2"#),
            Some(r#"{"a":{"b":[1,2]}}"#.to_string())
        );
    }

    #[test]
    fn close_truncated_rejects_mismatched() {
        assert_eq!(close_truncated_json(r#"{"a":1]"#), None);
    }
}