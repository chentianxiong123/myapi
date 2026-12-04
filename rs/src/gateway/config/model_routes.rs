//! 用户定义的模型链。模型节点与通道选择保持分层。
use super::super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModelRouteStrategy {
    #[default]
    #[serde(alias = "round-robin", alias = "round_robin")]
    /// 旧配置里的 round-robin/round_robin 读入后按固定顺序处理（轮换已下线）。
    Fallback,
    #[serde(alias = "scored")]
    ScoredFailover,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PriorityMode {
    /// 动态评分只在同优先级内重排，人工 priority 是硬边界（默认，保守）。
    #[default]
    Strict,
    /// 允许跨优先级有限重排：只允许比最高优先级低 1 档的模型，在性能显著占优时顶上去。
    Bounded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRouteConfig {
    /// 协议归属：chat（默认，走 /v1/chat/completions）或 response（走 /v1/responses）。
    /// 保留理由：同步工具按此字段把链名分流到 myapi-chat / myapi-response 两个 provider，
    /// 防止 response 与 chat 模型混用一条链造成格式打架。网关自身转发仍统一走 forward_chat。
    #[serde(default = "def_route_protocol")]
    pub protocol: String,
    pub public_models: Vec<String>,
    pub strategy: ModelRouteStrategy,
    /// scored_failover 时是否允许跨优先级重排（默认 Strict 不越级）。
    pub priority_mode: PriorityMode,
    pub candidates: Vec<ModelRouteNode>,
    /// 该链最多尝试多少个节点；0 表示至少走完整条链，但仍受全局上限保护。
    /// 保留理由：forward.rs:186 真实读取——控制“一条请求试几个模型节点”（链的宽度），
    /// 与 retry.max_retries（每个节点试几条通道）是嵌套的两层，不是重复。
    pub max_attempts: usize,
    /// 已废弃（仅为兼容旧配置反序列化，不参与任何逻辑；轮换已下线）。
    #[serde(default)]
    pub sticky_requests: usize,
    pub requirements: ModelRouteRequirements,
    pub scoring: ModelRouteScoring,
    /// 主动质量探测（默认关）。开启后网关周期性对链首选模型发最小请求，用于补足冷启动评分。
    pub probe: ModelProbeConfig,
}
impl Default for ModelRouteConfig {
    fn default() -> Self {
        Self {
            protocol: def_route_protocol(),
            public_models: vec![],
            strategy: ModelRouteStrategy::Fallback,
            priority_mode: PriorityMode::Strict,
            candidates: vec![],
            max_attempts: 0,
            sticky_requests: 1,
            requirements: ModelRouteRequirements::default(),
            scoring: ModelRouteScoring::default(),
            probe: ModelProbeConfig::default(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRouteNode {
    pub model: String,
    /// 保留理由：人工优先级基线，scored_failover 的动态分数只在同优先级内重排。
    #[serde(default)]
    pub priority: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelProbeConfig {
    pub enabled: bool,
    pub interval_seconds: u64,
    pub max_tokens: usize,
    pub timeout_seconds: u64,
}
impl Default for ModelProbeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_seconds: 300,
            max_tokens: 8,
            timeout_seconds: 10,
        }
    }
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
    /// 首字延迟权重（默认 1.0）。
    pub ttft_weight: f64,
    /// 输出速度权重（默认 0 = 不启用；>0 时按 token/s 归一化奖励）。
    pub output_speed_weight: f64,
    /// reasoning 退化惩罚（默认 20）。
    pub degeneration_penalty: f64,
    /// Bounded 跨优先级时，次一档模型必须超过当前档最佳多少分才顶上去（默认 5）。
    pub promotion_hysteresis: f64,
}
impl Default for ModelRouteScoring {
    fn default() -> Self {
        Self {
            min_samples: 3,
            window: 20,
            reorder_interval_seconds: 60,
            hysteresis: 0.1,
            ttft_weight: 1.0,
            output_speed_weight: 0.0,
            degeneration_penalty: 20.0,
            promotion_hysteresis: 5.0,
        }
    }
}

fn def_route_protocol() -> String { "chat".into() }

pub fn validate_model_routes(
    routes: &std::collections::BTreeMap<String, ModelRouteConfig>,
) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for (name, route) in routes {
        if name.trim().is_empty() || route.candidates.is_empty() {
            return Err("链路名称和模型节点不能为空".into());
        }
        if !matches!(route.protocol.as_str(), "chat" | "response") {
            return Err(format!("链路 {} 的 protocol 必须是 chat 或 response", name));
        }
        if route.max_attempts > 100
            || route.scoring.window == 0
            || route.scoring.window > 1000
            || route.scoring.min_samples == 0
            || route.scoring.min_samples > route.scoring.window
            || route.scoring.reorder_interval_seconds == 0
            || !route.scoring.hysteresis.is_finite()
            || !(0.0..=100.0).contains(&route.scoring.hysteresis)
            || !route.scoring.ttft_weight.is_finite()
            || !(0.0..=10.0).contains(&route.scoring.ttft_weight)
            || !route.scoring.output_speed_weight.is_finite()
            || !(0.0..=10.0).contains(&route.scoring.output_speed_weight)
            || !route.scoring.degeneration_penalty.is_finite()
            || !(0.0..=100.0).contains(&route.scoring.degeneration_penalty)
            || !route.scoring.promotion_hysteresis.is_finite()
            || !(0.0..=100.0).contains(&route.scoring.promotion_hysteresis)
            || route.probe.interval_seconds < 10
            || route.probe.interval_seconds > 86400
            || route.probe.max_tokens == 0
            || route.probe.max_tokens > 1024
            || route.probe.timeout_seconds == 0
            || route.probe.timeout_seconds > 300
            || route.requirements.min_context_window < 0
        {
            return Err(format!("链路 {name} 的轮换或评分参数无效"));
        }
        for alias in std::iter::once(name).chain(route.public_models.iter().filter(|a| *a != name))
        {
            if alias.trim().is_empty() || !names.insert(alias.clone()) {
                return Err(format!("链路别名为空或重复: {alias}"));
            }
        }
        let mut models = std::collections::HashSet::new();
        for node in &route.candidates {
            if node.model.trim().is_empty() || !models.insert(&node.model) {
                return Err(format!("链路 {name} 的模型为空或重复"));
            }
        }
    }
    Ok(())
}
