//! adapter 模块（对照 adapters/ 包）
//! 通用抽象：Adapter trait + AdapterInstance（host/path 参数化，不写死用户目录）
pub mod base;
pub mod claude;
pub mod ccswitch;
pub mod codex;
pub mod crush;
pub mod dsh;
pub mod hermes;
pub mod omp;
pub mod openclaw;
pub mod opencode;
pub mod picoclaw;
pub mod pi;
pub mod factory;

use crate::core::ir::ProviderIR;
use serde_json::Value;

/// 渲染产物（对照 Python render() 返回 dict/str 的 Any）
pub enum Rendered {
    Json(Value),
    Yaml(serde_yaml::Value),
    Text(String),
}

impl Rendered {
    pub fn to_text(&self) -> String {
        match self {
            Rendered::Json(v) => { let mut t = serde_json::to_string_pretty(v).unwrap_or_default(); t.push('\n'); t }
            Rendered::Yaml(v) => serde_yaml::to_string(v).unwrap_or_default(),
            Rendered::Text(s) => s.clone(),
        }
    }
}

/// 某条链的对外能力（网关候选能力并集）；没记录则空。
pub fn chain_capabilities_of(ir: &ProviderIR, name: &str) -> Vec<String> {
    ir.meta.get("chain_capabilities")
        .and_then(|v| v.get(name))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// 按链能力生成下游的 input 声明：vision → [text, image]；其余 → [text]。
pub fn input_modes_for(caps: &[String]) -> Vec<String> {
    if caps.iter().any(|c| c == "vision" || c == "image") {
        vec!["text".into(), "image".into()]
    } else {
        vec!["text".into()]
    }
}
/// 链名对应模型的 contextWindow / maxTokens：models 不再下发，统一从 meta 读配置值。
pub fn chain_limits(ir: &ProviderIR) -> (u64, u32) {
    let ctx = ir.meta.get("context_window").and_then(|v| v.as_u64()).unwrap_or(200000);
    let maxt = ir.meta.get("max_tokens").and_then(|v| v.as_u64()).unwrap_or(8192) as u32;
    (ctx, maxt)
}

/// 非 codex 适配器要注入的链名：只取 chat 链（response 协议只接 codex，绝不混用）。
/// 没配链 → 返回空（什么都不下发）；不再回退上游模型 id——网关立意是“下游只认链”。
pub fn model_names_for_inject(ir: &ProviderIR) -> Vec<String> {
    if let Some(Value::Array(routes)) = ir.meta.get("model_routes") {
        return routes.iter().filter_map(|v| v.as_str().map(String::from)).collect();
    }
    Vec::new()
}

/// codex 专用：只取 response 链名（protocol=response）；无 response 链时返回空（不回退 chat）。
pub fn response_names_for_inject(ir: &ProviderIR) -> Vec<String> {
    if let Some(Value::Array(routes)) = ir.meta.get("model_routes_response") {
        let names: Vec<String> = routes.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        if !names.is_empty() { return names; }
    }
    Vec::new()
}

/// 对应 config.AdapterInstance：{name, host, path, platform}
#[derive(Debug, Clone, Default)]
pub struct AdapterInstance {
    pub name: String,
    pub host: Option<String>,
    pub path: Option<String>,
    pub platform: Option<String>,
    /// omp 深度裁剪：enabledModels 白名单
    pub enabled_models: Option<Vec<String>>,
    /// omp config.yml 路径（写 enabledModels 用）
    pub config_path: Option<String>,
}

/// 对应 adapters.base.Adapter
pub trait Adapter: Send {
    fn name(&self) -> &str;
    /// 对应 iter_instances()：从 adapter_instances 展开多实例
    fn iter_instances(&self, instances: &[AdapterInstance]) -> Vec<(String, Box<dyn Adapter>)>;
    /// 对应 load_current()
    fn load_current(&self) -> Option<ProviderIR>;
    /// 对应 diff()
    fn diff(&self, current: &Option<ProviderIR>, target: &ProviderIR) -> Vec<String>;
    /// 对应 render()
    fn render(&self, ir: &ProviderIR) -> Rendered;
    /// 对应 write()
    fn write(&self, rendered: &Rendered, backup: bool) -> Result<(), String>;
    /// 总是同步的副作用（如 omp enabledModels 写 config.yml）；默认无。
    /// 即使主配置无 diff（无变更）也会调用，确保深度裁剪始终下发。
    fn side_effects(&self) -> Result<(), String> { Ok(()) }
}

/// 对应 adapters.available_names()
pub fn available_names() -> Vec<String> {
    ["opencode", "pi", "omp", "dsh", "codex", "claude", "crush", "hermes", "picoclaw", "openclaw"]
        .into_iter().map(String::from).collect()
}

pub fn base_diff(current: &Option<ProviderIR>, target: &ProviderIR, name: &str) -> Vec<String> {
    base::base_diff(current, target, name)
}

/// 统一品牌/网关标识（下游 provider 名/notes/cc-switch 匹配）。改名只改 base.rs。
pub const DEFAULT_PROVIDER_ID: &str = base::DEFAULT_PROVIDER_ID;

// ==================== 测试（available_names + Rendered::to_text）====================
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn injected_names_are_chains_only_no_upstream_fallback() {
        // 没链 → 什么都不下发；有链 → 只下发链名，绝不发上游模型 id。
        use crate::core::ir::ModelIR;
        let mut ir = ProviderIR::default();
        ir.models = vec![ModelIR { id: "agnes-3.0-flash".into(), ..Default::default() }];
        assert!(model_names_for_inject(&ir).is_empty(), "没链时必须空，不回退上游模型");
        ir.meta.insert("model_routes".into(), json!(["flash"]));
        assert_eq!(model_names_for_inject(&ir), vec!["flash"], "有链名时只下发链名，不暴露上游模型");
    }

    #[test]
    fn response_names_are_separate_from_chat_chains() {
        // response 协议链单独分组，不与 chat 链混用（防格式打架）
        use crate::core::ir::ProviderIR;
        let mut ir = ProviderIR::default();
        ir.meta.insert("model_routes".into(), json!(["flash", "pro"]));
        ir.meta.insert("model_routes_response".into(), json!(["gpt"]));
        assert_eq!(model_names_for_inject(&ir), vec!["flash", "pro"]);
        assert_eq!(response_names_for_inject(&ir), vec!["gpt"]);
        assert!(!response_names_for_inject(&ir).iter().any(|n| n == "flash"));
    }

    #[test]
    fn chain_capabilities_drive_input_modes() {
        // 链能力（网关候选能力并集）决定下游 input 声明：vision → text+image
        use crate::core::ir::ProviderIR;
        let mut ir = ProviderIR::default();
        ir.meta.insert("model_routes".into(), json!(["flash"]));
        assert_eq!(chain_capabilities_of(&ir, "flash"), Vec::<String>::new(), "没记录能力 = 无");
        assert_eq!(input_modes_for(&chain_capabilities_of(&ir, "flash")), vec!["text"]);
        ir.meta.insert("chain_capabilities".into(), json!({"flash": ["vision", "thinking"]}));
        assert_eq!(chain_capabilities_of(&ir, "flash"), vec!["vision", "thinking"]);
        assert_eq!(
            input_modes_for(&chain_capabilities_of(&ir, "flash")),
            vec!["text", "image"],
            "vision 链要向客户端声明识图，否则客户端不会发图"
        );
    }

    #[test]
    fn available_names_has_10_adapters() {
        let names = available_names();
        assert_eq!(names.len(), 10);
        assert!(names.contains(&"opencode".to_string()));
        assert!(names.contains(&"pi".to_string()));
        assert!(names.contains(&"omp".to_string()));
    }

    #[test]
    fn rendered_json_to_text() {
        let r = Rendered::Json(json!({"a": 1}));
        let t = r.to_text();
        assert!(t.contains("\"a\""));
        assert!(t.contains("1"));
    }

    #[test]
    fn rendered_text_passthrough() {
        let r = Rendered::Text("hello world".into());
        assert_eq!(r.to_text(), "hello world");
    }

    #[test]
    fn rendered_yaml_to_text() {
        let y: serde_yaml::Value = serde_yaml::from_str("key: value").unwrap();
        let r = Rendered::Yaml(y);
        let t = r.to_text();
        assert!(t.contains("key"));
        assert!(t.contains("value"));
    }

    #[test]
    fn default_provider_id_is_myapi() {
        assert_eq!(DEFAULT_PROVIDER_ID, "myapi");
    }
}
