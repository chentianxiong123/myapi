//! 网关请求日志（observability，学 LiteLLM spend-logs）
//!
//! 每次转发后记录一行到 SQLite request_logs 表：时间/模型/供应商/通道/状态/耗时/TTFT/token。
//! 异步非阻塞：用 tokio::task::spawn_blocking 包 rusqlite（同步库），日志失败不影响转发。

use crate::config_io::read_gateway_section;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// 内存模式锚点连接：`file::memory:?cache=shared` 在最后一个连接关闭时销毁，
/// 必须持有一个常开连接让库存活到进程退出（否则每次查询都拿到空库）。
static MEMORY_ANCHOR: OnceLock<Mutex<Connection>> = OnceLock::new();

/// 内存模式下获取常开锚点连接（幂等）
fn memory_anchor() -> Result<&'static Mutex<Connection>, String> {
    if LogStorage::from_env() != LogStorage::Memory {
        return Err("非内存模式".into());
    }
    let m = MEMORY_ANCHOR.get_or_init(|| {
        Mutex::new(Connection::open(&db_path(Path::new(""))).expect("内存库锚点连接失败"))
    });
    Ok(m)
}

mod rollup;
pub use rollup::{rollup_and_prune, spawn_periodic_rollup, LogStorage, RollupConfig};

/// 日志库路径（可 MYAPI_LOG_DB 覆盖，默认 <root>/config/gateway-logs.db）
/// MYAPI_LOG_STORAGE=memory 时用共享内存库（file::memory:?cache=shared），
/// 所有连接共享同一内存表，重启即失（测试/临时用）。
pub fn db_path(root: &std::path::Path) -> PathBuf {
    if LogStorage::from_env() == LogStorage::Memory {
        return PathBuf::from("file::memory:?cache=shared");
    }
    std::env::var("MYAPI_LOG_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("config").join("gateway-logs.db"))
}

/// 建表（幂等，启动时调一次）
pub fn init_table(root: &std::path::Path) -> Result<(), String> {
    ensure_ready(root)
}

/// 确保 config 目录 + 表存在（幂等）。所有 db 入口先调，防「目录/表不存在静默失败」。
fn ensure_ready(root: &std::path::Path) -> Result<(), String> {
    let p = db_path(root);
    let is_memory = LogStorage::from_env() == LogStorage::Memory;
    // 内存模式：先初始化常开锚点连接，避免最后一个连接关闭时库被销毁
    if is_memory {
        let _ = memory_anchor();
    }
    if !is_memory {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    // 内存库用 shared-cache URI 打开；裸盘按路径打开
    let conn = if is_memory {
        Connection::open(p).map_err(|e| e.to_string())?
    } else {
        Connection::open(&p).map_err(|e| e.to_string())?
    };
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    if !is_memory {
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL;");
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS request_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts TEXT NOT NULL,
            model TEXT NOT NULL,
            request_model TEXT,
            provider TEXT NOT NULL,
            channel TEXT NOT NULL,
            status INTEGER NOT NULL,
            latency_ms INTEGER NOT NULL,
            ttft_ms INTEGER NOT NULL,
            input_tokens INTEGER,
            output_tokens INTEGER,
            cache_read_tokens INTEGER,
            cache_creation_tokens INTEGER,
            downstream_key TEXT,
            error TEXT,
            app_type TEXT,
            session_id TEXT,
            is_stream INTEGER NOT NULL DEFAULT 1
        );
        CREATE INDEX IF NOT EXISTS idx_request_logs_ts ON request_logs(ts);
        CREATE INDEX IF NOT EXISTS idx_request_logs_model ON request_logs(model);
        CREATE INDEX IF NOT EXISTS idx_request_logs_status ON request_logs(status);
        CREATE INDEX IF NOT EXISTS idx_request_logs_downstream_key ON request_logs(downstream_key);

        -- 系统日志：网关自身事件（启动/错误/整流/探测/rollup 等“调用之外的事”），按等级过滤。
        CREATE TABLE IF NOT EXISTS system_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts TEXT NOT NULL,
            level TEXT NOT NULL,
            event TEXT NOT NULL,
            message TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_system_logs_ts ON system_logs(ts);
        CREATE INDEX IF NOT EXISTS idx_system_logs_level ON system_logs(level);",
    ).map_err(|e| e.to_string())?;
    // 迁移：旧库 request_logs 缺 request_model 列（老数据归一为 NULL）
    let _ = conn.execute("ALTER TABLE request_logs ADD COLUMN request_model TEXT", []);
    // 迁移：旧库缺 app_type/session_id/is_stream
    let _ = conn.execute("ALTER TABLE request_logs ADD COLUMN app_type TEXT", []);
    let _ = conn.execute("ALTER TABLE request_logs ADD COLUMN session_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE request_logs ADD COLUMN is_stream INTEGER NOT NULL DEFAULT 1",
        [],
    );
    // 日聚合表（学 cc-switch usage_daily_rollups）
    rollup::init_rollup_table(&conn)?;
    // 命名模型链运行时状态持久化表（跨重启保留健康样本/轮换位置/评分顺序/决策日志）
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_health_samples (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts TEXT NOT NULL,
            channel_id TEXT NOT NULL,
            upstream_model TEXT NOT NULL,
            ok INTEGER NOT NULL,
            ttft_ms INTEGER NOT NULL DEFAULT 0,
            degeneration INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_mhs_model ON model_health_samples(upstream_model, id);
        CREATE TABLE IF NOT EXISTS route_scored_order (
            name TEXT NOT NULL,
            priority INTEGER NOT NULL,
            fingerprint TEXT NOT NULL,
            order_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (name, priority)
        );
        CREATE TABLE IF NOT EXISTS route_decisions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts TEXT NOT NULL,
            model TEXT NOT NULL,
            channel TEXT NOT NULL,
            reason TEXT NOT NULL,
            ttft_ms INTEGER,
            status TEXT NOT NULL
        );",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 一条请求日志
#[derive(Debug, Clone, Default)]
pub struct LogEntry {
    pub model: String,
    /// 客户端请求的模型名（档位名 auto/pro/flash 或别名）；None=与 model 相同
    pub request_model: Option<String>,
    pub provider: String,
    pub channel: String,
    pub status: u16,
    pub latency_ms: u64,
    pub ttft_ms: u64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_creation_tokens: Option<i64>,
    pub downstream_key: Option<String>,
    pub error: Option<String>,
    /// 客户端类型（pi/opencode/claude/codex...，从 User-Agent 推断；None=gateway）
    pub app_type: Option<String>,
    /// 会话标识（黏性路由用的 session_key；None=无会话）
    pub session_id: Option<String>,
    /// 是否流式（SSE）
    pub is_stream: bool,
}

/// 记录一条（异步非阻塞，日志失败仅 eprintln 不影响转发）
pub async fn log_request(root: std::path::PathBuf, entry: LogEntry) {
    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        // 请求日志三态开关：off=不记，errors_only=只记 status>=400；默认 all 全记。
        let mode = crate::runtime_settings::get_or(
            &root,
            crate::runtime_settings::KEY_REQUEST_LOG_MODE,
            crate::runtime_settings::DEFAULT_REQUEST_LOG_MODE,
        );
        if mode == "off" || (mode == "errors_only" && entry.status < 400) {
            return Ok(());
        }
        ensure_ready(&root)?;
        let conn = Connection::open(db_path(&root)).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        let ts = chrono_now_secs_iso();
        // 并发写：SQLite 单写锁，busy 时重试（WAL + busy_timeout + 重试兜底，防丢日志）
        let mut last_err: Option<String> = None;
        let mut inserted = false;
        for _ in 0..5 {
            match conn.execute(
                "INSERT INTO request_logs (ts, model, request_model, provider, channel, status, latency_ms, ttft_ms, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, downstream_key, error, app_type, session_id, is_stream)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                params![ts, entry.model, entry.request_model, entry.provider, entry.channel, entry.status as i64,
                        entry.latency_ms as i64, entry.ttft_ms as i64,
                        entry.input_tokens, entry.output_tokens,
                        entry.cache_read_tokens, entry.cache_creation_tokens,
                        entry.downstream_key, entry.error,
                        entry.app_type, entry.session_id, if entry.is_stream { 1 } else { 0 }],
            ) {
                Ok(_) => { inserted = true; break; }
                Err(e) => { last_err = Some(e.to_string()); std::thread::sleep(std::time::Duration::from_millis(50)); }
            }
        }
        if !inserted { return Err(last_err.unwrap_or_else(|| "INSERT 未知错误".into())); }
        Ok(())
    }).await;
    match res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("[gateway-logs] 写入失败: {}", e),
        Err(e) => eprintln!("[gateway-logs] task join 失败: {}", e),
    }
}

/// 查询系统日志（最近 N 条，倒序）。
pub fn query_system_logs(root: &std::path::Path, limit: usize) -> Result<Vec<serde_json::Value>, String> {
    if ensure_ready(root).is_err() {
        return Ok(Vec::new());
    }
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT ts, level, event, message FROM system_logs ORDER BY id DESC LIMIT ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([limit as i64], |r| {
            Ok(serde_json::json!({
                "ts": r.get::<_, String>(0)?,
                "level": r.get::<_, String>(1)?,
                "event": r.get::<_, String>(2)?,
                "message": r.get::<_, String>(3)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows.flatten() {
        out.push(row);
    }
    Ok(out)
}

/// 记录一条系统事件（调用之外的事：启动/错误/整流/探测/rollup）。
/// 同时写 system_logs 表（面板/SQLite 可查）和 stderr（等级 >= warn 才打，防杂音）。
/// 等级由 runtime_settings::system_log_level 阈值控制：error < warn < info，低于阈值不记不打。
/// 同步函数：任何上下文都能调（含非 tokio 的初始化路径）；DB 写入异步 spawn，不阻塞调用方。
pub fn sys_log(level: &str, event: &str, message: &str) {
    use crate::runtime_settings as rs;
    let Some(root) = crate::gateway::runtime_root() else { return };
    let threshold = rs::get_or(&root, rs::KEY_SYSTEM_LOG_LEVEL, rs::DEFAULT_SYSTEM_LOG_LEVEL);
    let rank = |l: &str| match l { "error" => 0, "warn" => 1, "info" => 2, _ => 3 };
    if rank(level) > rank(&threshold) {
        return;
    }
    // stderr：warn/error 必打；info 也打（保持现有可观测性），debug 不打
    if level != "debug" {
        eprintln!("[{}] {}: {}", level, event, message);
    }
    let (level, event, message) = (level.to_string(), event.to_string(), message.to_string());
    tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || -> Result<(), String> {
            ensure_ready(&root)?;
            let conn = Connection::open(db_path(&root)).map_err(|e| e.to_string())?;
            conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO system_logs (ts, level, event, message) VALUES (?1,?2,?3,?4)",
                params![chrono_now_secs_iso(), level, event, message],
            ).map_err(|e| e.to_string())?;
            Ok(())
        }).await;
    });
}

/// 查询最近 N 条（/v1/logs 用）
pub fn query_recent(root: &std::path::Path, limit: usize) -> Result<Value, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(
        "SELECT ts, model, request_model, provider, channel, status, latency_ms, ttft_ms, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, downstream_key, error, app_type, session_id, is_stream
         FROM request_logs ORDER BY id DESC LIMIT ?1"
    ).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![limit as i64], |row| {
            Ok(json!({
                "ts": row.get::<_, String>(0)?,
                "model": row.get::<_, String>(1)?,
                "request_model": row.get::<_, Option<String>>(2)?,
                "provider": row.get::<_, String>(3)?,
                "channel": row.get::<_, String>(4)?,
                "status": row.get::<_, i64>(5)?,
                "latency_ms": row.get::<_, i64>(6)?,
                "ttft_ms": row.get::<_, i64>(7)?,
                "input_tokens": row.get::<_, Option<i64>>(8)?,
                "output_tokens": row.get::<_, Option<i64>>(9)?,
                "cache_read_tokens": row.get::<_, Option<i64>>(10)?,
                "cache_creation_tokens": row.get::<_, Option<i64>>(11)?,
                "downstream_key": row.get::<_, Option<String>>(12)?,
                "error": row.get::<_, Option<String>>(13)?,
                "app_type": row.get::<_, Option<String>>(14)?,
                "session_id": row.get::<_, Option<String>>(15)?,
                "is_stream": row.get::<_, i64>(16)? != 0,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(json!({ "object": "list", "data": out }))
}

/// 当前 UTC 时间 ISO8601（无 chrono 依赖，手拼）
pub(crate) fn chrono_now_secs_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso_from_epoch_secs(secs as i64)
}

/// epoch 秒 → ISO8601（UTC，无 chrono 依赖）
pub(crate) fn iso_from_epoch_secs(secs: i64) -> String {
    // 简单转 ISO（不做时区，UTC）
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 从 1970-01-01 起算日期（简化，够用）
    let (y, mo, d) = civil_from_days(days as i64);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, m, s)
}

/// N 小时前的 ISO8601（UTC），用于 WHERE ts >= cutoff
pub(crate) fn iso_hours_ago(hours: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    iso_from_epoch_secs(now - hours * 3600)
}

/// 日志库是否内存形态（monitoring 判空用）
pub(crate) fn db_path_is_memory(_root: &Path) -> bool {
    LogStorage::from_env() == LogStorage::Memory
}

/// 天数 → (年, 月, 日)（Howard Hinnant 算法）
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 按通道聚合统计（/v1/stats 用，前端模型页/仪表盘真实数据源）
/// 返回每通道：请求数/错误数/错误率/平均 TTFT/平均耗时/token 合计
pub fn query_stats(root: &std::path::Path) -> Result<Value, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT channel,
                COUNT(*) AS total,
                SUM(CASE WHEN status >= 400 THEN 1 ELSE 0 END) AS errors,
                AVG(ttft_ms) AS avg_ttft,
                AVG(latency_ms) AS avg_latency,
                SUM(COALESCE(input_tokens,0)) AS in_tok,
                SUM(COALESCE(output_tokens,0)) AS out_tok,
                SUM(COALESCE(cache_read_tokens,0)) AS cache_read,
                SUM(COALESCE(cache_creation_tokens,0)) AS cache_creation
         FROM request_logs
         GROUP BY channel
         ORDER BY total DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let total: i64 = row.get(1)?;
            let errors: i64 = row.get(2)?;
            let avg_ttft: f64 = row.get(3).unwrap_or(0.0);
            let avg_latency: f64 = row.get(4).unwrap_or(0.0);
            // 状态推导：错误率>10% → error；有熔断意味但这里简化按错误率
            let err_rate = if total > 0 {
                errors as f64 / total as f64
            } else {
                0.0
            };
            let status = if err_rate > 0.1 { "error" } else { "healthy" };
            Ok(json!({
                "channel": row.get::<_, String>(0)?,
                "total_requests": total,
                "errors": errors,
                "error_rate": (err_rate * 10000.0).round() / 100.0, // 百分比两位小数
                "avg_ttft_ms": (avg_ttft * 10.0).round() / 10.0,
                "avg_latency_ms": (avg_latency * 10.0).round() / 10.0,
                "status": status,
                "total_input_tokens": row.get::<_, i64>(5)?,
                "total_output_tokens": row.get::<_, i64>(6)?,
                "total_cache_read_tokens": row.get::<_, i64>(7)?,
                "total_cache_creation_tokens": row.get::<_, i64>(8)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(json!({ "object": "list", "data": out }))
}

// ==================== 仪表盘聚合（对齐前端 /stats/* 端点）====================

/// 总览：/stats/summary（总请求数/成功/错误率/token/延迟/速度）
/// 明细 + rollup 合并（旧数据已 rollup 不丢，新数据查明细）
pub fn query_summary(root: &std::path::Path) -> Result<Value, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let cutoff = rollup::cutoff_date_now();
    let (total, success, in_tok, out_tok, cache_read, cache_creation, total_latency) =
        rollup::query_summary_merged(&conn, &cutoff)?;
    let errors = total - success;
    // 平均延迟：明细有 ttft/latency 明细，rollup 只有 total_latency；近似用 total_latency/total
    let avg_latency = if total > 0 {
        total_latency as f64 / total as f64
    } else {
        0.0
    };
    // 明细（cutoff 之后）的首字平均：rollup 不存 ttft，但明细仍可算；
    // 全部明细被裁剪掉时为 0（此时只能看延迟，不造假）。
    let avg_ttft: f64 = conn.query_row(
        "SELECT COALESCE(AVG(ttft_ms),0) FROM request_logs WHERE ttft_ms>0 AND substr(ts,1,10)>=?1",
        params![cutoff], |r| r.get::<_, f64>(0),
    ).unwrap_or(0.0);
    let success_rate = if total > 0 {
        success as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    let error_rate = if total > 0 {
        errors as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    // 输出速度：平均每次输出 token / 平均延迟（ms→s）
    // 不能用总输出 token 除以单次平均延迟——量纲错误会算出 20 万 tok/s 的荒谬值
    let avg_speed = if avg_latency > 0.0 && total > 0 {
        (out_tok as f64 / total as f64) / (avg_latency / 1000.0)
    } else {
        0.0
    };
    Ok(json!({
        "total_requests": total,
        "success_count": success,
        "success_rate": (success_rate * 100.0).round() / 100.0,
        "error_count": errors,
        "error_rate": (error_rate * 100.0).round() / 100.0,
        "total_input_tokens": in_tok,
        "total_output_tokens": out_tok,
        "total_cache_read_tokens": cache_read,
        "total_cache_creation_tokens": cache_creation,
        "real_total_tokens": in_tok + out_tok + cache_read + cache_creation,
        // 缓存命中率 = cache_read / (input + cache_read)（读缓存占全部输入的比例）
        "cache_hit_rate": if in_tok + cache_read > 0 {
            (cache_read as f64 / (in_tok + cache_read) as f64 * 10000.0).round() / 100.0
        } else { 0.0 },
        "avg_ttft_ms": (avg_ttft * 10.0).round() / 10.0,
        "avg_latency_ms": (avg_latency * 10.0).round() / 10.0,
        "avg_speed_tps": (avg_speed * 10.0).round() / 10.0,
    }))
}

/// 按供应商聚合：/stats/providers（对齐前端 ProviderStat）
/// base_url / weight 来自 gateway.yaml 真实配置，cache_hit_rate 来自日志真实 token 计数，不再硬编码
pub fn query_provider_stats(root: &std::path::Path) -> Result<Value, String> {
    ensure_ready(root)?;
    // 从配置读 name → (base_url, 通道权重之和)；没有配置时用空/0，不造假
    let providers_cfg = read_gateway_section(root, "providers");
    let mut cfg_map: std::collections::HashMap<String, (String, u32)> =
        std::collections::HashMap::new();
    if let Some(arr) = providers_cfg.as_array() {
        for p in arr {
            let name = p
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let base = p
                .get("base_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let weight: u32 = p
                .get("channels")
                .and_then(|v| v.as_array())
                .map(|cs| {
                    cs.iter()
                        .map(|c| c.get("weight").and_then(|w| w.as_u64()).unwrap_or(1) as u32)
                        .sum()
                })
                .unwrap_or(0);
            cfg_map.insert(name, (base, weight));
        }
    }
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT provider,
                COUNT(*) AS total,
                SUM(CASE WHEN status >= 400 THEN 1 ELSE 0 END) AS errors,
                AVG(ttft_ms),
                AVG(latency_ms),
                SUM(COALESCE(input_tokens,0)),
                SUM(COALESCE(output_tokens,0)),
                SUM(COALESCE(cache_read_tokens,0)),
                SUM(COALESCE(cache_creation_tokens,0))
         FROM request_logs
         GROUP BY provider
         ORDER BY total DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let total: i64 = row.get(1)?;
            let errors: i64 = row.get(2)?;
            let err_rate = if total > 0 {
                errors as f64 / total as f64 * 100.0
            } else {
                0.0
            };
            let status = if err_rate > 10.0 {
                "error"
            } else if err_rate > 0.0 {
                "cooldown"
            } else {
                "healthy"
            };
            let in_tok: i64 = row.get::<_, i64>(5)?;
            let cache_read: i64 = row.get::<_, i64>(7)?;
            let name = row.get::<_, String>(0)?;
            let (base_url, weight) = cfg_map.get(&name).cloned().unwrap_or((String::new(), 0));
            // 命中率 = cache_read / (input + cache_read)（与 /stats/summary 同一口径）
            let hit_rate = if in_tok + cache_read > 0 {
                (cache_read as f64 / (in_tok + cache_read) as f64 * 10000.0).round() / 100.0
            } else {
                0.0
            };
            Ok(json!({
                "name": name,
                "base_url": base_url,
                "status": status,
                "total_requests": total,
                "avg_ttft_ms": (row.get::<_, f64>(3).unwrap_or(0.0) * 10.0).round() / 10.0,
                "error_rate": (err_rate * 100.0).round() / 100.0,
                "weight": weight,
                "total_input_tokens": in_tok,
                "total_output_tokens": row.get::<_, i64>(6)?,
                "total_cache_read_tokens": cache_read,
                "total_cache_creation_tokens": row.get::<_, i64>(8)?,
                "cache_hit_rate": hit_rate,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(json!({ "object": "list", "data": out }))
}

/// 趋势（按小时，近 N 小时）：/stats/trend?hours=24（对齐前端 TrendPoint）
pub fn query_trend(root: &std::path::Path, hours: u32) -> Result<Value, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT substr(ts,1,13) AS hour,
                COUNT(*) AS total,
                SUM(CASE WHEN status >= 400 THEN 1 ELSE 0 END) AS errors,
                AVG(ttft_ms),
                SUM(COALESCE(input_tokens,0)),
                SUM(COALESCE(output_tokens,0)),
                SUM(COALESCE(cache_read_tokens,0))
         FROM request_logs
         WHERE ts >= datetime('now', ?1)
         GROUP BY hour
         ORDER BY hour ASC",
        )
        .map_err(|e| e.to_string())?;
    let since = format!("-{} hours", hours);
    let rows = stmt
        .query_map(params![since], |row| {
            Ok(json!({
                "time": row.get::<_, String>(0)?,
                "requests": row.get::<_, i64>(1)?,
                "avg_ttft_ms": (row.get::<_, f64>(3).unwrap_or(0.0) * 10.0).round() / 10.0,
                "errors": row.get::<_, i64>(2)?,
                "input_tokens": row.get::<_, i64>(4)?,
                "output_tokens": row.get::<_, i64>(5)?,
                "cache_read_tokens": row.get::<_, i64>(6)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(json!({ "object": "list", "data": out }))
}

/// 日聚合（近 N 天）：/stats/daily?days=30（对齐前端 DailyPoint）
/// 明细 + rollup 合并（旧日期从 rollup 读，新日期从明细读）
pub fn query_daily(root: &std::path::Path, days: u32) -> Result<Value, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let cutoff = rollup::cutoff_date_now();
    let rows = rollup::query_daily_merged(&conn, days, &cutoff)?;
    let mut out = Vec::new();
    for (date, requests, _succ, in_tok, out_tok, cache_read, cache_creation) in rows {
        out.push(json!({
            "date": date,
            "requests": requests,
            "input_tokens": in_tok,
            "output_tokens": out_tok,
            "cache_read_tokens": cache_read,
            "cache_creation_tokens": cache_creation,
            "total_tokens": in_tok + out_tok + cache_read + cache_creation,
        }));
    }
    Ok(json!({ "object": "list", "data": out }))
}

// ==================== 测试（SQLite CRUD + 聚合，全用 tempfile 隔离）====================
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 建临时 db（先建 config 子目录，SQLite 不自动建父目录）
    fn temp_db() -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        init_table(dir.path()).unwrap();
        let root = dir.path().to_path_buf(); // 先 clone，再 move dir（保持 TempDir alive 到函数结束）
        (dir, root)
    }

    fn entry(
        model: &str,
        provider: &str,
        channel: &str,
        status: u16,
        ttft: u64,
        lat: u64,
        in_tok: i64,
        out_tok: i64,
    ) -> LogEntry {
        LogEntry {
            model: model.into(),
            request_model: None,
            provider: provider.into(),
            channel: channel.into(),
            status,
            latency_ms: lat,
            ttft_ms: ttft,
            input_tokens: Some(in_tok),
            output_tokens: Some(out_tok),
            cache_read_tokens: None,
            cache_creation_tokens: None,
            downstream_key: None,
            error: None,
            app_type: None,
            session_id: None,
            is_stream: true,
        }
    }

    #[tokio::test]
    async fn log_and_query_recent() {
        let (_d, root) = temp_db();
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 100, 500, 10, 20),
        )
        .await;
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 120, 600, 15, 25),
        )
        .await;
        let v = query_recent(&root, 10).unwrap();
        let data = v.get("data").and_then(|x| x.as_array()).unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].get("model").and_then(|x| x.as_str()), Some("gpt"));
    }

    #[tokio::test]
    async fn query_summary_counts_and_tokens() {
        let (_d, root) = temp_db();
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 100, 500, 10, 20),
        )
        .await;
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 500, 100, 500, 10, 20),
        )
        .await;
        let v = query_summary(&root).unwrap();
        assert_eq!(v.get("total_requests").and_then(|x| x.as_i64()), Some(2));
        assert_eq!(v.get("success_count").and_then(|x| x.as_i64()), Some(1));
        assert_eq!(v.get("error_count").and_then(|x| x.as_i64()), Some(1));
        assert_eq!(
            v.get("total_input_tokens").and_then(|x| x.as_i64()),
            Some(20)
        );
        assert_eq!(
            v.get("total_output_tokens").and_then(|x| x.as_i64()),
            Some(40)
        );
    }

    #[tokio::test]
    async fn query_stats_groups_by_channel() {
        let (_d, root) = temp_db();
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 100, 500, 10, 20),
        )
        .await;
        log_request(
            root.clone(),
            entry("gpt", "p2", "ch2", 200, 200, 800, 10, 20),
        )
        .await;
        let v = query_stats(&root).unwrap();
        let data = v.get("data").and_then(|x| x.as_array()).unwrap();
        assert_eq!(data.len(), 2); // 两个通道
    }

    #[tokio::test]
    async fn query_provider_stats_groups_by_provider() {
        let (_d, root) = temp_db();
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 100, 500, 10, 20),
        )
        .await;
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch2", 200, 100, 500, 10, 20),
        )
        .await;
        log_request(
            root.clone(),
            entry("gpt", "p2", "ch3", 200, 100, 500, 10, 20),
        )
        .await;
        let v = query_provider_stats(&root).unwrap();
        let data = v.get("data").and_then(|x| x.as_array()).unwrap();
        assert_eq!(data.len(), 2); // p1(2) + p2(1)
                                   // p1 排第一（请求数多）
        assert_eq!(data[0].get("name").and_then(|x| x.as_str()), Some("p1"));
        assert_eq!(
            data[0].get("total_requests").and_then(|x| x.as_i64()),
            Some(2)
        );
        // 无配置时不造假：base_url 空 / weight 0
        assert_eq!(data[0].get("base_url").and_then(|x| x.as_str()), Some(""));
        assert_eq!(data[0].get("weight").and_then(|x| x.as_u64()), Some(0));
    }

    #[tokio::test]
    async fn query_provider_stats_reads_real_config_and_cache_rate() {
        let (_d, root) = temp_db();
        // 写真实 gateway.yaml：p1 base_url + 两条通道权重 3+2=5
        std::fs::write(root.join("config").join("gateway.yaml"),
            "providers:\n  - name: p1\n    base_url: http://real.example/v1\n    channels:\n      - id: c1\n        name: c1\n        weight: 3\n        models: []\n      - id: c2\n        name: c2\n        weight: 2\n        models: []\n").unwrap();
        // p1 日志：input=100 cache_read=300 → 命中率 300/(100+300)=75%
        let mut e = entry("gpt", "p1", "ch1", 200, 100, 500, 100, 50);
        e.cache_read_tokens = Some(300);
        log_request(root.clone(), e).await;
        let v = query_provider_stats(&root).unwrap();
        let d = &v["data"][0];
        assert_eq!(
            d["base_url"].as_str(),
            Some("http://real.example/v1"),
            "base_url 来自配置不写死空串"
        );
        assert_eq!(d["weight"].as_u64(), Some(5), "weight = 通道权重之和 3+2");
        assert_eq!(
            d["cache_hit_rate"].as_f64(),
            Some(75.0),
            "命中率由真实 token 算，不写死 0"
        );
    }

    #[tokio::test]
    async fn empty_db_summary_returns_zeros() {
        let (_d, root) = temp_db();
        let v = query_summary(&root).unwrap();
        assert_eq!(v.get("total_requests").and_then(|x| x.as_i64()), Some(0));
        assert_eq!(v.get("success_count").and_then(|x| x.as_i64()), Some(0));
        assert_eq!(
            v.get("total_input_tokens").and_then(|x| x.as_i64()),
            Some(0)
        );
    }

    #[tokio::test]
    async fn trend_and_daily_return_arrays() {
        let (_d, root) = temp_db();
        log_request(
            root.clone(),
            entry("gpt", "p1", "ch1", 200, 100, 500, 10, 20),
        )
        .await;
        let trend = query_trend(&root, 24).unwrap();
        assert!(trend.get("data").and_then(|x| x.as_array()).is_some());
        let daily = query_daily(&root, 7).unwrap();
        assert!(daily.get("data").and_then(|x| x.as_array()).is_some());
    }
}

/// 查某下游 key 今日(UTC)已用 token 总量（input+output+cache），用量限额用
pub fn today_tokens_for_key(root: &std::path::Path, key: &str) -> Result<i64, String> {
    ensure_ready(root)?;
    let conn = Connection::open(db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let today = chrono_now_secs_iso(); // 当前 ISO，取日期前缀
    let today_prefix = &today[..10.min(today.len())];
    let v: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(COALESCE(input_tokens,0)+COALESCE(output_tokens,0)
                +COALESCE(cache_read_tokens,0)+COALESCE(cache_creation_tokens,0)),0)
         FROM request_logs
         WHERE downstream_key = ?1 AND substr(ts,1,10) = ?2",
            params![key, today_prefix],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(v)
}

// ==================== 命名模型链运行时状态持久化（跨重启保留） ====================

/// 持久化一次模型健康样本（异步非阻塞）。退化与普通失败都写。
pub async fn persist_model_sample(
    root: std::path::PathBuf,
    channel_id: String,
    upstream_model: String,
    ok: bool,
    ttft_ms: u64,
    degeneration: bool,
) {
    let ts = chrono_now_secs_iso();
    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        ensure_ready(&root)?;
        let conn = Connection::open(db_path(&root)).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO model_health_samples (ts, channel_id, upstream_model, ok, ttft_ms, degeneration) VALUES (?1,?2,?3,?4,?5,?6)",
            params![ts, channel_id, upstream_model, if ok { 1 } else { 0 }, ttft_ms as i64, if degeneration { 1 } else { 0 }],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }).await;
    if let Ok(Err(e)) = res {
        sys_log("error", "model-health", &format!("写样本失败: {}", e));
    }
}

/// 读取最近的模型健康样本（重建内存状态用）。limit 每模型最多条数。
pub fn load_model_samples(
    root: &std::path::Path,
    per_model_limit: i64,
) -> Vec<(String, String, bool, u64, bool)> {
    if ensure_ready(root).is_err() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open(db_path(root)) else {
        return Vec::new();
    };
    if conn
        .busy_timeout(std::time::Duration::from_secs(5))
        .is_err()
    {
        return Vec::new();
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT channel_id, upstream_model, ok, ttft_ms, degeneration FROM (
            SELECT id, channel_id, upstream_model, ok, ttft_ms, degeneration,
                   ROW_NUMBER() OVER (PARTITION BY upstream_model ORDER BY id DESC) AS rn
            FROM model_health_samples
        ) WHERE rn <= ?1 ORDER BY id ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![per_model_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? != 0,
            row.get::<_, i64>(3)? as u64,
            row.get::<_, i64>(4)? != 0,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(v) => out.push(v),
            Err(_) => {}
        }
    }
    out
}

/// 持久化评分排序结果（跨重启保持动态顺序，直到重排间隔过期）。
pub async fn persist_scored_order(
    root: std::path::PathBuf,
    name: String,
    priority: i32,
    fingerprint: String,
    order: Vec<String>,
    updated_at: u64,
) {
    let order_json = serde_json::to_string(&order).unwrap_or_else(|_| "[]".into());
    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        ensure_ready(&root)?;
        let conn = Connection::open(db_path(&root)).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO route_scored_order (name, priority, fingerprint, order_json, updated_at) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(name, priority) DO UPDATE SET fingerprint=excluded.fingerprint, order_json=excluded.order_json, updated_at=excluded.updated_at",
            params![name, priority as i64, fingerprint, order_json, updated_at as i64],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }).await;
    if let Ok(Err(e)) = res {
        sys_log("error", "route-scored", &format!("写失败: {}", e));
    }
}

pub fn load_scored_order(root: &std::path::Path) -> Vec<(String, i32, String, Vec<String>, u64)> {
    if ensure_ready(root).is_err() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open(db_path(root)) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT name, priority, fingerprint, order_json, updated_at FROM route_scored_order",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let json: String = row.get(3)?;
        let order: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)? as i32,
            row.get::<_, String>(2)?,
            order,
            row.get::<_, i64>(4)? as u64,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(v) => out.push(v),
            Err(_) => {}
        }
    }
    out
}

/// 持久化一条路由决策。
pub async fn persist_route_decision(
    root: std::path::PathBuf,
    model: String,
    channel: String,
    reason: String,
    ttft_ms: Option<u64>,
    status: String,
) {
    let ts = chrono_now_secs_iso();
    let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        ensure_ready(&root)?;
        let conn = Connection::open(db_path(&root)).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO route_decisions (ts, model, channel, reason, ttft_ms, status) VALUES (?1,?2,?3,?4,?5,?6)",
            params![ts, model, channel, reason, ttft_ms.map(|v| v as i64), status],
        ).map_err(|e| e.to_string())?;
        // 只保留最近 500 条
        let _ = conn.execute("DELETE FROM route_decisions WHERE id NOT IN (SELECT id FROM route_decisions ORDER BY id DESC LIMIT 500)", []);
        Ok(())
    }).await;
    if let Ok(Err(e)) = res {
        sys_log("error", "route-decision", &format!("写失败: {}", e));
    }
}

pub fn load_route_decisions(
    root: &std::path::Path,
    limit: usize,
) -> Vec<(String, String, String, String, Option<u64>, String)> {
    if ensure_ready(root).is_err() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open(db_path(root)) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT ts, model, channel, reason, ttft_ms, status FROM route_decisions ORDER BY id DESC LIMIT ?1") else { return Vec::new(); };
    let Ok(rows) = stmt.query_map(params![limit as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<i64>>(4)?.map(|v| v as u64),
            row.get::<_, String>(5)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(v) => out.push(v),
            Err(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod runtime_persist_tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn model_samples_and_rotation_roundtrip() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        init_table(dir.path()).unwrap();
        // 样本
        persist_model_sample(
            dir.path().to_path_buf(),
            "ch1".into(),
            "gpt-x".into(),
            true,
            220,
            false,
        )
        .await;
        persist_model_sample(
            dir.path().to_path_buf(),
            "ch1".into(),
            "gpt-x".into(),
            false,
            0,
            true,
        )
        .await;
        let samples = load_model_samples(dir.path(), 100);
        assert_eq!(samples.len(), 2);
        assert!(samples
            .iter()
            .any(|(_, m, ok, ttft, deg)| m == "gpt-x" && *ok && *ttft == 220 && !*deg));
        assert!(samples
            .iter()
            .any(|(_, m, ok, ttft, deg)| m == "gpt-x" && !*ok && *ttft == 0 && *deg));
        // 评分排序
        persist_scored_order(
            dir.path().to_path_buf(),
            "coding".into(),
            100,
            "fp".into(),
            vec!["b".into(), "a".into()],
            1234,
        )
        .await;
        let scored = load_scored_order(dir.path());
        assert_eq!(scored.len(), 1);
        assert_eq!(scored[0].0, "coding");
        assert_eq!(scored[0].1, 100);
        assert_eq!(scored[0].3, vec!["b", "a"]);
        assert_eq!(scored[0].4, 1234);
        // 决策
        persist_route_decision(
            dir.path().to_path_buf(),
            "gpt-x".into(),
            "ch1".into(),
            "fallback".into(),
            Some(150),
            "ok".into(),
        )
        .await;
        let dec = load_route_decisions(dir.path(), 10);
        assert_eq!(dec.len(), 1);
        assert_eq!(dec[0].1, "gpt-x");
        assert_eq!(dec[0].2, "ch1");
        assert_eq!(dec[0].4, Some(150));
    }
}
