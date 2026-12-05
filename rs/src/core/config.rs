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
pub struct GatewaySettings {
    #[serde(default = "def_base_url")]
    pub base_url: String,
    #[serde(default = "def_api_key")]
    pub api_key: String,
    #[serde(default = "def_provider_id")]
    pub provider_id: String,
    // 已删：context_window / max_tokens / auto_compact_token_limit —— 链属性（候选最大值），
    // 由网关 /api/model-routes 下发，经 meta.chain_context_window / chain_max_output 传给适配器。
    // 中央配置不再存这份会过期的影子（旧默认值 512000/16384/300000 全是假值）。
    /// 要同步给客户端的命名链名（model_routes 的键）。声明后适配器只注入这些链名，
    /// 不再注入上游真实模型名；为空则什么都不下发（网关没链 = 不下发）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_routes: Vec<String>,
    /// response 协议链的链名（protocol=response 的链）；同步时单独成 provider，与 chat 不混用。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_routes_response: Vec<String>,
    /// 每条链的对外能力（网关候选能力并集）：链名 → capabilities（如 vision/thinking）。
    /// 每次同步自动从网关拉取，不落盘（serde skip）：避免配置文件里存一份会过期的副本。
    #[serde(skip)]
    pub chain_capabilities: HashMap<String, Vec<String>>,
    /// 每条链的上下文窗口（候选最大值）：链名 → tokens。链没给就是 0（不下发，不兜底）。
    #[serde(skip)]
    pub chain_context_window: HashMap<String, u64>,
    /// 每条链的最大输出（候选最大值）：链名 → tokens。链没给就是 0（不下发，不兜底）。
    #[serde(skip)]
    pub chain_max_output: HashMap<String, u64>,
}
fn def_base_url() -> String { "http://YOUR_MYAPI_IP:18345/v1".into() }
fn def_api_key() -> String { "YOUR_MYAPI_API_KEY".into() }
fn def_provider_id() -> String { crate::adapters::DEFAULT_PROVIDER_ID.into() }
// 已删：def_ctx / def_max / def_auto —— 链属性的旧默认值（512000/16384/300000），全是假值。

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
    pub myapi: GatewaySettings,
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
        let myapi: GatewaySettings = serde_yaml::from_value(cpa_raw).unwrap_or_default();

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

/// 对应 build_provider_ir()
pub fn build_provider_ir(cfg: &SyncConfig, upstream_models: Vec<ModelIR>) -> ProviderIR {
    // 模型列表不再参与下发（include/exclude 已删）；真正下发的名单由 meta.model_routes（链名）决定。
    let final_models = upstream_models;
    let mut meta = HashMap::new();
    // 链属性（候选最大值）：链没给就是 0 → 适配器不下发（不兜底）
    let ctx = cfg.myapi.chain_context_window.values().copied().max().unwrap_or(0);
    let max_out = cfg.myapi.chain_max_output.values().copied().max().unwrap_or(0);
    if ctx > 0 {
        meta.insert("chain_context_window".into(), Value::from(ctx));
    }
    if max_out > 0 {
        meta.insert("chain_max_output".into(), Value::from(max_out));
    }
    // 声明了命名链 → 适配器只注入链名（不再注入 auto/pro/flash 档位或上游模型）。
    if !cfg.myapi.model_routes.is_empty() {
        meta.insert("model_routes".into(), serde_json::to_value(&cfg.myapi.model_routes).unwrap_or_default());
    }
    if !cfg.myapi.model_routes_response.is_empty() {
        meta.insert("model_routes_response".into(), serde_json::to_value(&cfg.myapi.model_routes_response).unwrap_or_default());
    }
    if !cfg.myapi.chain_capabilities.is_empty() {
        meta.insert("chain_capabilities".into(), serde_json::to_value(&cfg.myapi.chain_capabilities).unwrap_or_default());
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


}
