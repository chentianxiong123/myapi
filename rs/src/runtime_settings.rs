//! 运行时配置存储（学 sub2api settings 表 + SettingService 安全默认）
//!
//! 分层：
//!   - gateway.yaml（YAML）= 启动必需基础设施（provider/key/路由），不进 DB
//!   - runtime.db settings 表 = 运行时可调旋钮（保留天数/rollup 间隔等）
//!
//! 设计原则（抄 sub2api）：
//!   - 独立持久 db（不跟日志 memory 模式联动，重启不丢运行时参数）
//!   - 每个 getter 带安全默认：设置缺失/DB 出错 → 返回默认值，不影响启动
//!   - key-value + updated_at，前端可读写

use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

/// 运行时参数 db 路径（独立持久，<root>/config/runtime.db）
pub fn settings_db_path(root: &Path) -> PathBuf {
    std::env::var("MYAPI_RUNTIME_DB").map(PathBuf::from).unwrap_or_else(|_| {
        root.join("config").join("runtime.db")
    })
}

/// 建 settings 表（幂等，启动时调）
pub fn init_table(root: &Path) -> Result<(), String> {
    let p = settings_db_path(root);
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(&p).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT ''
        );",
    ).map_err(|e| e.to_string())
}

/// 读单个设置（不存在返回 None）
pub fn get(root: &Path, key: &str) -> Option<String> {
    // 不存在不创建空 DB 文件（否则后续 list 读到“有 DB 无表”误判为损坏）
    let p = settings_db_path(root);
    if !p.exists() { return None; }
    let conn = Connection::open(&p).ok()?;
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        params![key], |r| r.get::<_, String>(0),
    ).ok()
}

/// 读设置，缺失/出错返回默认值（安全默认，抄 sub2api IsXxxEnabled）
pub fn get_or(root: &Path, key: &str, default: &str) -> String {
    get(root, key).unwrap_or_else(|| default.to_string())
}

/// 写设置（upsert，updated_at 用当前 UTC 秒 ISO）
pub fn set(root: &Path, key: &str, value: &str) -> Result<(), String> {
    // 自愈：DB 文件/表可能尚未创建（如测试 router 未走 main 启动流程）
    init_table(root)?;
    let p = settings_db_path(root);
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(&p).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let now = crate::gateway_logs::chrono_now_secs_iso();
    conn.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, value, now],
    ).map_err(|e| e.to_string())?;
    Ok(())
}

/// 恢复默认设置：清空 settings 表（之后 get_or 全部回落到 metadata 默认值）。
/// 返回清掉的行数。
pub fn clear_all(root: &Path) -> Result<usize, String> {
    init_table(root)?;
    let conn = Connection::open(&settings_db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM settings", []).map_err(|e| e.to_string())
}

/// 列出全部设置（前端 Config 页展示）
pub fn list(root: &Path) -> Result<Vec<(String, String, String)>, String> {
    let p = settings_db_path(root);
    if !p.exists() { return Ok(vec![]); }
    let conn = Connection::open(&p).map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(
        "SELECT key, value, updated_at FROM settings ORDER BY key",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    }).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows { out.push(r.map_err(|e| e.to_string())?); }
    Ok(out)
}

// ==================== 运行时参数 key + 默认值（单一真相源）====================

/// 日志明细保留天数（超期 rollup 到日聚合后删明细）
pub const KEY_LOG_RETENTION_DAYS: &str = "log_retention_days";
pub const DEFAULT_LOG_RETENTION_DAYS: &str = "30";

/// 周期 rollup 间隔秒（0=禁用周期，仅启动时跑）
pub const KEY_ROLLUP_INTERVAL_SECS: &str = "log_rollup_interval_secs";
pub const DEFAULT_ROLLUP_INTERVAL_SECS: &str = "3600";

/// 单次 rollup 最大处理行数（0=不限）
pub const KEY_LOG_MAX_ROWS: &str = "log_max_rows";
pub const DEFAULT_LOG_MAX_ROWS: &str = "50000";

/// 透传 Headers 全局兜底（特殊配置）：供应商未配 header_passthrough 时用此默认。
/// 规则：`*`=全部非敏感；`re:xxx`=正则；空=不透传。
pub const KEY_HEADER_PASSTHROUGH: &str = "header_passthrough";
pub const DEFAULT_HEADER_PASSTHROUGH: &str = "";

/// 面板登录密码（留空=不启用面板鉴权）
pub const KEY_PANEL_PASSWORD: &str = "panel_password";
pub const DEFAULT_PANEL_PASSWORD: &str = "";

/// 升级检测开关（关掉不查新版本）
pub const KEY_UPDATE_CHECK_ENABLED: &str = "update_check_enabled";
pub const DEFAULT_UPDATE_CHECK_ENABLED: &str = "true";

/// 升级检测地址（GitHub Releases API 或返回 {version, url} 的 JSON；空=不检测）
pub const KEY_UPDATE_CHECK_URL: &str = "update_check_url";
pub const DEFAULT_UPDATE_CHECK_URL: &str = "";

/// 请求日志开关（关掉省磁盘）
/// 请求日志模式（三态）：all=全记（默认）/ errors_only=只记 status≥400 / off=不记。
/// 保留理由：替换假的 log_requests（面板写了但代码从不读），真正控制 DB 请求日志量。
pub const KEY_REQUEST_LOG_MODE: &str = "request_log_mode";
pub const DEFAULT_REQUEST_LOG_MODE: &str = "all";
/// 系统日志等级阈值：error < warn < info；低于阈值的系统事件不记 DB、不打 stderr。
pub const KEY_SYSTEM_LOG_LEVEL: &str = "system_log_level";
pub const DEFAULT_SYSTEM_LOG_LEVEL: &str = "info";

/// 调试：记录完整请求体（默认关，排查完记得关掉）
pub const KEY_DEBUG_REQUEST_BODY: &str = "debug_request_body";
pub const DEFAULT_DEBUG_REQUEST_BODY: &str = "false";

/// debug 日志大小上限 MB（超过停写，防打满磁盘；0=不限）
pub const KEY_DEBUG_LOG_MAX_MB: &str = "debug_log_max_mb";
pub const DEFAULT_DEBUG_LOG_MAX_MB: &str = "10";

/// 请求侧整流器（默认开）：上游参数不兼容报错时自动改请求重试
pub const KEY_RECTIFIER_ENABLED: &str = "rectifier_enabled";
pub const DEFAULT_RECTIFIER_ENABLED: &str = "true";

/// 进程状态卡显示系统资源（CPU/内存）
pub const KEY_SHOW_SYS_RESOURCES: &str = "show_sys_resources";
pub const DEFAULT_SHOW_SYS_RESOURCES: &str = "true";

/// 面板监听地址（127.0.0.1 本机 / 0.0.0.0 全网段 / 指定 IP）
pub const KEY_PANEL_LISTEN: &str = "panel_listen";
pub const DEFAULT_PANEL_LISTEN: &str = "127.0.0.1";

/// 参数元数据（前端展示：key / 标签 / 默认值 / 说明 / 输入类型）
/// 类型：text=文本框；password=密码框；bool=开关；number=数字。
pub fn metadata() -> Vec<(&'static str, &'static str, &'static str, &'static str, &'static str)> {
    vec![
        (KEY_LOG_RETENTION_DAYS, "日志保留天数", DEFAULT_LOG_RETENTION_DAYS, "超期明细聚合到日表后删除，0=不裁剪", "number"),
        (KEY_ROLLUP_INTERVAL_SECS, "聚合间隔(秒)", DEFAULT_ROLLUP_INTERVAL_SECS, "周期 rollup 间隔，0=禁用周期任务", "number"),
        (KEY_LOG_MAX_ROWS, "单次处理上限", DEFAULT_LOG_MAX_ROWS, "单次 rollup 最大行数，0=不限", "number"),
        (KEY_HEADER_PASSTHROUGH, "透传 Headers 默认规则", DEFAULT_HEADER_PASSTHROUGH, "供应商未配时用；*=全部非敏感，re:xxx=正则，空=不透传", "text"),
        (KEY_REQUEST_LOG_MODE, "请求日志(三态)", DEFAULT_REQUEST_LOG_MODE, "all=全记 / errors_only=只记错误 / off=不记；调试抓包是独立开关", "text"),
        (KEY_SYSTEM_LOG_LEVEL, "系统日志等级", DEFAULT_SYSTEM_LOG_LEVEL, "error / warn / info（默认 info）；低于阈值的系统事件不记不打", "text"),
        (KEY_PANEL_PASSWORD, "面板登录密码", DEFAULT_PANEL_PASSWORD, "设置后访问面板需登录；留空=不启用", "password"),
        (KEY_UPDATE_CHECK_ENABLED, "检查更新", DEFAULT_UPDATE_CHECK_ENABLED, "关掉不检测新版本（手动检查也不查）", "bool"),
        (KEY_UPDATE_CHECK_URL, "更新检测地址", DEFAULT_UPDATE_CHECK_URL, "GitHub Releases API 或返回 {version,url} 的 JSON；空=不检测", "text"),
        (KEY_SHOW_SYS_RESOURCES, "显示系统资源(CPU/内存)", DEFAULT_SHOW_SYS_RESOURCES, "进程状态卡显示 CPU 占用/内存；关掉只看基本信息", "bool"),
        (KEY_PANEL_LISTEN, "面板监听地址", DEFAULT_PANEL_LISTEN, "127.0.0.1 仅本机 / 0.0.0.0 全网段 / 指定 IP（重启生效）", "text"),
        (KEY_DEBUG_REQUEST_BODY, "调试：记录完整请求体", DEFAULT_DEBUG_REQUEST_BODY, "开后把每个请求的 headers(脱敏)+body 写到 config/requests-debug.log；排查完关掉", "bool"),
        (KEY_DEBUG_LOG_MAX_MB, "调试日志上限(MB)", DEFAULT_DEBUG_LOG_MAX_MB, "requests-debug.log 超过此大小自动停写，0=不限", "number"),
        (KEY_RECTIFIER_ENABLED, "请求整流器", DEFAULT_RECTIFIER_ENABLED, "上游参数不兼容报错时自动降级重试（思考/识图/输出上限/签名），对下游无感", "bool"),
    ]
}

/// 读整数参数（带安全默认）
pub fn get_i64(root: &Path, key: &str, default: i64) -> i64 {
    get(root, key).and_then(|s| s.parse::<i64>().ok()).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_root() -> (TempDir, PathBuf) {
        let d = TempDir::new().unwrap();
        let root = d.path().to_path_buf();
        init_table(&root).unwrap();
        (d, root)
    }

    #[test]
    fn set_get_roundtrip() {
        let (_d, root) = temp_root();
        assert!(get(&root, KEY_LOG_RETENTION_DAYS).is_none());
        set(&root, KEY_LOG_RETENTION_DAYS, "7").unwrap();
        assert_eq!(get(&root, KEY_LOG_RETENTION_DAYS).as_deref(), Some("7"));
    }

    #[test]
    fn get_or_safe_default() {
        let (_d, root) = temp_root();
        assert_eq!(get_or(&root, "missing", "fallback"), "fallback");
    }

    #[test]
    fn upsert_updates_value() {
        let (_d, root) = temp_root();
        set(&root, KEY_ROLLUP_INTERVAL_SECS, "3600").unwrap();
        set(&root, KEY_ROLLUP_INTERVAL_SECS, "600").unwrap();
        assert_eq!(get(&root, KEY_ROLLUP_INTERVAL_SECS).as_deref(), Some("600"));
        let all = list(&root).unwrap();
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn get_i64_parses_and_defaults() {
        let (_d, root) = temp_root();
        set(&root, KEY_LOG_MAX_ROWS, "12345").unwrap();
        assert_eq!(get_i64(&root, KEY_LOG_MAX_ROWS, 50000), 12345);
        assert_eq!(get_i64(&root, "missing", 42), 42);
    }
}