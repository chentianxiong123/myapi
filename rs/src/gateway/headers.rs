//! 上游请求头管道：认证 + 标准 + 固定改写 + 透传（特殊层）。
//!
//! 理论（分层）：读下游（UA 识别在 handler 侧，不写上游）→ 写上游（本模块）。
//! 透传是**特殊配置**：默认关闭；供应商显式配 `*`（全部非敏感）或 `re:xxx`（正则）才透传。
//! skip 名单是**硬编码安全底线**（即使规则 `*` 也不透传这些头），不可配置。

use std::collections::HashMap;

use reqwest::header::HeaderMap;
use reqwest::RequestBuilder;

/// 永不透传的安全头（即使规则 `*`）—— 硬编码底线，不可配置。
/// 学 new-api api_request.go passthroughSkipHeaderNamesLower：hop-by-hop / 凭证 / 协议控制头。
const PASSTHROUGH_SKIP: &[&str] = &[
    // RFC 7230 hop-by-hop
    "connection", "keep-alive", "proxy-authenticate", "proxy-authorization",
    "te", "trailer", "transfer-encoding", "upgrade",
    // 凭证 / 协议控制（透传会覆盖供应商 key 或破坏请求）
    "cookie", "host", "content-length", "accept-encoding",
    "authorization", "x-api-key", "x-goog-api-key",
    // websocket 握手（由 dialer 生成）
    "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions",
];

fn should_skip_passthrough(name: &str) -> bool {
    PASSTHROUGH_SKIP.contains(&name.trim().to_ascii_lowercase().as_str())
}

/// 透传规则是否命中该头名：`*` 全部；`re:xxx` / `regex:xxx` 正则；其他 = 不透传。
fn passthrough_rule_matches(rule: &str, name: &str) -> bool {
    let rule = rule.trim();
    if rule == "*" {
        return true;
    }
    let lower = rule.to_ascii_lowercase();
    let pattern = lower
        .strip_prefix("re:")
        .or_else(|| lower.strip_prefix("regex:"));
    let Some(pattern) = pattern else {
        return false;
    };
    regex::Regex::new(pattern)
        .map(|re| re.is_match(name))
        .unwrap_or(false)
}

/// 透传特殊层（**最后**注入，不覆盖认证/标准/固定改写——skip 名单挡死同名敏感头）。
/// 规则来自供应商配置（`provider.header_passthrough`），未配时用全局兜底；空/None = 不透传。
pub fn apply_passthrough(
    req: RequestBuilder,
    downstream: &HeaderMap,
    rule: Option<&str>,
) -> RequestBuilder {
    let Some(rule) = rule.map(str::trim).filter(|r| !r.is_empty()) else {
        return req;
    };
    let mut req = req;
    for (name, value) in downstream {
        let name_str = name.as_str();
        if should_skip_passthrough(name_str) || !passthrough_rule_matches(rule, name_str) {
            continue;
        }
        if let Ok(v) = value.to_str() {
            req = req.header(name_str, v);
        }
    }
    req
}

/// 认证 + 标准头（上游固定）：anthropic 上游用 `x-api-key` + `anthropic-version`，否则 Bearer。
/// 上游认证风格
///
/// - `Bearer`：OpenAI 兼容（`Authorization: Bearer <key>`）
/// - `Anthropic`：`x-api-key` + `anthropic-version`
/// - `Gemini`：`x-goog-api-key`（Google Gemini 原生 API）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStyle {
    Bearer,
    Anthropic,
    Gemini,
}

pub fn apply_auth(req: RequestBuilder, style: AuthStyle, api_key: &str) -> RequestBuilder {
    match style {
        AuthStyle::Anthropic => req
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .header("Content-Type", "application/json"),
        AuthStyle::Gemini => req
            .header("x-goog-api-key", api_key)
            .header("Content-Type", "application/json"),
        AuthStyle::Bearer => req
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Content-Type", "application/json"),
    }
}

/// 固定改写头（`provider.headers` 配置，改写/覆盖前面已设的同名头）。
pub fn apply_fixed_headers(
    req: RequestBuilder,
    fixed: &HashMap<String, String>,
) -> RequestBuilder {
    let mut req = req;
    for (k, v) in fixed {
        req = req.header(k.as_str(), v.as_str());
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_of(req: RequestBuilder) -> reqwest::header::HeaderMap {
        req.build().unwrap().headers().clone()
    }

    fn header_map(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        m
    }

    fn build() -> RequestBuilder {
        reqwest::Client::new().post("http://example.com")
    }

    #[test]
    fn rule_all_passthrough_skips_sensitive() {
        // `*` 透传全部非敏感：X-Trace 透传，authorization/cookie/host 被 skip
        let downstream = header_map(&[
            ("X-Trace", "abc"),
            ("authorization", "Bearer secret"),
            ("cookie", "sid=1"),
            ("host", "up.example.com"),
        ]);
        let req = apply_passthrough(build(), &downstream, Some("*"));
        let headers = headers_of(req);
        assert_eq!(headers.get("x-trace").unwrap().to_str().unwrap(), "abc");
        assert!(headers.get("authorization").is_none());
        assert!(headers.get("cookie").is_none());
        assert!(headers.get("host").is_none());
    }

    #[test]
    fn rule_none_or_empty_disables() {
        let downstream = header_map(&[("X-Trace", "abc")]);
        let none = apply_passthrough(build(), &downstream, None);
        assert!(headers_of(none).get("x-trace").is_none());
        let empty = apply_passthrough(build(), &downstream, Some(""));
        assert!(headers_of(empty).get("x-trace").is_none());
    }

    #[test]
    fn rule_regex_matches_prefix() {
        let downstream = header_map(&[("X-Trace", "a"), ("X-Foo", "b"), ("Org-Id", "c")]);
        let req = apply_passthrough(build(), &downstream, Some("re:^X-"));
        let headers = headers_of(req);
        assert_eq!(headers.get("x-trace").unwrap().to_str().unwrap(), "a");
        assert_eq!(headers.get("x-foo").unwrap().to_str().unwrap(), "b");
        assert!(headers.get("org-id").is_none());
    }

    #[test]
    fn auth_anthropic_uses_x_api_key() {
        let req = apply_auth(build(), AuthStyle::Anthropic, "sk-up");
        let headers = headers_of(req);
        assert_eq!(headers.get("x-api-key").unwrap().to_str().unwrap(), "sk-up");
        assert!(headers.get("authorization").is_none());
    }

    #[test]
    fn auth_gemini_uses_x_goog_api_key() {
        let req = apply_auth(build(), AuthStyle::Gemini, "AIza-key");
        let headers = headers_of(req);
        assert_eq!(headers.get("x-goog-api-key").unwrap().to_str().unwrap(), "AIza-key");
        assert!(headers.get("authorization").is_none());
        assert!(headers.get("x-api-key").is_none());
    }

    #[test]
    fn auth_openai_uses_bearer() {
        let req = apply_auth(build(), AuthStyle::Bearer, "sk-up");
        let headers = headers_of(req);
        assert_eq!(
            headers.get("authorization").unwrap().to_str().unwrap(),
            "Bearer sk-up"
        );
    }
}
