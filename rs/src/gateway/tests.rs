//! gateway.rs 单元测试（按主题拆分）

// gateway.rs 的单元测试（拆出子模块文件）
    use super::*;
    use std::sync::Arc;
    use serde_json::json;


mod helpers;
mod circuit;
mod sticky;
mod latency;
mod routing;
mod tier_caps;
mod auth_rate;
mod usage_proto;
mod context;
mod sniff;
#[cfg(test)]
mod list_models_tests {
    use super::*;
    use crate::gateway::config::model_routes::{ModelRouteConfig, ModelRouteNode, ModelRouteStrategy};

    #[test]
    fn models_only_exposes_named_routes_not_upstream_or_legacy_tiers() {
        // 只暴露链（键名+public_models 别名），不暴露上游模型，也不暴露 auto/pro/flash 三档位。
        let mut cfg = GatewayConfig::default();
        cfg.model_routes.insert("coding".into(), ModelRouteConfig {
            strategy: ModelRouteStrategy::Fallback,
            public_models: vec!["coder".into()],
            candidates: vec![ModelRouteNode { model: "deepseek-coder".into(), priority: 100, cost_per_1m_input: None, cost_per_1m_output: None }],
            ..Default::default()
        });
        cfg.model_routes.insert("vision".into(), ModelRouteConfig {
            strategy: ModelRouteStrategy::Fallback,
            public_models: vec![],
            candidates: vec![ModelRouteNode { model: "gpt-4o".into(), priority: 100, cost_per_1m_input: None, cost_per_1m_output: None }],
            ..Default::default()
        });
        let ids: Vec<String> = list_models(&cfg).iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids, vec!["coding", "coder", "vision"], "必须只返回链名+别名，且保持配置顺序");
        assert!(!ids.iter().any(|id| matches!(id.as_str(), "auto" | "pro" | "flash")), "三档位不得出现");
        assert!(!ids.iter().any(|id| id.contains("deepseek") || id.contains("gpt-4o")), "上游具体模型不得出现");
    }

    #[test]
    fn models_empty_when_no_routes() {
        let cfg = GatewayConfig::default();
        assert!(list_models(&cfg).is_empty(), "未配置链时不返回任何模型");
    }
}
