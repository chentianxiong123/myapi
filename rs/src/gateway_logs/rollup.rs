//! 日志日聚合 + 保留裁剪
//!
//! 三层存储：
//!   - request_logs（明细）：每次请求一行，保留 N 天
//!   - usage_daily_rollups（日聚合）：超期明细聚合到这里，按 (date, provider, model, request_model) 分组
//!   - 查询层：新数据查明细、旧数据查 rollup，智能合并（明细已 rollup 的日期不重复计）
//!
//! rollup_and_prune 关键点（抄 cc-switch）：
//!   - 本地午夜对齐：cutoff 取 (now - retain_days) 的次日 0 点，保证 rollup 行是完整一天
//!   - SAVEPOINT 原子：聚合+删除一个事务，失败回滚
//!   - 聚合用 INSERT OR REPLACE + LEFT JOIN 合并已有 rollup（幂等，可重复跑）

use rusqlite::{params, Connection};
use std::path::Path;

/// rollup 配置（环境变量可调，0=禁用对应半）
#[derive(Debug, Clone)]
pub struct RollupConfig {
    /// 明细保留天数（超期聚合+删除）
    pub retain_days: i64,
    /// 单次 rollup 最大处理行数（防一次删太多卡住；0=不限）
    pub max_rows: usize,
    /// 周期 rollup 间隔秒（默认 3600=1 小时；0=禁用周期任务，仅启动时跑一次）
    pub interval_secs: u64,
}

impl Default for RollupConfig {
    fn default() -> Self {
        Self { retain_days: 30, max_rows: 50_000, interval_secs: 3600 }
    }
}

impl RollupConfig {
    /// 从环境变量读（兼容旧部署）：
    ///   MYAPI_LOG_RETENTION_DAYS（默认 30）
    ///   MYAPI_LOG_MAX_ROWS（默认 50000）
    ///   MYAPI_LOG_ROLLUP_INTERVAL_SECS（默认 3600，0=禁用周期）
    pub fn from_env() -> Self {
        let retain_days = std::env::var("MYAPI_LOG_RETENTION_DAYS")
            .ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or(30);
        let max_rows = std::env::var("MYAPI_LOG_MAX_ROWS")
            .ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(50_000);
        let interval_secs = std::env::var("MYAPI_LOG_ROLLUP_INTERVAL_SECS")
            .ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(3600);
        Self { retain_days, max_rows, interval_secs }
    }

    /// 从运行时 settings 表读（混合方案：DB 优先，env 兜底）。
    /// 前端 Config 页改 DB 后，重启生效（周期任务运行时读初值）。
    pub fn from_runtime(root: &std::path::Path) -> Self {
        use crate::runtime_settings as rs;
        let env = Self::from_env(); // env 作为兜底默认
        let retain_days = rs::get(root, rs::KEY_LOG_RETENTION_DAYS)
            .and_then(|s| s.parse::<i64>().ok()).unwrap_or(env.retain_days);
        let max_rows = rs::get(root, rs::KEY_LOG_MAX_ROWS)
            .and_then(|s| s.parse::<usize>().ok()).unwrap_or(env.max_rows);
        let interval_secs = rs::get(root, rs::KEY_ROLLUP_INTERVAL_SECS)
            .and_then(|s| s.parse::<u64>().ok()).unwrap_or(env.interval_secs);
        Self { retain_days, max_rows, interval_secs }
    }
}

/// 建 rollup 表（幂等，init_table 时调）
pub(crate) fn init_rollup_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS usage_daily_rollups (
            date TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            request_model TEXT NOT NULL DEFAULT '',
            request_count INTEGER NOT NULL DEFAULT 0,
            success_count INTEGER NOT NULL DEFAULT 0,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
            total_latency_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (date, provider, model, request_model)
        );
        CREATE INDEX IF NOT EXISTS idx_rollup_date ON usage_daily_rollups(date);",
    ).map_err(|e| e.to_string())
}

/// 本地午夜对齐 cutoff：返回 (now - retain_days) 次日 0 点的 UTC 秒时间戳。
/// 本地时区用 UTC+8（Asia/Shanghai，用户时区）近似——个人网关单机单时区够用。
/// 注：不引 chrono，手算；对齐到次日 0 点保证 rollup 行是完整本地日。
fn local_midnight_cutoff(now_secs: i64, retain_days: i64) -> i64 {
    const TZ_OFFSET: i64 = 8 * 3600; // UTC+8
    let local = now_secs + TZ_OFFSET;
    let local_day = local.div_euclid(86400); // 本地日序号
    let target_day = local_day - retain_days;
    // target_day 的次日 0 点（本地）→ 转回 UTC 秒
    let next_local_midnight = (target_day + 1) * 86400;
    next_local_midnight - TZ_OFFSET
}

/// UTC 日期字符串 YYYY-MM-DD（ts 是 UTC ISO，字符串比较必须用 UTC 日期，
/// 否则 UTC+8 的 00:00-08:00 会把"本地今天"的日志误判为超期）
fn utc_date(ts: i64) -> String {
    let days = ts.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// 本地日期字符串 YYYY-MM-DD（UTC+8）——仅用于给前端显示日聚合的 since 边界
fn local_date(ts: i64) -> String {
    const TZ_OFFSET: i64 = 8 * 3600;
    let local = ts + TZ_OFFSET;
    let days = local.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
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

/// 聚合超期明细到 rollup 并删除。
/// 返回删除的明细行数。retain_days=0 时直接返回 0（禁用）。
pub fn rollup_and_prune(root: &Path, cfg: &RollupConfig) -> Result<u64, String> {
    if cfg.retain_days <= 0 { return Ok(0); }
    let conn = Connection::open(super::db_path(root)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let cutoff = local_midnight_cutoff(now, cfg.retain_days);
    let cutoff_date = utc_date(cutoff);

    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM request_logs WHERE ts < ?1",
        params![cutoff_date], |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if count == 0 { return Ok(0); }

    // SAVEPOINT 原子：聚合+删除
    conn.execute_batch("SAVEPOINT rollup_prune;").map_err(|e| e.to_string())?;
    let result = (|| -> Result<u64, String> {
        // 聚合：按 (date, provider, model, request_model) 分组，LEFT JOIN 合并已有 rollup
        // request_model 归一：NULL → ''
        conn.execute(
            "INSERT OR REPLACE INTO usage_daily_rollups
                (date, provider, model, request_model, request_count, success_count,
                 input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_latency_ms)
             SELECT
                substr(l.ts,1,10) AS d,
                l.provider, l.model, COALESCE(l.request_model,'') AS rm,
                COALESCE(old.request_count,0) + COUNT(*),
                COALESCE(old.success_count,0) + SUM(CASE WHEN l.status < 400 THEN 1 ELSE 0 END),
                COALESCE(old.input_tokens,0) + COALESCE(SUM(l.input_tokens),0),
                COALESCE(old.output_tokens,0) + COALESCE(SUM(l.output_tokens),0),
                COALESCE(old.cache_read_tokens,0) + COALESCE(SUM(l.cache_read_tokens),0),
                COALESCE(old.cache_creation_tokens,0) + COALESCE(SUM(l.cache_creation_tokens),0),
                COALESCE(old.total_latency_ms,0) + COALESCE(SUM(l.latency_ms),0)
             FROM request_logs l
             LEFT JOIN usage_daily_rollups old
               ON old.date = substr(l.ts,1,10) AND old.provider = l.provider
              AND old.model = l.model AND old.request_model = COALESCE(l.request_model,'')
             WHERE l.ts < ?1
             GROUP BY d, l.provider, l.model, rm",
            params![cutoff_date],
        ).map_err(|e| format!("Rollup 聚合失败: {}", e))?;

        // 删除已聚合明细
        let deleted = conn.execute(
            "DELETE FROM request_logs WHERE ts < ?1",
            params![cutoff_date],
        ).map_err(|e| format!("裁剪明细失败: {}", e))?;

        // system_logs / model_health_samples 无日聚合，直接按同保留期裁剪（防无限增长）
        let _ = conn.execute(
            "DELETE FROM system_logs WHERE ts < ?1",
            params![cutoff_date],
        );
        let _ = conn.execute(
            "DELETE FROM model_health_samples WHERE ts < ?1",
            params![cutoff_date],
        );
        Ok(deleted as u64)
    })();

    match result {
        Ok(n) => {
            conn.execute_batch("RELEASE rollup_prune;").map_err(|e| e.to_string())?;
            Ok(n)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO rollup_prune;");
            let _ = conn.execute_batch("RELEASE rollup_prune;");
            Err(e)
        }
    }
}

/// 合并查询：明细 + rollup，按日期范围返回每日聚合。
/// 明细已 rollup 的日期不重复计（明细 ts >= cutoff_date 才查，rollup 全查）。
/// 返回 Vec<(date, requests, success, input, output, cache_read, cache_creation)>。
pub(crate) fn query_daily_merged(
    conn: &Connection,
    days: u32,
    cutoff_date: &str,
) -> Result<Vec<(String, i64, i64, i64, i64, i64, i64)>, String> {
    // 明细：只查 cutoff_date 之后的（旧的已 rollup）
    let mut stmt = conn.prepare(
        "SELECT substr(ts,1,10) AS day, COUNT(*),
                SUM(CASE WHEN status < 400 THEN 1 ELSE 0 END),
                COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0)
         FROM request_logs WHERE substr(ts,1,10) >= ?1
         GROUP BY day",
    ).map_err(|e| e.to_string())?;
    let detail = stmt.query_map(params![cutoff_date], |row| {
        Ok((
            row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?, row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?, row.get::<_, i64>(6)?,
        ))
    }).map_err(|e| e.to_string())?;

    // rollup：全查（再按 days 过滤）
    let since = local_date(
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64).unwrap_or(0) - (days as i64) * 86400
    );
    let mut stmt2 = conn.prepare(
        "SELECT date, request_count, success_count, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens
         FROM usage_daily_rollups WHERE date >= ?1",
    ).map_err(|e| e.to_string())?;
    let rollup = stmt2.query_map(params![since], |row| {
        Ok((
            row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?, row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?, row.get::<_, i64>(6)?,
        ))
    }).map_err(|e| e.to_string())?;

    // 合并（date 为 key，rollup 优先，明细补充同日不重复的部分——cutoff 后明细与 rollup 日期不重叠）
    use std::collections::BTreeMap;
    let mut map: BTreeMap<String, (i64, i64, i64, i64, i64, i64)> = BTreeMap::new();
    for r in rollup {
        let (d, req, succ, inp, out, cr, cc) = r.map_err(|e| e.to_string())?;
        map.insert(d, (req, succ, inp, out, cr, cc));
    }
    for r in detail {
        let (d, req, succ, inp, out, cr, cc) = r.map_err(|e| e.to_string())?;
        let e = map.entry(d).or_insert((0, 0, 0, 0, 0, 0));
        e.0 += req; e.1 += succ; e.2 += inp; e.3 += out; e.4 += cr; e.5 += cc;
    }
    Ok(map.into_iter().map(|(d, v)| (d, v.0, v.1, v.2, v.3, v.4, v.5)).collect())
}

/// 合并查询 summary：明细 + rollup 的总计。
pub(crate) fn query_summary_merged(conn: &Connection, cutoff_date: &str) -> Result<(i64, i64, i64, i64, i64, i64, i64), String> {
    // rollup 总计
    let rollup = conn.query_row(
        "SELECT COALESCE(SUM(request_count),0), COALESCE(SUM(success_count),0),
                COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0),
                COALESCE(SUM(total_latency_ms),0)
         FROM usage_daily_rollups",
        [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?)),
    ).map_err(|e| e.to_string())?;
    // 明细（cutoff 之后）
    let detail = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN status<400 THEN 1 ELSE 0 END),0),
                COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0),
                COALESCE(SUM(latency_ms),0)
         FROM request_logs WHERE substr(ts,1,10) >= ?1",
        params![cutoff_date], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?)),
    ).map_err(|e| e.to_string())?;
    Ok((
        rollup.0 + detail.0, rollup.1 + detail.1,
        rollup.2 + detail.2, rollup.3 + detail.3,
        rollup.4 + detail.4, rollup.5 + detail.5,
        rollup.6 + detail.6,
    ))
}

/// 当前 cutoff_date（明细/rollup 分界：早于这天的明细已 rollup）
pub fn cutoff_date_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let cfg = RollupConfig::from_env();
    utc_date(local_midnight_cutoff(now, cfg.retain_days))
}

/// 日志存储形态（用户要求两种）：
///   - File：裸盘 SQLite（默认，持久化，重启不丢）
///   - Memory：内存 SQLite（:memory:，重启即失，速度快，适合测试/临时）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStorage {
    File,
    Memory,
}

impl LogStorage {
    /// 从环境变量读（MYAPI_LOG_STORAGE=memory|file，默认 file）
    pub fn from_env() -> Self {
        match std::env::var("MYAPI_LOG_STORAGE").as_deref() {
            Ok("memory") | Ok("Memory") | Ok("MEMORY") => LogStorage::Memory,
            _ => LogStorage::File,
        }
    }
}

/// 启动周期 rollup 后台任务（tokio 定时）。
/// interval_secs=0 时不启动（仅 main 启动时跑一次）。
/// 任务内每 interval 秒调 rollup_and_prune，失败仅打日志不 panic。
pub fn spawn_periodic_rollup(root: std::path::PathBuf, cfg: RollupConfig) {
    if cfg.interval_secs == 0 {
        crate::gateway_logs::sys_log("info", "rollup", "周期 rollup 已禁用（interval=0）");
        return;
    }
    let interval = std::time::Duration::from_secs(cfg.interval_secs);
    let retain_days = cfg.retain_days;
    let interval_secs = cfg.interval_secs;
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let root = root.clone();
            let cfg = cfg.clone();
            let res = tokio::task::spawn_blocking(move || rollup_and_prune(&root, &cfg)).await;
            match res {
                Ok(Ok(n)) if n > 0 => crate::gateway_logs::sys_log("info", "rollup", &format!("裁剪 {} 条超期明细", n)),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => crate::gateway_logs::sys_log("error", "rollup", &format!("失败: {}", e)),
                Err(e) => crate::gateway_logs::sys_log("error", "rollup", &format!("task join 失败: {}", e)),
            }
        }
    });
    crate::gateway_logs::sys_log("info", "rollup", &format!("已启动（间隔 {}s，保留 {}d）", interval_secs, retain_days));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_db() -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        super::super::init_table(dir.path()).unwrap();
        let root = dir.path().to_path_buf();
        (dir, root)
    }

    fn insert_log(conn: &Connection, ts: &str, model: &str, provider: &str, status: i64, in_tok: i64, out_tok: i64) {
        conn.execute(
            "INSERT INTO request_logs (ts, model, provider, channel, status, latency_ms, ttft_ms, input_tokens, output_tokens)
             VALUES (?1,?2,?3,'ch',?4,100,50,?5,?6)",
            params![ts, model, provider, status, in_tok, out_tok],
        ).unwrap();
    }

    #[test]
    fn cutoff_aligned_to_local_midnight() {
        // now = 2026-04-16 14:32:17 UTC+8 → retain 30 → target 2026-03-17 → cutoff 2026-03-18 00:00 本地
        let now = 1_776_000_000; // 任意
        let cutoff = local_midnight_cutoff(now, 30);
        // cutoff 应该是某本地日 0 点（UTC+8），转回 UTC 秒 % 86400 == 16*3600 (因为 UTC+8 0点 = UTC 16点)
        assert_eq!(cutoff.rem_euclid(86400), 16 * 3600);
    }

    #[test]
    fn cutoff_date_uses_utc_date_not_local_date() {
        // 北京时间 2026-11-30 00:02 → UTC 2026-11-29 16:02
        // retain_days=1 → cutoff 为本地 11-30 00:00 = UTC 11-29 16:00
        // cutoff_date 必须是 UTC 日期 "2026-11-29"（否则本地日期 "2026-11-30" 会把今天日志误裁）
        let utc_2026_11_29_16_02 = 1_795_968_120i64; // 2026-11-29T16:02:00Z
        let cutoff = local_midnight_cutoff(utc_2026_11_29_16_02, 1);
        assert_eq!(utc_date(cutoff), "2026-11-29");
        assert_eq!(local_date(cutoff), "2026-11-30"); // 本地日期不同，正是 bug 根源
        // 今天日志 ts（UTC）字符串比较：不应被 cutoff_date 裁掉
        let today_ts = super::super::iso_from_epoch_secs(utc_2026_11_29_16_02);
        assert!(today_ts.as_str() >= utc_date(cutoff).as_str());
    }

    #[test]
    fn log_storage_default_is_file() {
        // 默认（测试环境通常无 MYAPI_LOG_STORAGE）应为 File
        // 注：不 mutate env（edition 2024 unsafe + 并行竞争），只验证默认分支
        assert_eq!(LogStorage::from_env(), LogStorage::File);
    }

    #[test]
    fn rollup_prunes_old_and_aggregates() {
        let (_d, root) = temp_db();
        let conn = Connection::open(super::super::db_path(&root)).unwrap();
        // 插一条 60 天前的（会被 rollup）、一条今天的（保留）
        insert_log(&conn, "2026-01-01T00:00:00Z", "gpt", "p1", 200, 10, 20);
        insert_log(&conn, "2026-11-29T10:00:00Z", "gpt", "p1", 200, 5, 5);
        let cfg = RollupConfig { retain_days: 30, max_rows: 0, ..Default::default() };
        let deleted = rollup_and_prune(&root, &cfg).unwrap();
        assert_eq!(deleted, 1); // 旧的被删
        // rollup 表有 1 行
        let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get(0)).unwrap();
        assert_eq!(cnt, 1);
        // 明细剩 1 条（今天的）
        let cnt2: i64 = conn.query_row("SELECT COUNT(*) FROM request_logs", [], |r| r.get(0)).unwrap();
        assert_eq!(cnt2, 1);
    }

    #[test]
    fn rollup_idempotent_twice() {
        let (_d, root) = temp_db();
        let conn = Connection::open(super::super::db_path(&root)).unwrap();
        insert_log(&conn, "2026-01-01T00:00:00Z", "gpt", "p1", 200, 10, 20);
        let cfg = RollupConfig { retain_days: 30, max_rows: 0, ..Default::default() };
        rollup_and_prune(&root, &cfg).unwrap();
        // 第二次跑：明细已空，不重复聚合
        let deleted2 = rollup_and_prune(&root, &cfg).unwrap();
        assert_eq!(deleted2, 0);
        let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |r| r.get(0)).unwrap();
        assert_eq!(cnt, 1); // 仍 1 行，没翻倍
    }

    #[test]
    fn merged_summary_counts_rollup_plus_detail() {
        let (_d, root) = temp_db();
        let conn = Connection::open(super::super::db_path(&root)).unwrap();
        insert_log(&conn, "2026-01-01T00:00:00Z", "gpt", "p1", 200, 10, 20); // 旧→rollup
        insert_log(&conn, "2026-11-29T10:00:00Z", "gpt", "p1", 200, 5, 5);   // 新→明细
        let cfg = RollupConfig { retain_days: 30, max_rows: 0, ..Default::default() };
        rollup_and_prune(&root, &cfg).unwrap();
        let cutoff = utc_date(local_midnight_cutoff(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64, 30));
        let (total, succ, inp, out, _cr, _cc, _lat) = query_summary_merged(&conn, &cutoff).unwrap();
        assert_eq!(total, 2); // 1 rollup + 1 明细
        assert_eq!(succ, 2);
        assert_eq!(inp, 15); // 10 + 5
        assert_eq!(out, 25); // 20 + 5
    }
}
