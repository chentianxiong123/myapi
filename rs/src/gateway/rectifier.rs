//! rectifier（从 gateway.rs 精确拆分）
//!
//! 请求侧整流器（学 cc-switch）：上游因"参数不兼容"报错时，按错误特征改写请求，
//! 同一通道重试——让下游无感。与"硬能力过滤（缺能力直接 409）"相反：
//! 先发、错了自动修、再重试，失败对下游不可见。
//!
//! 整流器按顺序尝试，命中且确实改了 body 才重试；一轮最多重试 N 次（防死循环）。

use super::*;

/// 整流动作（决定怎么改请求）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RectifyAction {
    /// 输出超上限：把 max_tokens / max_completion_tokens 压到上限
    /// （前置 clamp 已覆盖大值；这里处理上游仍报超限的情况，按报错里的上限压）
    MaxTokens { limit: i64 },
    /// thinking 参数不兼容：移除 thinking / reasoning / reasoning_effort 字段
    DropThinking,
    /// 识图不兼容：把 image_url 块换成 `[Unsupported Image]` 文本
    DropImages,
    /// thinking 签名无效：移除 assistant 消息里带 signature 的 thinking 块
    DropSignatures,
    /// Responses 密文不认：移除 reasoning 条目 / encrypted_content
    DropEncrypted,
}

impl RectifyAction {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            RectifyAction::MaxTokens { .. } => "max_tokens 超限降级",
            RectifyAction::DropThinking => "思考参数降级",
            RectifyAction::DropImages => "识图降级",
            RectifyAction::DropSignatures => "思考签名清理",
            RectifyAction::DropEncrypted => "密文清理",
        }
    }
}

/// 从上游错误响应识别整流动作（body 为响应体，status 为状态码）。
/// 关键词取自 cc-switch 实测（thinking 签名 / budget / 图片 / 密文 / 输出上限）。
pub(crate) fn detect(status: u16, body: &[u8]) -> Option<RectifyAction> {
    if !(400..=499).contains(&status) {
        return None;
    }
    let s = String::from_utf8_lossy(body).to_ascii_lowercase();

    // 输出超上限：max_tokens exceeds the limit of N / should be in [.., N]
    if (s.contains("max_tokens") || s.contains("maxtokens") || s.contains("max completion tokens"))
        && (s.contains("exceeds") || s.contains("invalid") || s.contains("should be in"))
    {
        if let Some(n) = extract_limit(&s) {
            return Some(RectifyAction::MaxTokens { limit: n });
        }
    }
    // thinking budget 约束：budget_tokens + thinking
    if s.contains("budget_tokens") && s.contains("thinking") {
        return Some(RectifyAction::DropThinking);
    }
    // thinking 签名无效
    if s.contains("signature") && s.contains("thinking") && (s.contains("invalid") || s.contains("not valid")) {
        return Some(RectifyAction::DropSignatures);
    }
    // 密文不认（Responses encrypted_content / thought signature）
    if s.contains("encrypted_content") || s.contains("thought signature") || s.contains("compaction") {
        return Some(RectifyAction::DropEncrypted);
    }
    // 图片不支持
    if (s.contains("image") || s.contains("vision") || s.contains("multimodal"))
        && (s.contains("unsupported") || s.contains("not support") || s.contains("does not support"))
    {
        return Some(RectifyAction::DropImages);
    }
    // 通用思考参数拒绝
    if s.contains("reasoning_effort") || s.contains("thinking") || s.contains("reasoning") {
        return Some(RectifyAction::DropThinking);
    }
    None
}

/// 从错误文本里抠出 "limit of 65536" / "in [1, 65536]" 的上限值
fn extract_limit(s: &str) -> Option<i64> {
    // 优先：区间表示 "in [1, 65536]" / "[1,65536]" → 取右端最大值
    if let Some(i) = s.find('[') {
        let tail = &s[i + 1..];
        if let Some(comma) = tail.find(',') {
            let right: String = tail[comma + 1..].chars().skip_while(|c| c.is_whitespace() || *c == ',')
                .take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = right.parse::<i64>() {
                if n > 0 { return Some(n); }
            }
        }
    }
    for pat in ["limit of ", "limit is ", "max "] {
        if let Some(i) = s.find(pat) {
            let tail = &s[i + pat.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<i64>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

/// 应用整流动作到请求体。返回是否真的改了（没改就不该重试）。
pub(crate) fn apply(payload: &mut serde_json::Value, action: &RectifyAction) -> bool {
    let mut changed = false;
    match action {
        RectifyAction::MaxTokens { limit } => {
            if let Some(obj) = payload.as_object_mut() {
                for k in ["max_tokens", "max_completion_tokens"] {
                    if obj.get(k).and_then(|v| v.as_i64()).is_some_and(|v| v > *limit) {
                        obj.insert(k.to_string(), serde_json::Value::Number((*limit).into()));
                        changed = true;
                    }
                }
            }
        }
        RectifyAction::DropThinking => {
            if let Some(obj) = payload.as_object_mut() {
                for k in ["thinking", "reasoning", "reasoning_effort"] {
                    if obj.remove(k).is_some() { changed = true; }
                }
            }
        }
        RectifyAction::DropImages => {
            if let Some(msgs) = payload.get_mut("messages").and_then(|v| v.as_array_mut()) {
                for msg in msgs.iter_mut() {
                    if let Some(content) = msg.get_mut("content").and_then(|v| v.as_array_mut()) {
                        for part in content.iter_mut() {
                            if part.get("type").and_then(|v| v.as_str()) == Some("image_url") {
                                *part = serde_json::json!({"type": "text", "text": "[Unsupported Image]"});
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        RectifyAction::DropSignatures => {
            if let Some(msgs) = payload.get_mut("messages").and_then(|v| v.as_array_mut()) {
                for msg in msgs.iter_mut() {
                    if let Some(content) = msg.get_mut("content").and_then(|v| v.as_array_mut()) {
                        content.retain(|p| {
                            p.get("type").and_then(|v| v.as_str()) != Some("thinking")
                                || p.get("signature").is_none()
                        });
                    }
                    if let Some(rc) = msg.get_mut("reasoning_content") {
                        if !rc.is_null() { *rc = serde_json::Value::Null; changed = true; }
                    }
                }
            }
        }
        RectifyAction::DropEncrypted => {
            if let Some(arr) = payload.get_mut("input").and_then(|v| v.as_array_mut()) {
                arr.retain(|item| {
                    item.get("type").and_then(|v| v.as_str()) != Some("reasoning")
                        && item.get("encrypted_content").is_none()
                });
                changed = true;
            }
            if let Some(obj) = payload.as_object_mut() {
                if obj.remove("reasoning").is_some() { changed = true; }
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_max_tokens_exceeds() {
        let body = br#"{"error":{"message":"max_tokens exceeds the limit of 65536"}}"#;
        assert_eq!(detect(400, body), Some(RectifyAction::MaxTokens { limit: 65536 }));
    }

    #[test]
    fn detect_invalid_range() {
        let body = br#"{"error":{"message":"field MaxTokens invalid, should be in [1, 65536]"}}"#;
        assert_eq!(detect(400, body), Some(RectifyAction::MaxTokens { limit: 65536 }));
    }

    #[test]
    fn detect_thinking_signature() {
        let body = br#"{"error":{"message":"Invalid 'signature' in 'thinking' block"}}"#;
        assert_eq!(detect(400, body), Some(RectifyAction::DropSignatures));
    }

    #[test]
    fn detect_unsupported_image() {
        let body = br#"{"error":{"message":"image input not supported by this model"}}"#;
        assert_eq!(detect(400, body), Some(RectifyAction::DropImages));
    }

    #[test]
    fn no_rectify_on_500_or_unknown() {
        assert_eq!(detect(500, br#"{"error":{"message":"max_tokens exceeds"}}"#), None);
        assert_eq!(detect(400, br#"{"error":{"message":"invalid api key"}}"#), None);
    }

    #[test]
    fn apply_max_tokens_and_thinking() {
        let mut p = serde_json::json!({"max_tokens": 128000, "max_completion_tokens": 99999, "reasoning_effort": "high"});
        assert!(apply(&mut p, &RectifyAction::MaxTokens { limit: 65536 }));
        assert_eq!(p["max_tokens"], 65536);
        assert_eq!(p["max_completion_tokens"], 65536);
        assert!(apply(&mut p, &RectifyAction::DropThinking));
        assert!(p.get("reasoning_effort").is_none());
    }

    #[test]
    fn apply_drops_images() {
        let mut p = serde_json::json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "hi"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,xxx"}}
        ]}]});
        assert!(apply(&mut p, &RectifyAction::DropImages));
        let c = p["messages"][0]["content"].as_array().unwrap();
        assert_eq!(c[1]["type"], "text");
        assert_eq!(c[1]["text"], "[Unsupported Image]");
    }
}
