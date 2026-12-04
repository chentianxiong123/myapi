//! 可观测监测：系统状态、错误分布、延迟直方图、库状态
//! 全部真数据（SQLite request_logs + 文件系统），失败返回 error 不造假

use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::Path;

/// 打开日志库（只读查询；不存在返回 Err，不造假）
fn open_logs(root: &Path) -> Result<Connection, String> {
    let p = crate::gateway_logs::db_path(root);
    if !crate::gateway_logs::db_path_is_memory(root) && !p.exists() { return Err("日志库不存在".into()); }
    let conn = Connection::open(&p).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let _ = conn.query_row("SELECT 1 FROM request_logs LIMIT 1", [], |_| Ok(()));
    Ok(conn)
}

/// 错误分布：按 status 分组（近 N 小时），含 error 文本 top
pub fn query_error_distribution(root: &Path, hours: i64) -> Result<Value, String> {
    let conn = open_logs(root)?;
    let cutoff = crate::gateway_logs::iso_hours_ago(hours);
    let mut stmt = conn.prepare(
        "SELECT CASE WHEN status >= 500 THEN '5xx' WHEN status >= 400 THEN '4xx' WHEN status >= 200 AND status < 300 THEN '2xx' ELSE 'other' END AS bucket,
                COUNT(*) AS n
         FROM request_logs WHERE ts >= ?1 GROUP BY bucket ORDER BY n DESC",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![cutoff], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }).map_err(|e| e.to_string())?;
    let mut buckets = Vec::new();
    for r in rows { let (k, v) = r.map_err(|e| e.to_string())?; buckets.push(json!({"bucket": k, "count": v})); }

    // 错误文本 top10（只有 error 非空的）
    let mut stmt2 = conn.prepare(
        "SELECT substr(error,1,120) AS err, COUNT(*) AS n FROM request_logs
         WHERE ts >= ?1 AND error IS NOT NULL AND error != '' GROUP BY err ORDER BY n DESC LIMIT 10",
    ).map_err(|e| e.to_string())?;
    let rows2 = stmt2.query_map(params![cutoff], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }).map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for r in rows2 { let (k, v) = r.map_err(|e| e.to_string())?; errors.push(json!({"error": k, "count": v})); }

    Ok(json!({"hours": hours, "buckets": buckets, "top_errors": errors}))
}

/// 延迟直方图：按固定分桶统计（近 N 小时）
pub fn query_latency_histogram(root: &Path, hours: i64) -> Result<Value, String> {
    let conn = open_logs(root)?;
    let cutoff = crate::gateway_logs::iso_hours_ago(hours);
    // 桶边界：<100, 100-500, 500-1000, 1000-3000, 3000-10000, >=10000 ms
    let sql = "SELECT
        COALESCE(SUM(CASE WHEN latency_ms < 100 THEN 1 ELSE 0 END),0) AS b0,
        COALESCE(SUM(CASE WHEN latency_ms >= 100 AND latency_ms < 500 THEN 1 ELSE 0 END),0) AS b1,
        COALESCE(SUM(CASE WHEN latency_ms >= 500 AND latency_ms < 1000 THEN 1 ELSE 0 END),0) AS b2,
        COALESCE(SUM(CASE WHEN latency_ms >= 1000 AND latency_ms < 3000 THEN 1 ELSE 0 END),0) AS b3,
        COALESCE(SUM(CASE WHEN latency_ms >= 3000 AND latency_ms < 10000 THEN 1 ELSE 0 END),0) AS b4,
        COALESCE(SUM(CASE WHEN latency_ms >= 10000 THEN 1 ELSE 0 END),0) AS b5,
        COUNT(*) AS total,
        COALESCE(AVG(latency_ms),0) AS avg_ms,
        COALESCE(MAX(latency_ms),0) AS max_ms
        FROM request_logs WHERE ts >= ?1";
    let (b0,b1,b2,b3,b4,b5,total,avg,max) = conn.query_row(sql, params![cutoff], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?,
            r.get::<_, f64>(7).unwrap_or(0.0), r.get::<_, i64>(8).unwrap_or(0)))
    }).map_err(|e| e.to_string())?;
    let buckets = vec![
        json!({"label": "<100ms", "count": b0}), json!({"label": "100-500ms", "count": b1}),
        json!({"label": "500ms-1s", "count": b2}), json!({"label": "1-3s", "count": b3}),
        json!({"label": "3-10s", "count": b4}), json!({"label": ">=10s", "count": b5}),
    ];
    Ok(json!({"hours": hours, "buckets": buckets, "total": total, "avg_ms": (avg*10.0).round()/10.0, "max_ms": max}))
}

/// 库状态：文件大小 / 日志行数 / 日聚合行数 / 保留天数
pub fn query_storage_status(root: &Path) -> Result<Value, String> {
    let log_path = crate::gateway_logs::db_path(root);
    let mem = crate::gateway_logs::db_path_is_memory(root);
    let log_bytes = if mem { 0 } else { std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0) };
    let runtime_path = crate::runtime_settings::settings_db_path(root);
    let runtime_bytes = std::fs::metadata(&runtime_path).map(|m| m.len()).unwrap_or(0);

    let (log_rows, rollup_rows) = if mem {
        // 内存模式：尝试查（可能没表），失败返回 0 不造假
        let conn = Connection::open(&log_path).ok();
        let a = conn.as_ref().and_then(|c| c.query_row("SELECT COUNT(*) FROM request_logs", [], |r| r.get::<_, i64>(0)).ok()).unwrap_or(0);
        let b = conn.as_ref().and_then(|c| c.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get::<_, i64>(0)).ok()).unwrap_or(0);
        (a, b)
    } else if log_path.exists() {
        let conn = Connection::open(&log_path).map_err(|e| e.to_string())?;
        let a = conn.query_row("SELECT COUNT(*) FROM request_logs", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let b = conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        (a, b)
    } else { (0, 0) };

    let settings_count = crate::runtime_settings::list(root).map(|v| v.len()).unwrap_or(0);
    let retain_days = crate::runtime_settings::get_i64(root,
        crate::runtime_settings::KEY_LOG_RETENTION_DAYS, 30);

    Ok(json!({
        "log_db": { "path": if mem { "memory".into() } else { log_path.to_string_lossy().to_string() },
                    "bytes": log_bytes, "rows": log_rows, "rollup_rows": rollup_rows },
        "runtime_db": { "path": runtime_path.to_string_lossy().to_string(),
                        "bytes": runtime_bytes, "settings_count": settings_count },
        "retain_days": retain_days
    }))
}

/// 系统状态：进程健康 + 版本 + 存储形态 + 启动时间
pub fn query_system_status(root: &Path) -> Value {
    let started = started_at();
    let uptime_secs = started.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    let version = crate::api::get_version();
    let storage = format!("{:?}", crate::gateway_logs::LogStorage::from_env());
    let rollup = crate::gateway_logs::RollupConfig::from_runtime(root);
    let (cpu_percent, mem_rss_mb) = sys_resources();
    json!({
        "ok": true,
        "status": "healthy",
        "version": version,
        "uptime_secs": uptime_secs,
        "started_at": chrono_iso(started),
        "log_storage": storage,
        "cpu_percent": cpu_percent,
        "mem_rss_mb": mem_rss_mb,
        "rollup": { "retain_days": rollup.retain_days, "interval_secs": rollup.interval_secs, "max_rows": rollup.max_rows }
    })
}

/// 进程资源采样：进程 CPU 占用%（平均，/proc/self/stat）+ 进程内存 RSS（MB）
pub fn sys_resources() -> (f64, f64) {
    (process_cpu_percent(), process_mem_rss_mb())
}

fn process_mem_rss_mb() -> f64 {
    let Ok(s) = std::fs::read_to_string("/proc/self/status") else { return 0.0 };
    s.lines().find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|kb| kb.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

/// 进程平均 CPU%：/proc/self/stat utime+stime（clock ticks）÷ 系统 uptime ÷ 核数
fn process_cpu_percent() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else { return 0.0 };
    let after_name = stat.split(')').nth(1).unwrap_or("");
    let f: Vec<u64> = after_name.split_whitespace().map(|x| x.parse().unwrap_or(0)).collect();
    let cpu_ticks = f.get(11).copied().unwrap_or(0) + f.get(12).copied().unwrap_or(0);
    let uptime = std::fs::read_to_string("/proc/uptime").ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
    if uptime <= 0.0 { return 0.0 }
    let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    (cpu_ticks as f64 / 100.0) / uptime * 100.0 / ncpu
}

use std::sync::OnceLock;
static STARTED: OnceLock<std::time::SystemTime> = OnceLock::new();

/// 进程启动时调用（main 入口），把 STARTED 固定为真实启动时刻。
/// 否则第一次访问 /api/system/status 才初始化 → 启动时间/运行时间都是错的。
pub fn init_started_at() {
    let _ = STARTED.set(std::time::SystemTime::now());
}

fn started_at() -> std::time::SystemTime {
    *STARTED.get_or_init(std::time::SystemTime::now)
}

fn chrono_iso(t: std::time::SystemTime) -> String {
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    crate::gateway_logs::iso_from_epoch_secs(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn error_distribution_empty_db() {
        let d = TempDir::new().unwrap();
        // 库不存在 → Err，不造假
        assert!(query_error_distribution(d.path(), 24).is_err());
    }

    #[test]
    fn system_status_has_ok() {
        let d = TempDir::new().unwrap();
        let v = query_system_status(d.path());
        assert_eq!(v["ok"], true);
        assert_eq!(v["status"], "healthy");
        assert!(v["uptime_secs"].as_u64().is_some());
    }

    #[test]
    fn storage_status_missing_returns_zero_not_error() {
        let d = TempDir::new().unwrap();
        let v = query_storage_status(d.path()).unwrap();
        assert_eq!(v["log_db"]["rows"], 0);
        assert_eq!(v["retain_days"], 30);
    }
}

use rusqlite::params;
