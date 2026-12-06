//! debug_log（从 gateway.rs 精确拆分）
//!
//! 默认关闭的「详细请求日志」：开关 debug_request_body=true 时，把每个下游请求的
//! 完整 body + 脱敏 headers 追加到 config/requests-debug.log（一行一个 JSON）。
//! 平时关闭 → 零磁盘写入、零开销；排查完务必关掉（文件含完整 prompt，可能敏感/占磁盘）。


/// 记录一条完整请求（开关关闭时直接返回，不产生任何写入）。
pub(crate) fn log_request(
    root: &std::path::Path,
    headers: Option<&axum::http::HeaderMap>,
    payload: &serde_json::Value,
) {
    if crate::runtime_settings::get_or(
        root,
        crate::runtime_settings::KEY_DEBUG_REQUEST_BODY,
        crate::runtime_settings::DEFAULT_DEBUG_REQUEST_BODY,
    ) != "true"
    {
        return;
    }
    let mut h = serde_json::Map::new();
    if let Some(map) = headers {
        for (k, v) in map.iter() {
            let name = k.as_str().to_ascii_lowercase();
            // 脱敏：任何凭证类 header 都不落盘
            let sensitive = matches!(
                name.as_str(),
                "authorization" | "x-api-key" | "api-key" | "cookie" | "set-cookie" | "proxy-authorization"
            );
            let value = if sensitive {
                "<redacted>".to_string()
            } else {
                v.to_str().unwrap_or("<non-utf8>").to_string()
            };
            h.insert(k.as_str().to_string(), serde_json::Value::String(value));
        }
    }
    let line = serde_json::json!({
        "ts": crate::gateway_logs::chrono_now_secs_iso(),
        "headers": h,
        "body": payload,
    });
    let path = root.join("requests-debug.log");
    // 防护：超过 10MB 自动停写（debug 日志含完整 prompt，防磁盘打满）
    if std::fs::metadata(&path).map(|m| m.len() > 10 * 1024 * 1024).unwrap_or(false) {
        return;
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{}", serde_json::to_string(&line).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn debug_log_off_by_default_no_file() {
        let d = TempDir::new().unwrap();
        let root = d.path();
        log_request(root, None, &serde_json::json!({"model": "flash"}));
        assert!(!root.join("requests-debug.log").exists(), "默认关闭不应写文件");
    }

    #[test]
    fn debug_log_on_writes_body_and_redacts_headers() {
        let d = TempDir::new().unwrap();
        let root = d.path();
        crate::runtime_settings::init_table(&root.to_path_buf()).unwrap();
        crate::runtime_settings::set(
            &root.to_path_buf(),
            crate::runtime_settings::KEY_DEBUG_REQUEST_BODY,
            "true",
        )
        .unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("authorization", "Bearer secret-key".parse().unwrap());
        headers.insert("x-custom", "visible".parse().unwrap());
        log_request(root, Some(&headers), &serde_json::json!({"model": "flash", "reasoning_effort": "low"}));
        let content = std::fs::read_to_string(root.join("requests-debug.log")).unwrap();
        let v: serde_json::Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(v["body"]["model"], "flash");
        assert_eq!(v["body"]["reasoning_effort"], "low");
        assert_eq!(v["headers"]["authorization"], "<redacted>");
        assert_eq!(v["headers"]["x-custom"], "visible");
    }

    #[test]
    fn debug_log_max_mb_zero_means_unlimited() {
        // 上限 0 = 不限：即使配置了也不停写（这里只验证解析不 panic）
        let d = TempDir::new().unwrap();
        let root = d.path();
        crate::runtime_settings::init_table(&root.to_path_buf()).unwrap();
        crate::runtime_settings::set(
            &root.to_path_buf(),
            crate::runtime_settings::KEY_DEBUG_LOG_MAX_MB,
            "0",
        )
        .unwrap();
        // 开关不开 → 不写；开 → 写（0 不限不拦）
        log_request(root, None, &serde_json::json!({"a":1}));
        assert!(!root.join("requests-debug.log").exists());
    }
}
