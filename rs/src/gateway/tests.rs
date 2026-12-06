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
        // 暴露链（键名+public_models 别名）+ 链内具体模型（面板测试台选具体模型用，带 route 字段），
        // 不暴露 auto/pro/flash 三档位。链仍是唯一入口：具体模型经 model_route_for 归属所在链。
        let mut cfg = GatewayConfig::default();
        cfg.model_routes.insert("coding".into(), ModelRouteConfig {
            strategy: ModelRouteStrategy::Fallback,
            public_models: vec!["coder".into()],
            candidates: vec![ModelRouteNode { model: "deepseek-coder".into(), priority: 100 }],
            ..Default::default()
        });
        cfg.model_routes.insert("vision".into(), ModelRouteConfig {
            strategy: ModelRouteStrategy::Fallback,
            public_models: vec![],
            candidates: vec![ModelRouteNode { model: "gpt-4o".into(), priority: 100 }],
            ..Default::default()
        });
        let list = list_models(&cfg);
        let ids: Vec<String> = list.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
        // 顺序：链名+别名 → 该链候选（coding 链先，vision 链后）
        assert_eq!(ids, vec!["coding", "coder", "deepseek-coder", "vision", "gpt-4o"], "链名+别名+链内候选，保持配置顺序");
        // 链内具体模型必须带 route 字段标明所属链（不绕过链边界）
        let m = list.iter().find(|m| m["id"] == "deepseek-coder").unwrap();
        assert_eq!(m["route"], "coding", "具体模型必须标明所属链");
        assert_eq!(m["owned_by"], "model_route");
    }

    #[test]
    fn route_named_auto_pro_flash_is_allowed_and_exposed() {
        // auto/pro/flash 不再是保留字：可以作为合法链名，/v1/models 照常暴露。
        let mut cfg = GatewayConfig::default();
        for name in ["auto", "pro", "flash"] {
            cfg.model_routes.insert(name.into(), ModelRouteConfig {
                strategy: ModelRouteStrategy::Fallback,
                public_models: vec![],
                candidates: vec![ModelRouteNode { model: format!("model-{name}"), priority: 100 }],
                ..Default::default()
            });
        }
        assert!(validate_model_routes(&cfg.model_routes).is_ok(), "auto/pro/flash 应允许作为链名");
        let ids: Vec<String> = list_models(&cfg).iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
        // 链名 + 链内候选（面板测试台可选具体模型），BTreeMap 字母序
        assert_eq!(ids, vec!["auto", "model-auto", "flash", "model-flash", "pro", "model-pro"], "auto/pro/flash 链名+候选应被 /v1/models 暴露（BTreeMap 字母序）");
    }

    #[test]
    fn models_empty_when_no_routes() {
        let cfg = GatewayConfig::default();
        assert!(list_models(&cfg).is_empty(), "未配置链时不返回任何模型");
    }
}

#[cfg(test)]
mod ensure_default_config_tests {
    use tempfile::TempDir;

    #[test]
    fn creates_template_when_missing() {
        let d = TempDir::new().unwrap();
        let path = d.path().join("config").join("gateway.yaml");
        assert!(!path.exists());
        crate::gateway::ensure_default_gateway_yaml(d.path());
        assert!(path.exists(), "无 gateway.yaml 应自动生成模板");
        // 生成的可 parse 回 GatewayConfig（默认值：providers 空）
        let cfg = crate::gateway::load_config(d.path());
        assert!(cfg.providers.is_empty());
        assert!(cfg.model_routes.is_empty());
        // 幂等：再次调用不报错
        crate::gateway::ensure_default_gateway_yaml(d.path());
        assert!(path.exists());
    }

    #[test]
    fn does_not_overwrite_existing() {
        let d = TempDir::new().unwrap();
        std::fs::create_dir_all(d.path().join("config")).unwrap();
        let path = d.path().join("config").join("gateway.yaml");
        std::fs::write(&path, "listen: 9999\n").unwrap();
        crate::gateway::ensure_default_gateway_yaml(d.path());
        // 已有文件不动（不覆盖用户配置）
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "listen: 9999");
    }
}
