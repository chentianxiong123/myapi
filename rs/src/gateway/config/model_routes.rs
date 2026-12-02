//! 用户定义的模型链。模型节点与通道选择保持分层。
use super::super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModelRouteStrategy {
    #[default]
    Fallback,
    #[serde(alias = "round-robin")]
    RoundRobin,
    #[serde(alias = "scored")]
    ScoredFailover,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRouteConfig {
    pub public_models: Vec<String>,
    pub strategy: ModelRouteStrategy,
    pub candidates: Vec<ModelRouteNode>,
    /// 该链最多尝试多少个节点；0 表示至少走完整条链，但仍受全局上限保护。
    pub max_attempts: usize,
    pub sticky_requests: usize,
    pub requirements: ModelRouteRequirements,
    pub scoring: ModelRouteScoring,
}
impl Default for ModelRouteConfig {
    fn default() -> Self {
        Self { public_models: vec![], strategy: ModelRouteStrategy::Fallback, candidates: vec![],
            max_attempts: 0, sticky_requests: 1, requirements: ModelRouteRequirements::default(), scoring: ModelRouteScoring::default() }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRouteNode {
    pub model: String,
    #[serde(default)]
    pub priority: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRouteRequirements {
    pub capabilities: Vec<String>,
    pub min_context_window: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRouteScoring {
    pub min_samples: usize,
    pub window: usize,
    pub reorder_interval_seconds: u64,
    pub hysteresis: f64,
}
impl Default for ModelRouteScoring {
    fn default() -> Self {
        Self { min_samples: 3, window: 20, reorder_interval_seconds: 60, hysteresis: 0.1 }
    }
}

pub fn validate_model_routes(routes: &std::collections::BTreeMap<String, ModelRouteConfig>) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for (name, route) in routes {
        if name.trim().is_empty() || route.candidates.is_empty() { return Err("链路名称和模型节点不能为空".into()); }
        if matches!(name.as_str(), "auto" | "pro" | "flash") { return Err(format!("链路名称与兼容模型名冲突: {name}")); }
        if route.max_attempts > 100 || route.sticky_requests == 0 || route.scoring.window == 0 || route.scoring.window > 1000
            || route.scoring.min_samples == 0 || route.scoring.min_samples > route.scoring.window
            || route.scoring.reorder_interval_seconds == 0
            || !route.scoring.hysteresis.is_finite() || !(0.0..=100.0).contains(&route.scoring.hysteresis)
            || route.requirements.min_context_window < 0 {
            return Err(format!("链路 {name} 的轮换或评分参数无效"));
        }
        for alias in std::iter::once(name).chain(route.public_models.iter().filter(|a| *a != name)) {
            if alias.trim().is_empty() || matches!(alias.as_str(), "auto" | "pro" | "flash") || !names.insert(alias.clone()) {
                return Err(format!("链路别名为空、重复或占用了兼容模型名: {alias}"));
            }
        }
        let mut models = std::collections::HashSet::new();
        for node in &route.candidates {
            if node.model.trim().is_empty() || !models.insert(&node.model) { return Err(format!("链路 {name} 的模型为空或重复")); }
        }
    }
    Ok(())
}
