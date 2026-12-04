//! OpenRouter 模型能力目录 —— 接入新模型时自动补全能力配置。
//!
//! 数据源：`https://openrouter.ai/api/v1/models`（公开目录，无需 key，单次请求 ~0.9s）。
//! 取用的字段（只取能力，不取定价）：
//! - `architecture.input_modalities` → 识图 / 文档 / 视频 / 音频输入
//! - `supported_parameters` → 思考（reasoning / reasoning_effort / include_reasoning）、
//!   工具调用、结构化输出等参数支持情况
//! - `context_length` → 上下文窗口
//! - `top_provider.max_completion_tokens` → 最大输出
//!
//! **忽略 pricing**：本项目只考虑免费模型，不做计费/成本核算。
//!
//! 本模块不依赖网关任何类型（低耦合）：只负责"查目录 → 返回能力描述"，
//! 由调用方（CLI / 面板 API）决定怎么落到配置里。
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// OpenRouter 公开模型目录
const API_URL: &str = "https://openrouter.ai/api/v1/models";
/// 本地缓存有效期（1 天）：目录变动很慢，没必要每次都拉
const CACHE_TTL_SECS: u64 = 24 * 3600;

/// 一个模型的能力描述（我们关心的部分）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCaps {
    /// 目录里的模型 id（形如 "qwen/qwen4-35b-a3b"）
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

/// 查找结果：命中哪个模型 + 能力
#[derive(Debug, Clone, Serialize)]
pub struct LookupResult {
    pub caps: ModelCaps,
    /// 数据来源（便于排查：缓存 / 远端）
    pub source: String,
}

// ---------------- OpenRouter 返回结构（只声明用到的字段，其余忽略）----------------

#[derive(Debug, Clone, Deserialize, Default)]
struct OrModel {
    id: String,
    name: Option<String>,
    context_length: Option<u64>,
    architecture: Option<Architecture>,
    supported_parameters: Option<Vec<String>>,
    top_provider: Option<TopProvider>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Architecture {
    #[serde(default)]
    input_modalities: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct TopProvider {
    max_completion_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OrCatalog {
    #[serde(default)]
    data: Vec<OrModel>,
}

impl OrModel {
    fn into_caps(self) -> ModelCaps {
        let input = self
            .architecture
            .as_ref()
            .map(|a| a.input_modalities.clone())
            .unwrap_or_default();
        let has_in = |k: &str| input.iter().any(|m| m == k);
        let params = self.supported_parameters.unwrap_or_default();
        let has_param = |k: &str| params.iter().any(|p| p == k);
        ModelCaps {
            id: self.id.clone(),
            name: self.name.unwrap_or_else(|| self.id.clone()),
            vision: has_in("image"),
            file: has_in("file"),
            video: has_in("video"),
            audio: has_in("audio"),
            thinking: has_param("reasoning") || has_param("reasoning_effort") || has_param("include_reasoning"),
            reasoning_effort: has_param("reasoning_effort"),
            include_reasoning: has_param("include_reasoning"),
            tools: has_param("tools") || has_param("tool_choice"),
            structured_output: has_param("response_format") || has_param("structured_outputs"),
            context_window: self.context_length.unwrap_or(0),
            max_output: self
                .top_provider
                .and_then(|t| t.max_completion_tokens)
                .unwrap_or(0),
        }
    }
}

// ---------------- 缓存 ----------------

fn cache_path() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache")
        });
    base.join("myapi").join("openrouter-models.json")
}

fn cache_is_fresh(path: &PathBuf) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    let Ok(modified) = meta.modified() else { return false };
    SystemTime::now()
        .duration_since(modified)
        .map(|d| d < Duration::from_secs(CACHE_TTL_SECS))
        .unwrap_or(false)
}

// ---------------- 拉取 + 解析 ----------------

/// 拉整个目录（带本地缓存）
pub async fn fetch_catalog() -> Result<Vec<ModelCaps>, String> {
    let path = cache_path();
    if cache_is_fresh(&path) {
        if let Ok(body) = std::fs::read_to_string(&path) {
            if let Ok(cat) = serde_json::from_str::<OrCatalog>(&body) {
                if !cat.data.is_empty() {
                    return Ok(cat.data.into_iter().map(|m| m.into_caps()).collect());
                }
            }
        }
    }
    let resp = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("myapi/1.0 (+openrouter model catalog)")
        .build()
        .map_err(|e| e.to_string())?
        .get(API_URL)
        .send()
        .await
        .map_err(|e| format!("GET {} 失败: {}", API_URL, e))?;
    if !resp.status().is_success() {
        return Err(format!("GET {} 失败: HTTP {}", API_URL, resp.status().as_u16()));
    }
    let body = resp.text().await.map_err(|e| e.to_string())?;
    let cat: OrCatalog =
        serde_json::from_str(&body).map_err(|e| format!("解析目录失败: {}", e))?;
    if cat.data.is_empty() {
        return Err("目录为空".to_string());
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, &body);
    Ok(cat.data.into_iter().map(|m| m.into_caps()).collect())
}

/// 查一个模型的能力。
/// 匹配顺序：完全相同的 id → id 后缀匹配（"agnes-3.0-flash" 命中 "vendor/agnes-3.0-flash"）→ 名字包含。
pub async fn lookup(query: &str) -> Result<LookupResult, String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err("模型 id 不能为空".to_string());
    }
    let catalog = fetch_catalog().await?;
    // 1) 精确 id
    if let Some(m) = catalog.iter().find(|m| m.id.to_lowercase() == q) {
        return Ok(LookupResult {
            caps: m.clone(),
            source: "openrouter:exact".to_string(),
        });
    }
    // 2) 后缀匹配（"/<query>"）
    if let Some(m) = catalog.iter().find(|m| {
        let id = m.id.to_lowercase();
        id.ends_with(&format!("/{}", q))
    }) {
        return Ok(LookupResult {
            caps: m.clone(),
            source: "openrouter:suffix".to_string(),
        });
    }
    // 3) 名字模糊
    let mut hits: Vec<&ModelCaps> = catalog
        .iter()
        .filter(|m| m.name.to_lowercase().contains(&q) || m.id.to_lowercase().contains(&q))
        .collect();
    hits.sort_by_key(|m| m.id.len());
    match hits.first() {
        Some(m) => Ok(LookupResult {
            caps: (*m).clone(),
            source: "openrouter:fuzzy".to_string(),
        }),
        None => Err(format!("目录里没有匹配 {} 的模型", query)),
    }
}

/// 模糊搜索模型 id（面板下拉用）
pub async fn search(prefix: &str) -> Result<Vec<String>, String> {
    let catalog = fetch_catalog().await?;
    let p = prefix.trim().to_lowercase();
    let mut out: Vec<String> = catalog
        .iter()
        .filter(|m| p.is_empty() || m.id.to_lowercase().contains(&p))
        .map(|m| m.id.clone())
        .collect();
    out.sort();
    out.truncate(50);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"data":[{
      "id":"qwen/qwen4-35b-a3b",
      "name":"Qwen: Qwen4 35B A3B",
      "context_length":1048576,
      "architecture":{"input_modalities":["text","image","video"],"output_modalities":["text"]},
      "pricing":{"prompt":"0.0001","completion":"0.0002"},
      "top_provider":{"context_length":1048576,"max_completion_tokens":65536,"is_moderated":false},
      "supported_parameters":["reasoning","reasoning_effort","include_reasoning","response_format","tools","tool_choice","temperature"]
    },{
      "id":"vendor/plain-text-model",
      "name":"Plain",
      "context_length":8192,
      "architecture":{"input_modalities":["text"],"output_modalities":["text"]},
      "supported_parameters":["temperature","max_tokens"]
    }]}"#;

    #[test]
    fn maps_openrouter_fields_to_capabilities() {
        let cat: OrCatalog = serde_json::from_str(SAMPLE).unwrap();
        let m = &cat.data[0];
        let c = m.clone().into_caps();
        assert!(c.vision, "image 输入 → vision");
        assert!(c.video);
        assert!(!c.file);
        assert!(c.thinking, "reasoning 参数 → thinking");
        assert!(c.reasoning_effort);
        assert!(c.include_reasoning);
        assert!(c.tools);
        assert!(c.structured_output);
        assert_eq!(c.context_window, 1048576);
        assert_eq!(c.max_output, 65536);
        assert_eq!(c.gateway_capabilities(), vec!["vision", "thinking"]);
    }

    #[test]
    fn plain_model_has_no_capabilities() {
        let cat: OrCatalog = serde_json::from_str(SAMPLE).unwrap();
        let c = cat.data[1].clone().into_caps();
        assert!(!c.vision && !c.thinking && !c.tools);
        assert_eq!(c.context_window, 8192);
        assert_eq!(c.max_output, 0);
        assert!(c.gateway_capabilities().is_empty());
    }

    #[test]
    fn ignores_pricing_fields() {
        // pricing 段存在也不能影响能力解析（项目不做计费）
        let cat: OrCatalog = serde_json::from_str(SAMPLE).unwrap();
        let c = cat.data[0].clone().into_caps();
        assert_eq!(c.max_output, 65536);
    }
}
