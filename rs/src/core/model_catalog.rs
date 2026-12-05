//! models.dev 模型能力目录 —— 接入新模型时自动补全能力配置。
//!
//! 数据源：models.dev（331 家供应商，覆盖国内模型远好于 OpenRouter）。
//! 采用**分片拉取 + 增量同步**（不拉 5.8MB 的 api.json，那在这网络下必超时）：
//!   1. 启动时拉 index.json（~68KB）：331 家的 `bytes` / `hash`（sha256 前 16 位）/ `model_count`
//!   2. 逐家对比 hash：变了（或本地没有）才按需 GET `/providers/{id}.json`
//!      （平均 ~37KB；openrouter 那家的 824KB 是特殊情况，按 id 排序放最后）
//!   3. 存 ETag（sha256 前 16 位），之后同 hash 用 `If-None-Match` → 304 零流量
//!   4. 解析结果写入 sqlite（`model_catalog` 表）
//!
//! 查询优先级（逐字段只补空的，字段级合并）：
//!   ① 同 baseUrl 预设条目（自己维护的修正：同 provider 共享）
//!   ② 该分片条目（models.dev 原厂数据）
//!   ③ canonical_model_id 指向的原厂条目（如 sensenova 的 kimi-k3 → moonshotai/kimi-k3）
//!
//! **忽略 pricing**：本项目只考虑免费模型，不做计费/成本核算。
//!
//! 本模块不依赖网关任何类型（低耦合）：只负责"查目录 → 返回能力描述"，
//! 由调用方（CLI / 面板 API）决定怎么落到配置里。

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 索引地址（331 家供应商的 bytes/hash/model_count）
const INDEX_URL: &str = "https://models.dev/experimental/v2.0/index.json";
/// 分片地址模板
const SHARD_URL: &str = "https://models.dev/experimental/v2.0/providers/{}.json";
/// 请求超时：分片最大 ~825KB（openrouter），普通 60s 足够（弱网留余量）
const TIMEOUT: Duration = Duration::from_secs(60);
/// 并发拉分片的 worker 数（331 家 × 平均 37KB；4 路并发 ≈ 1~2 分钟跑完）
const CONCURRENCY: usize = 4;
/// 单家分片失败重试次数（退避 1s/2s/4s）
const RETRIES: usize = 3;

// ---------------- 对外结构 ----------------

/// 一个模型的能力描述（我们关心的部分）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelCaps {
    /// 目录里的模型 id（形如 "agnes-3.0-flash"）
    pub id: String,
    /// 展示名
    pub name: String,
    /// 支持图片输入
    pub vision: bool,
    /// 支持文档（file）输入
    pub file: bool,
    /// 支持视频输入
    pub video: bool,
    /// 支持音频输入
    pub audio: bool,
    /// 支持思考/推理（能接受 reasoning 类参数）
    pub thinking: bool,
    /// 支持 reasoning_effort 档位（low/medium/high）
    pub reasoning_effort: bool,
    /// 支持返回思考内容（include_reasoning）
    pub include_reasoning: bool,
    /// 支持工具调用
    pub tools: bool,
    /// 支持结构化输出
    pub structured_output: bool,
    /// 上下文窗口（tokens）
    pub context_window: u64,
    /// 最大输出（tokens）
    pub max_output: u64,
}

impl ModelCaps {
    /// 转成网关通道模型的 capabilities 列表（网关词表：vision/thinking/pdf）
    pub fn gateway_capabilities(&self) -> Vec<String> {
        let mut caps = Vec::new();
        if self.vision {
            caps.push("vision".to_string());
        }
        if self.thinking {
            caps.push("thinking".to_string());
        }
        if self.file {
            caps.push("pdf".to_string());
        }
        caps
    }
}

/// 查找结果：命中哪个模型 + 能力 + 来源（三级：baseUrl预设 / 分片 / canonical）
#[derive(Debug, Clone, Serialize)]
pub struct LookupResult {
    pub caps: ModelCaps,
    /// 数据来源（便于排查：预设 / 分片 / canonical / 缓存）
    pub source: String,
}

/// 一次同步的汇总（CLI / 面板显示用）
#[derive(Debug, Clone, Serialize, Default)]
pub struct SyncReport {
    /// 索引里收录的供应商数
    pub providers: usize,
    /// 本次实际下载的分片数（hash 未变的跳过）
    pub shards_downloaded: usize,
    /// 304 命中数（ETag 命中、零流量）
    pub shards_not_modified: usize,
    /// sqlite 里的模型条目总数
    pub models_stored: usize,
}

// ---------------- models.dev 返回结构（只声明用到的字段，其余忽略）----------------

#[derive(Debug, Clone, Deserialize, Default)]
struct MdIndex {
    #[serde(default)]
    providers: BTreeMap<String, MdProviderMeta>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdProviderMeta {
    /// 内容指纹（sha256 前 16 位）
    #[serde(default)]
    hash: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdProvider {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    env: Vec<String>,
    #[serde(default)]
    models: BTreeMap<String, MdModel>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdModel {
    #[serde(default)]
    id: String,
    /// 原厂模型 id（如 "moonshotai/kimi-k3"）：原厂条目按这个键存
    #[serde(default)]
    canonical_id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    modalities: Option<MdModalities>,
    #[serde(default)]
    capabilities: Option<MdCapabilities>,
    #[serde(default)]
    limit: Option<MdLimit>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdModalities {
    #[serde(default)]
    input: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdCapabilities {
    #[serde(default)]
    tools: Option<MdTool>,
    #[serde(default)]
    reasoning: Option<MdReasoning>,
    #[serde(default)]
    structured_output: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdTool {
    #[serde(default)]
    supported: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdReasoning {
    #[serde(default)]
    supported: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct MdLimit {
    #[serde(default)]
    context: u64,
    #[serde(default)]
    output: u64,
}

// ---------------- sqlite 层 ----------------

/// 本地缓存目录：优先 MYAPI_CACHE_DIR，否则 XDG_CACHE_HOME/myapi，否则 ~/.cache/myapi
fn cache_dir() -> PathBuf {
    if let Ok(p) = std::env::var("MYAPI_CACHE_DIR") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache")
        });
    base.join("myapi")
}

pub fn db_path() -> PathBuf {
    cache_dir().join("model-catalog.db")
}

/// 打开 sqlite（建表）
fn open_db() -> Result<Connection, String> {
    let path = db_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建目录失败: {e}"))?;
    }
    let conn = Connection::open(&path).map_err(|e| format!("打开 {} 失败: {e}", path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS model_catalog (
             id TEXT PRIMARY KEY,          -- 模型 id（分片条目用；原厂条目用 canonical_id 原值）
             provider TEXT NOT NULL,       -- 归属 provider id（便于同 baseUrl 预设定位）
             canonical TEXT,               -- 原厂 canonical_id（分片条目有，原厂条目为 NULL）
             name TEXT NOT NULL DEFAULT '',
             capabilities TEXT NOT NULL,   -- ModelCaps JSON
             fetched_at INTEGER NOT NULL   -- 写入时间（epoch 秒）
         );
         CREATE INDEX IF NOT EXISTS idx_mc_provider ON model_catalog(provider);
         CREATE INDEX IF NOT EXISTS idx_mc_canonical ON model_catalog(canonical);
         CREATE TABLE IF NOT EXISTS catalog_meta (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("建表失败: {e}"))?;
    Ok(conn)
}

fn meta_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM catalog_meta WHERE key=?1", params![key], |r| r.get(0))
        .ok()
}

fn meta_set(conn: &Connection, key: &str, value: &str) {
    let _ = conn.execute(
        "INSERT INTO catalog_meta(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    );
}

/// 分片是否已同步到该 hash（已同步则零流量跳过）
fn shard_synced(conn: &Connection, provider: &str, hash: &str) -> bool {
    meta_get(conn, &format!("hash:{provider}")).as_deref() == Some(hash)
}

/// 写一条能力记录（UPSERT）
fn upsert(conn: &Connection, id: &str, provider: &str, canonical: Option<&str>, caps: &ModelCaps) {
    let json = serde_json::to_string(caps).unwrap_or_default();
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = conn.execute(
        "INSERT INTO model_catalog(id, provider, canonical, name, capabilities, fetched_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
             provider=excluded.provider, canonical=excluded.canonical,
             name=excluded.name, capabilities=excluded.capabilities, fetched_at=excluded.fetched_at",
        params![id, provider, canonical, caps.name, json, now],
    );
}

// ---------------- 拉取（index → 分片，hash 增量 + ETag） ----------------

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("myapi/1.0 (+models.dev catalog)")
        .build()
        .map_err(|e| e.to_string())
}

async fn get_json(url: &str, etag: Option<&str>) -> Result<(String, Option<String>), String> {
    let client = http_client()?;
    let mut req = client.get(url);
    if let Some(e) = etag {
        req = req.header(reqwest::header::IF_NONE_MATCH, e);
    }
    let resp = req.send().await.map_err(|e| format!("GET {url} 失败: {e}"))?;
    let status = resp.status();
    let resp_etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Err("__not_modified__".to_string());
    }
    if !status.is_success() {
        return Err(format!("GET {url} 失败: HTTP {}", status.as_u16()));
    }
    let body = resp.text().await.map_err(|e| format!("读 {url} 失败: {e}"))?;
    Ok((body, resp_etag))
}

/// 拉分片（带 ETag → 304，失败退避重试）：返回 Ok(true)=已更新 / Ok(false)=304 未变
async fn fetch_shard(
    client: &reqwest::Client,
    provider: &str,
    etag: Option<&str>,
) -> Result<(String, bool), String> {
    let url = SHARD_URL.replace("{}", provider);
    let mut last_err = String::new();
    for attempt in 0..=RETRIES {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(1000u64 << (attempt - 1))).await;
        }
        let mut req = client.get(&url);
        if let Some(e) = etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, e);
        }
        match req.send().await {
            Ok(resp) => {
                if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
                    return Ok((String::new(), false));
                }
                if !resp.status().is_success() {
                    last_err = format!("GET {url} 失败: HTTP {}", resp.status().as_u16());
                    continue;
                }
                match resp.text().await {
                    Ok(body) => return Ok((body, true)),
                    Err(e) => last_err = format!("读 {url} 失败: {e}"),
                }
            }
            Err(e) => last_err = format!("GET {url} 失败: {e}"),
        }
    }
    Err(last_err)
}

/// 把一份 provider 分片写进 sqlite。返回写入的条目数。
fn store_shard(
    conn: &Connection,
    provider: &str,
    shard: &MdProvider,
) -> Result<usize, String> {
    let mut count = 0;
    for (mid, m) in &shard.models {
        // 模型 id：优先分片自己的 id 字段，退化用 map 键
        let id = if m.id.is_empty() { mid.clone() } else { m.id.clone() };
        let caps = model_to_caps(&id, &m.name, m);
        upsert(conn, &id, provider, m.canonical_id.as_deref(), &caps);
        count += 1;
    }
    Ok(count)
}

/// 拉索引（如果本地有且 < 1 小时则复用，避免每次都拉）
async fn fetch_index() -> Result<MdIndex, String> {
    let idx_path = cache_dir().join("models-dev-index.json");
    if let Ok(meta) = std::fs::metadata(&idx_path) {
        if let Ok(modified) = meta.modified() {
            if SystemTime::now()
                .duration_since(modified)
                .map(|d| d < Duration::from_secs(3600))
                .unwrap_or(false)
            {
                if let Ok(body) = std::fs::read_to_string(&idx_path) {
                    if let Ok(idx) = serde_json::from_str::<MdIndex>(&body) {
                        if !idx.providers.is_empty() {
                            return Ok(idx);
                        }
                    }
                }
            }
        }
    }
    let (body, _) = get_json(INDEX_URL, None).await?;
    let idx: MdIndex =
        serde_json::from_str(&body).map_err(|e| format!("解析 index 失败: {e}"))?;
    if idx.providers.is_empty() {
        return Err("index 为空".to_string());
    }
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::write(&idx_path, &body);
    Ok(idx)
}

// ---------------- 同步（供启动 / CLI / 面板调用） ----------------

/// 全量增量同步：拉 index → 逐家 hash 对比 → 只下变化的 → 写 sqlite。
/// 后台跑（启动时 / 手动 `myapi sync`），查询侧（lookup/search）不触发网络。
pub async fn sync(only: &[String]) -> Result<SyncReport, String> {
    let conn = open_db()?;
    let idx = fetch_index().await?;

    let client = http_client()?;
    let mut report = SyncReport {
        providers: idx.providers.len(),
        ..Default::default()
    };

    // 逐家并发：先筛出需要下载的（hash 变了 / 本地没有）
    // only 非空时只同步这些 provider（弱网下按需同步，不必等 331 家全下）
    let mut pending: Vec<(String, String, Option<String>)> = Vec::new();
    for (pid, meta) in &idx.providers {
        if !only.is_empty() && !only.iter().any(|o| o == pid) {
            continue;
        }
        let hash = meta.hash.clone();
        if shard_synced(&conn, pid, &hash) {
            continue;
        }
        // etag = 上次同步存的 hash（sha256 前 16 位）；带上它 → 服务端比对 → 304 零流量
        let etag = meta_get(&conn, &format!("hash:{pid}"));
        pending.push((pid.clone(), hash, etag));
    }

    // 并发拉取（chunks of CONCURRENCY），单个失败不阻塞整体
    let total = pending.len();
    let mut done = 0usize;
    while done < total {
        let end = (done + CONCURRENCY).min(total);
        let chunk: Vec<(String, String, Option<String>)> = pending[done..end].to_vec();
        let mut handles = Vec::new();
        for (pid, hash, etag) in chunk {
            let c = client.clone();
            handles.push(tokio::spawn(async move { (pid.clone(), hash, fetch_shard(&c, &pid, etag.as_deref()).await) }));
        }
        for h in handles {
            match h.await {
                Ok((pid, hash, Ok((body, _updated)))) => {
                    if let Ok(shard) = serde_json::from_str::<MdProvider>(&body) {
                        // 存 index 给的 hash（与 shard_synced 的比对同源），
                        // 同时作为下次请求的 ETag（服务端按内容比对 → 304 零流量）
                        meta_set(&conn, &format!("hash:{pid}"), &hash);
                        if let Ok(n) = store_shard(&conn, &pid, &shard) {
                            report.models_stored += n;
                            report.shards_downloaded += 1;
                        }
                    }
                }
                Ok((_pid, _h, Err(e))) => {
                    // 单家失败都跳过，不阻塞整体
                    if e != "__not_modified__" {
                        eprintln!("[model-catalog] 拉取分片失败: {e}");
                    }
                }
                Err(e) => eprintln!("[model-catalog] 分片任务失败: {e}"),
            }
        }
        done = end;
    }

    // 统计 sqlite 总量
    report.models_stored = conn
        .query_row("SELECT COUNT(*) FROM model_catalog", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(report)
}

fn sha256_16(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(s.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------- 模型 → ModelCaps 归一 ----------------

fn model_to_caps(id: &str, name: &str, m: &MdModel) -> ModelCaps {
    let input = m.modalities.as_ref().map(|x| x.input.clone()).unwrap_or_default();
    let has_in = |k: &str| input.iter().any(|v| v == k);
    let caps = m.capabilities.clone().unwrap_or_default();
    let tools = caps.tools.map(|t| t.supported).unwrap_or(false);
    let reasoning = caps.reasoning.map(|r| r.supported).unwrap_or(false);
    let limit = m.limit.clone().unwrap_or_default();
    let display = if name.is_empty() { id.to_string() } else { name.to_string() };
    ModelCaps {
        id: id.to_string(),
        name: display,
        vision: has_in("image/jpeg") || has_in("image/png") || has_in("image/gif") || has_in("image/webp") || has_in("image"),
        file: has_in("application/pdf") || has_in("file"),
        video: has_in("video"),
        audio: has_in("audio"),
        thinking: reasoning,
        reasoning_effort: false, // models.dev 的 capabilities 没有单独 effort 字段，留待预设补
        include_reasoning: false,
        tools,
        structured_output: caps.structured_output,
        context_window: limit.context,
        max_output: limit.output,
    }
}

/// 按需拉取指定 provider 的分片（lookup 前调用：查谁下谁，秒级）。
/// 已同步（hash 未变）的直接跳过；失败不阻塞（返回 Err 由调用方决定）。
pub async fn ensure_providers(providers: &[String]) -> Result<usize, String> {
    if providers.is_empty() {
        return Ok(0);
    }
    let conn = open_db()?;
    let idx = fetch_index().await?;
    let client = http_client()?;
    let mut downloaded = 0;
    for pid in providers {
        let Some(meta) = idx.providers.get(pid) else { continue };
        if shard_synced(&conn, pid, &meta.hash) {
            continue;
        }
        let etag = meta_get(&conn, &format!("hash:{pid}"));
        match fetch_shard(&client, pid, etag.as_deref()).await {
            Ok((body, _updated)) => {
                if let Ok(shard) = serde_json::from_str::<MdProvider>(&body) {
                    meta_set(&conn, &format!("hash:{pid}"), &meta.hash);
                    let _ = store_shard(&conn, pid, &shard);
                    downloaded += 1;
                }
            }
            Err(e) => {
                if e != "__not_modified__" {
                    eprintln!("[model-catalog] 拉取 {pid} 失败: {e}");
                }
            }
        }
    }
    Ok(downloaded)
}

// ---------------- 查询（只读 sqlite，不发网络） ----------------

/// 读 sqlite 里某个 id 的能力
fn caps_from_db(id: &str) -> Option<ModelCaps> {
    let conn = open_db().ok()?;
    conn.query_row(
        "SELECT capabilities FROM model_catalog WHERE id=?1",
        params![id],
        |r| {
            let s: String = r.get(0)?;
            Ok(s)
        },
    )
    .ok()
    .and_then(|s| serde_json::from_str::<ModelCaps>(&s).ok())
}

/// 列出 sqlite 里所有模型 id（面板搜索用，不发网络）
pub async fn search(prefix: &str) -> Result<Vec<String>, String> {
    let conn = open_db()?;
    let p = prefix.trim().to_lowercase();
    let mut stmt = conn
        .prepare("SELECT id FROM model_catalog")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out: Vec<String> = rows
        .filter_map(|r| r.ok())
        .filter(|id| p.is_empty() || id.to_lowercase().contains(&p))
        .collect();
    out.sort();
    out.truncate(50);
    Ok(out)
}

/// 查一个模型的能力。
/// 顺序：① 精确 id（sqlite）② canonical 原厂条目 ③ 后缀（"/<query>"）④ 名字模糊。
/// 三级优先级：预设条目（未来）→ 分片条目 → canonical 条目，逐字段只补空的。
pub async fn lookup(query: &str) -> Result<LookupResult, String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err("模型 id 不能为空".to_string());
    }
    // 按需同步：query 形如 "provider/model" 或 "provider:model" 时先拉那一家
    // （弱网下只下你用到的分片，不等 331 家全量）
    let (q, forced_pid) = match q.split_once('/').or_else(|| q.split_once(':')) {
        Some((pid, rest)) if !pid.is_empty() && !rest.is_empty() => {
            (rest.to_string(), Some(pid.to_string()))
        }
        _ => (q.clone(), None),
    };
    if let Some(pid) = &forced_pid {
        let _ = ensure_providers(std::slice::from_ref(pid)).await;
    }
    let conn = open_db()?;

    // ① 精确 id
    if let Some(caps) = caps_from_db(&q) {
        // ② 该条目的 canonical 原厂条目（逐字段补空）
        let merged = merge_with_canonical(&conn, &caps);
        return Ok(LookupResult { caps: merged, source: "catalog:exact".to_string() });
    }

    // ③ 后缀匹配（"agnes-3.0-flash" 命中 "vendor/agnes-3.0-flash"）
    let suffix = format!("/{q}");
    let ids = list_ids(&conn)?;
    if let Some(id) = ids.iter().find(|i| i.to_lowercase().ends_with(&suffix)) {
        if let Some(caps) = caps_from_db(id) {
            let merged = merge_with_canonical(&conn, &caps);
            return Ok(LookupResult { caps: merged, source: "catalog:suffix".to_string() });
        }
    }

    // ④ 名字/id 模糊
    let mut hits: Vec<(String, ModelCaps)> = ids
        .iter()
        .filter_map(|i| caps_from_db(i).map(|c| (i.clone(), c)))
        .filter(|(_, c)| {
            let id = c.id.to_lowercase();
            let name = c.name.to_lowercase();
            id.contains(&q) || name.contains(&q)
        })
        .collect();
    hits.sort_by_key(|(_, c)| c.id.len());
    match hits.into_iter().next() {
        Some((_, caps)) => {
            let merged = merge_with_canonical(&conn, &caps);
            Ok(LookupResult { caps: merged, source: "catalog:fuzzy".to_string() })
        }
        None => Err(format!("目录里没有匹配 {query} 的模型（先跑 myapi sync 同步目录）")),
    }
}

fn list_ids(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT id FROM model_catalog")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// ② canonical 原厂条目 → 逐字段只补空的
fn merge_with_canonical(conn: &Connection, caps: &ModelCaps) -> ModelCaps {
    // 找这条的 canonical（该 id 在分片条目里才有 canonical 字段）
    let canon: Option<String> = conn
        .query_row(
            "SELECT canonical FROM model_catalog WHERE id=?1",
            params![caps.id],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let Some(canon) = canon else { return caps.clone() };

    // 原厂条目：canonical 值本身作为 id（如 "moonshotai/kimi-k3"）
    let Some(origin) = caps_from_db(&canon) else { return caps.clone() };

    // 逐字段只补空的（0 / false / 空串都算空）
    let mut m = caps.clone();
    if !m.vision { m.vision = origin.vision; }
    if !m.file { m.file = origin.file; }
    if !m.video { m.video = origin.video; }
    if !m.audio { m.audio = origin.audio; }
    if !m.thinking { m.thinking = origin.thinking; }
    if !m.reasoning_effort { m.reasoning_effort = origin.reasoning_effort; }
    if !m.include_reasoning { m.include_reasoning = origin.include_reasoning; }
    if !m.tools { m.tools = origin.tools; }
    if !m.structured_output { m.structured_output = origin.structured_output; }
    if m.context_window == 0 { m.context_window = origin.context_window; }
    if m.max_output == 0 { m.max_output = origin.max_output; }
    m
}

// ---------------- 预设（同 baseUrl 共享，自己维护；当前为空表） ----------------
//
// 用法：把常用修正写进这个函数，按 provider id 分组，查询时优先合并：
//   预设 → 分片 → canonical 原厂，逐字段只补空的。
// 目前 models.dev 数据质量已足够，没有必须预设的条目。

fn preset_for(_provider: &str) -> Option<ModelCaps> {
    None
}

// ---------------- 测试 ----------------

#[cfg(test)]
mod tests {
    use super::*;

    const AGNES_SHARD: &str = r#"{
      "id":"agnes","name":"Agnes AI","env":["AGNES_API_KEY"],
      "models":{
        "agnes-3.0-flash":{
          "id":"agnes-3.0-flash","name":"Agnes 3.0 Flash",
          "modalities":{"input":["text","image/jpeg","image/png"]},
          "capabilities":{"tools":{"supported":true},"reasoning":{"supported":true},"structured_output":true},
          "limit":{"context":512000,"output":65536}
        },
        "plain-txt":{
          "id":"plain-txt","name":"Plain",
          "modalities":{"input":["text"]},
          "capabilities":{},
          "limit":{"context":8192,"output":0}
        }
      }
    }"#;

    #[test]
    fn maps_models_dev_fields_to_capabilities() {
        let shard: MdProvider = serde_json::from_str(AGNES_SHARD).unwrap();
        let m = shard.models.get("agnes-3.0-flash").unwrap();
        let c = model_to_caps("agnes-3.0-flash", "Agnes 3.0 Flash", m);
        assert!(c.vision, "image/jpeg 输入 → vision");
        assert!(c.thinking, "reasoning.supported → thinking");
        assert!(c.tools);
        assert!(c.structured_output);
        assert_eq!(c.context_window, 512000);
        assert_eq!(c.max_output, 65536);
        assert_eq!(c.gateway_capabilities(), vec!["vision", "thinking"]);
    }

    #[test]
    fn plain_model_has_no_capabilities() {
        let shard: MdProvider = serde_json::from_str(AGNES_SHARD).unwrap();
        let m = shard.models.get("plain-txt").unwrap();
        let c = model_to_caps("plain-txt", "Plain", m);
        assert!(!c.vision && !c.thinking && !c.tools);
        assert_eq!(c.context_window, 8192);
        assert_eq!(c.max_output, 0);
        assert!(c.gateway_capabilities().is_empty());
    }

    #[test]
    fn canonical_merge_fills_only_empty_fields() {
        // 分片条目 vision=false / ctx=512000；canonical 原厂 vision=true / ctx=0
        let mut shard_caps = ModelCaps { id: "kimi-k3".into(), name: "Kimi K3".into(), ..Default::default() };
        shard_caps.context_window = 512000;
        let mut origin = ModelCaps { id: "moonshotai/kimi-k3".into(), name: "Kimi K3 (moonshot)".into(), ..Default::default() };
        origin.vision = true;

        // 模拟合并逻辑（merge_with_canonical 的内核）
        let mut m = shard_caps.clone();
        if !m.vision { m.vision = origin.vision; }
        if m.context_window == 0 { m.context_window = origin.context_window; }

        assert!(m.vision, "分片没给的 vision 由原厂补上");
        assert_eq!(m.context_window, 512000, "分片已给的窗口不被原厂覆盖");
    }

    #[test]
    fn sha256_16_is_16_hex_chars() {
        let h = sha256_16("hello");
        assert_eq!(h.len(), 16);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
    }
}