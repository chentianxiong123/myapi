//! 中央配置（对应 core/config.py）：加载 myapi-config.yaml + 默认值
use super::ir::{ModelIR, ProviderIR};
use serde::{Deserialize, Serialize};
use serde_yaml::Value as YValue;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 项目根：crate 可能在子目录（如 rs/），config/scripts/web 在项目根。
/// 探测顺序：环境变量 MYAPI_SYNC_ROOT > CARGO_MANIFEST_DIR 祖先链 >
/// 可执行文件旁（分发形态：二进制与 config/scripts 同目录）> 回退 CARGO_MANIFEST_DIR。
pub fn project_root() -> PathBuf {
    if let Ok(p) = std::env::var("MYAPI_SYNC_ROOT") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return pb;
        }
    }
    let m = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut cands: Vec<PathBuf> = vec![m.clone()];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.to_path_buf());
        }
    }
    for c in cands {
        for d in c.ancestors() {
            if d.join("config").join("myapi-config.yaml").exists() || d.join("scripts").is_dir() {
                return d.to_path_buf();
            }
        }
    }
    m
}
pub fn default_config_path() -> PathBuf {
    if let Ok(p) = std::env::var("MYAPI_SYNC_CONFIG") {
        PathBuf::from(p)
    } else {
        project_root().join("config").join("myapi-config.yaml")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CPASettings {
    #[serde(default = "def_base_url")]
    pub base_url: String,
    #[serde(default = "def_api_key")]
    pub api_key: String,
    #[serde(default = "def_provider_id")]
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_models: Vec<String>,
    #[serde(default = "def_ctx")]
    pub context_window: u64,
    #[serde(default = "def_max")]
    pub max_tokens: u32,
    #[serde(default = "def_auto")]
    pub auto_compact_token_limit: u64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub model_overrides: HashMap<String, YValue>,
    #[serde(default = "def_input_modes")]
    pub default_input_modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_models: Vec<String>,
    /// 要同步给客户端的命名链名（model_routes 的键）。声明后适配器只注入这些链名，
    /// 不再注入 auto/pro/flash 档位或上游真实模型名；为空则回退注入上游模型 id。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_routes: Vec<String>,
    /// response 协议链的链名（protocol=response 的链）；同步时单独成 provider，与 chat 不混用。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_routes_response: Vec<String>,
}
fn def_base_url() -> String { "http://YOUR_MYAPI_IP:18345/v1".into() }
fn def_api_key() -> String { "YOUR_MYAPI_API_KEY".into() }
fn def_provider_id() -> String { crate::adapters::DEFAULT_PROVIDER_ID.into() }
fn def_ctx() -> u64 { 512000 }
fn def_max() -> u32 { 16384 }
fn def_auto() -> u64 { 300000 }
fn def_input_modes() -> Vec<String> { vec!["text".into()] }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostDef {
    pub ssh: String,
    #[serde(default = "def_platform")]
    pub platform: String,
}
fn def_platform() -> String { "win".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterInstance {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// omp 深度裁剪：enabledModels 白名单（如 ["myapi/*", "sensenova/*", "exa", "parallel", "tavily"]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_models: Option<Vec<String>>,
    /// omp config.yml 路径（写 enabledModels 用；默认推导 path 同目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub myapi: CPASettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default = "def_strategy")]
    pub strategy: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub hosts: HashMap<String, HostDef>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub adapter_instances: HashMap<String, Vec<AdapterInstance>>,
    #[serde(skip)]
    pub path: String,
}
fn def_strategy() -> String { "merge".into() }

impl SyncConfig {
    pub fn instance_for(&self, adapter: &str) -> Vec<AdapterInstance> {
        self.adapter_instances.get(adapter).cloned().unwrap_or_default()
    }

    /// 对应 SyncConfig.load()
    pub fn load(path: Option<&str>) -> Result<Self, String> {
        let cfg_path = path.map(PathBuf::from).unwrap_or_else(default_config_path);
        if !cfg_path.exists() {
            return Err(format!("中央配置不存在: {}", cfg_path.display()));
        }
        let text = std::fs::read_to_string(&cfg_path)
            .map_err(|e| format!("读配置失败: {}", e))?;
        let raw: HashMap<String, YValue> = serde_yaml::from_str(&text).unwrap_or_default();

        let cpa_raw = raw.get(crate::adapters::DEFAULT_PROVIDER_ID).cloned().unwrap_or(YValue::Mapping(Default::default()));
        let myapi: CPASettings = serde_yaml::from_value(cpa_raw).unwrap_or_default();

        let hosts: HashMap<String, HostDef> = raw
            .get("hosts")
            .and_then(|v| serde_yaml::from_value(v.clone()).ok())
            .unwrap_or_default();

        let mut adapter_instances: HashMap<String, Vec<AdapterInstance>> = HashMap::new();
        if let Some(ai) = raw.get("adapter_instances") {
            if let Some(list) = ai.as_mapping() {
                for (k, v) in list {
                    if let Some(s) = k.as_str() {
                        let items: Vec<AdapterInstance> = serde_yaml::from_value(v.clone()).unwrap_or_default();
                        let fixed: Vec<AdapterInstance> = items.into_iter().map(|i| {
                            let platform = i.platform.clone().or_else(|| {
                                hosts.get(&i.host).map(|h| h.platform.clone())
                            });
                            AdapterInstance { name: i.name, host: i.host, path: i.path, platform, enabled_models: i.enabled_models, config_path: i.config_path }
                        }).collect();
                        adapter_instances.insert(s.into(), fixed);
                    }
                }
            }
        }
        let targets: Vec<String> = raw.get("targets").and_then(|v| serde_yaml::from_value(v.clone()).ok()).unwrap_or_default();
        let strategy: String = raw.get("strategy").and_then(|v| serde_yaml::from_value(v.clone()).ok()).unwrap_or_else(|| "merge".into());

        Ok(SyncConfig {
            myapi, targets, strategy, hosts, adapter_instances,
            path: cfg_path.to_string_lossy().into(),
        })
    }
}

/// 对应 filter_models()
pub fn filter_models(models: Vec<ModelIR>, include: &[String], exclude: &[String]) -> Vec<ModelIR> {
    let excluded = |mid: &str| exclude.iter().any(|p| wildcard_match(mid, p));
    let mut models = models;
    if !include.is_empty() {
        let hit: Vec<ModelIR> = models.into_iter().filter(|m| {
            include.iter().any(|inc| {
                if m.id == *inc { return true; }
                if inc.contains('/') {
                    let prefix = inc.split('/').next().unwrap_or("");
                    m.id.starts_with(prefix)
                } else {
                    m.id.ends_with(inc)
                }
            })
        }).collect();
        models = hit;
    }
    models.into_iter().filter(|m| !excluded(&m.id)).collect()
}

/// 简单通配符匹配（对应 fnmatch.fnmatch）
pub fn wildcard_match(s: &str, pat: &str) -> bool {
    glob::Pattern::new(pat)
        .map(|p| p.matches(s))
        .unwrap_or(false)
}

/// 对应 resolve_input_modes()
pub fn resolve_input_modes(mid: &str, ov: &YValue, cfg: &SyncConfig) -> Vec<String> {
    if let Some(input) = ov.get("input") {
        if let Some(list) = input.as_sequence() {
            let modes: Vec<String> = list.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if !modes.is_empty() { return modes; }
        }
    }
    let mut base: Vec<String> = cfg.myapi.default_input_modes.clone();
    if !base.contains(&"image".into()) &&
       cfg.myapi.image_models.iter().any(|p| wildcard_match(mid, p)) {
        base.push("image".into());
    }
    base
}

/// 对应 build_provider_ir()
pub fn build_provider_ir(cfg: &SyncConfig, cpa_models: Vec<ModelIR>) -> ProviderIR {
    let final_models: Vec<ModelIR> = filter_models(cpa_models, &cfg.myapi.include_models, &cfg.myapi.exclude_models)
        .into_iter()
        .map(|m| {
            let mid = m.id;
            let ov = cfg.myapi.model_overrides.get(&mid).cloned().unwrap_or(YValue::Mapping(Default::default()));
            let ctx = ov.get("contextWindow").and_then(|v| v.as_u64()).unwrap_or(cfg.myapi.context_window);
            let maxt = ov.get("maxTokens").and_then(|v| v.as_u64()).unwrap_or(cfg.myapi.max_tokens as u64) as u32;
            ModelIR {
                id: mid.clone(),
                context_window: ctx,
                max_tokens: maxt,
                input_modes: resolve_input_modes(&mid, &ov, cfg),
                reasoning: ov.get("reasoning").and_then(|v| v.as_bool()).unwrap_or(false),
                extra: m.extra,
            }
        })
        .collect();
    let mut meta = HashMap::new();
    meta.insert("context_window".into(), Value::from(cfg.myapi.context_window));
    meta.insert("auto_compact_token_limit".into(), Value::from(cfg.myapi.auto_compact_token_limit));
    // 声明了命名链 → 适配器只注入链名（不再注入 auto/pro/flash 档位或上游模型）。
    if !cfg.myapi.model_routes.is_empty() {
        meta.insert("model_routes".into(), serde_json::to_value(&cfg.myapi.model_routes).unwrap_or_default());
    }
    if !cfg.myapi.model_routes_response.is_empty() {
        meta.insert("model_routes_response".into(), serde_json::to_value(&cfg.myapi.model_routes_response).unwrap_or_default());
    }
    ProviderIR {
        provider_id: cfg.myapi.provider_id.clone(),
        api: "openai-completions".into(),
        base_url: cfg.myapi.base_url.clone(),
        api_key: cfg.myapi.api_key.clone(),
        models: final_models,
        meta,
    }
}

// ==================== 测试（SyncConfig 反序列化 + instance_for + 默认值）====================
#[cfg(test)]
mod tests {
    use super::*;
    use serde_yaml::Value as Y;

    #[test]
    fn sync_config_deserialize_full() {
        let yaml = r#"
myapi:
  base_url: "http://cpa:8000"
  api_key: "sk-cpa"
targets: [opencode, pi]
strategy: merge
adapter_instances:
  opencode:
    - name: local
      host: ""
    - name: remote
      host: "h1"
  pi:
    - name: pi1
      host: "h2"
"#;
        let cfg: SyncConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.targets.len(), 2);
        assert_eq!(cfg.strategy, "merge");
        assert_eq!(cfg.instance_for("opencode").len(), 2);
        assert_eq!(cfg.instance_for("pi").len(), 1);
        assert_eq!(cfg.instance_for("nonexistent").len(), 0);
        assert_eq!(cfg.myapi.base_url, "http://cpa:8000");
    }

    #[test]
    fn sync_config_defaults_on_partial() {
        // 只给 targets，其余走 serde default
        let yaml = "targets: [opencode]";
        let cfg: SyncConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.targets, vec!["opencode".to_string()]);
        assert_eq!(cfg.strategy, "merge", "strategy 默认 merge");
        assert!(cfg.adapter_instances.is_empty());
        assert!(cfg.hosts.is_empty());
    }

    #[test]
    fn adapter_instance_optional_fields() {
        let yaml = r#"
adapter_instances:
  omp:
    - name: o1
      host: h1
      enabled_models: ["myapi/*", "exa"]
      config_path: "/path/config.yml"
"#;
        let cfg: SyncConfig = serde_yaml::from_str(yaml).unwrap();
        let insts = cfg.instance_for("omp");
        assert_eq!(insts.len(), 1);
        let im = insts[0].enabled_models.as_ref().unwrap();
        assert_eq!(im.len(), 2);
        assert_eq!(im[0], "myapi/*");
        assert_eq!(insts[0].config_path.as_deref(), Some("/path/config.yml"));
        assert_eq!(insts[0].platform, None);
    }

    // ---- filter_models：include/exclude/通配 ----
    fn m(id: &str) -> ModelIR {
        ModelIR { id: id.into(), ..Default::default() }
    }

    #[test]
    fn filter_models_include_exact_and_suffix() {
        let models = vec![m("gpt-4"), m("claude-3"), m("myapi/x")];
        // include 精确 + 后缀匹配（无斜杠=ends_with）
        let kept = filter_models(models, &["gpt-4".to_string(), "3".to_string()], &[]);
        let ids: Vec<&str> = kept.iter().map(|x| x.id.as_str()).collect();
        assert!(ids.contains(&"gpt-4"));
        assert!(ids.contains(&"claude-3"), "后缀 3 匹配 claude-3");
        assert!(!ids.contains(&"myapi/x"));
    }

    #[test]
    fn filter_models_include_prefix_with_slash() {
        let models = vec![m("myapi/x"), m("myapi/y"), m("other")];
        // include 带斜杠=前缀匹配
        let kept = filter_models(models, &["myapi/".to_string()], &[]);
        let ids: Vec<&str> = kept.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"myapi/x") && ids.contains(&"myapi/y"));
    }

    #[test]
    fn filter_models_exclude_wildcard() {
        let models = vec![m("gpt-4"), m("gpt-3"), m("claude")];
        let kept = filter_models(models, &[], &["gpt-*".to_string()]);
        let ids: Vec<&str> = kept.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["claude"], "exclude 通配 gpt-* 应剔除 gpt-4/3");
    }

    #[test]
    fn filter_models_no_include_keeps_all_minus_exclude() {
        let models = vec![m("a"), m("b"), m("c")];
        let kept = filter_models(models, &[], &["b".to_string()]);
        let ids: Vec<&str> = kept.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
    }

    #[test]
    fn wildcard_match_basic() {
        assert!(wildcard_match("gpt-4", "gpt-*"));
        assert!(!wildcard_match("claude", "gpt-*"));
        assert!(wildcard_match("exact", "exact"));
    }
}
