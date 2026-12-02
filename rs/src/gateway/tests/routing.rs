//! routing（按主题拆分）
#![allow(unused_imports)]
use super::helpers::*;
use super::*;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn model_routes_preserve_fallback_order_and_round_robin_across_requests() {
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    let models = ["route-test-a", "route-test-b"];
    for (channel, model) in cfg.providers[0].channels.iter_mut().zip(models) {
        channel.models[0].name = model.into();
        channel.models[0].alias = None;
    }
    let health = health_map();
    let route = ModelRouteConfig {
        public_models: vec!["route-test".into()],
        candidates: vec![
            ModelRouteNode {
                model: models[0].into(),
                priority: 10,
                cost_per_1m_input: None,
                cost_per_1m_output: None,
            },
            ModelRouteNode {
                model: models[1].into(),
                priority: 10,
                cost_per_1m_input: None,
                cost_per_1m_output: None,
            },
        ],
        ..Default::default()
    };
    cfg.model_routes.insert("route-test-profile".into(), route);
    let payload = json!({"messages":[{"role":"user","content":"hello"}]});
    let first = model_route_targets(&cfg, "route-test", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        first
            .iter()
            .map(|target| target.model.as_str())
            .collect::<Vec<_>>(),
        models
    );

    cfg.model_routes
        .get_mut("route-test-profile")
        .unwrap()
        .strategy = ModelRouteStrategy::RoundRobin;
    cfg.model_routes
        .get_mut("route-test-profile")
        .unwrap()
        .sticky_requests = 1;
    let rotated1 = model_route_targets(&cfg, "route-test", &payload, &health)
        .await
        .unwrap();
    let rotated2 = model_route_targets(&cfg, "route-test", &payload, &health)
        .await
        .unwrap();
    assert_ne!(
        rotated1[0].model, rotated2[0].model,
        "round robin 要跨请求切换首选节点"
    );
}

#[tokio::test]
async fn scored_route_reorders_only_within_priority_and_after_min_samples() {
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    for (channel, model) in cfg.providers[0]
        .channels
        .iter_mut()
        .zip(["score-test-a", "score-test-b"])
    {
        channel.models[0].name = model.into();
        channel.models[0].alias = None;
    }
    cfg.model_routes.insert(
        "score-test-profile".into(),
        ModelRouteConfig {
            strategy: ModelRouteStrategy::ScoredFailover,
            scoring: ModelRouteScoring {
                min_samples: 3,
                window: 10,
                reorder_interval_seconds: 60,
                hysteresis: 0.1,
                ..Default::default()
            },
            candidates: vec![
                ModelRouteNode {
                    model: "score-test-a".into(),
                    priority: 100,
                    cost_per_1m_input: None,
                    cost_per_1m_output: None,
                },
                ModelRouteNode {
                    model: "score-test-b".into(),
                    priority: 100,
                    cost_per_1m_input: None,
                    cost_per_1m_output: None,
                },
            ],
            ..Default::default()
        },
    );
    let health = health_map();
    let payload = json!({"messages":[{"role":"user","content":"hello"}]});
    let cold = model_route_targets(&cfg, "score-test-profile", &payload, &health)
        .await
        .unwrap();
    assert_eq!(cold[0].model, "score-test-a", "冷启动必须保持人工顺序");
    for _ in 0..3 {
        record_model_sample(&health, "ch1", "score-test-a", false, 100, None, 500).await;
        record_model_sample(&health, "ch2", "score-test-b", true, 50, Some(400), 900).await;
    }
    let ranked = model_route_targets(&cfg, "score-test-profile", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        ranked[0].model, "score-test-b",
        "同一优先级内应采用近期健康评分"
    );

    cfg.model_routes
        .get_mut("score-test-profile")
        .unwrap()
        .candidates[1]
        .priority = 90;
    let bounded = model_route_targets(&cfg, "score-test-profile", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        bounded[0].model, "score-test-a",
        "动态评分不能越过用户配置的优先级边界"
    );
}

#[tokio::test]
async fn bounded_priority_mode_promotes_next_tier_when_significantly_better() {
    // Bounded：次一档模型健康显著占优时，允许顶到最前（越 1 档）；Strict 则绝不越级。
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    cfg.providers[0].channels[0].models[0].name = "top".into();
    cfg.providers[0].channels[0].models[0].alias = None;
    cfg.providers[0].channels[1].models[0].name = "second".into();
    cfg.providers[0].channels[1].models[0].alias = None;
    let health = health_map();
    let payload = json!({"messages":[{"role":"user","content":"hello"}]});
    // 给两个模型都积累样本：top 慢且退化多，second 快。
    for _ in 0..4 {
        record_model_sample(&health, "ch1", "top", false, 900, None, 2000).await;
        record_model_sample(&health, "ch2", "second", true, 60, Some(200), 700).await;
    }
    let route_cfg = |mode: PriorityMode| ModelRouteConfig {
        strategy: ModelRouteStrategy::ScoredFailover,
        priority_mode: mode,
        scoring: ModelRouteScoring {
            min_samples: 2,
            window: 10,
            reorder_interval_seconds: 60,
            hysteresis: 0.0,
            promotion_hysteresis: 3.0,
            ..Default::default()
        },
        candidates: vec![
            ModelRouteNode {
                model: "top".into(),
                priority: 100,
                cost_per_1m_input: None,
                cost_per_1m_output: None,
            },
            ModelRouteNode {
                model: "second".into(),
                priority: 90,
                cost_per_1m_input: None,
                cost_per_1m_output: None,
            },
        ],
        ..Default::default()
    };
    // Strict：second 绝不越级。
    let mut strict = cfg.clone();
    strict
        .model_routes
        .insert("promo".into(), route_cfg(PriorityMode::Strict));
    let strict_out = model_route_targets(&strict, "promo", &payload, &health)
        .await
        .unwrap();
    assert_eq!(strict_out[0].model, "top", "Strict 模式下次一档不得越级");
    // Bounded：second 显著占优 → 顶到最前。
    let mut bounded = cfg.clone();
    bounded
        .model_routes
        .insert("promo".into(), route_cfg(PriorityMode::Bounded));
    let bounded_out = model_route_targets(&bounded, "promo", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        bounded_out[0].model, "second",
        "Bounded 模式下显著占优的次一档模型可顶到最前"
    );
}

#[tokio::test]
async fn scored_failover_prefers_output_speed_and_penalizes_cost() {
    // 输出速度/成本权重生效：快而便宜 > 慢而贵，但都不越过人工 priority 边界。
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    cfg.providers[0].channels[0].models[0].name = "fast-cheap".into();
    cfg.providers[0].channels[0].models[0].alias = None;
    cfg.providers[0].channels[1].models[0].name = "slow-expensive".into();
    cfg.providers[0].channels[1].models[0].alias = None;
    cfg.model_routes.insert(
        "perf-profile".into(),
        ModelRouteConfig {
            strategy: ModelRouteStrategy::ScoredFailover,
            scoring: ModelRouteScoring {
                min_samples: 2,
                window: 10,
                reorder_interval_seconds: 60,
                hysteresis: 0.0,
                output_speed_weight: 1.0,
                cost_weight: 1.0,
                ..Default::default()
            },
            candidates: vec![
                ModelRouteNode {
                    model: "fast-cheap".into(),
                    priority: 100,
                    cost_per_1m_input: Some(0.5),
                    cost_per_1m_output: Some(1.5),
                },
                ModelRouteNode {
                    model: "slow-expensive".into(),
                    priority: 100,
                    cost_per_1m_input: Some(5.0),
                    cost_per_1m_output: Some(15.0),
                },
            ],
            ..Default::default()
        },
    );
    let health = health_map();
    let payload = json!({"messages":[{"role":"user","content":"hello"}]});
    for _ in 0..2 {
        // fast-cheap：200 tok / (1000-200)ms = 250 tok/s
        record_model_sample(&health, "ch1", "fast-cheap", true, 200, Some(200), 1000).await;
        // slow-expensive：100 tok / (4000-1000)ms = 33 tok/s，成本高
        record_model_sample(
            &health,
            "ch2",
            "slow-expensive",
            true,
            1000,
            Some(100),
            4000,
        )
        .await;
    }
    let ranked = model_route_targets(&cfg, "perf-profile", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        ranked[0].model, "fast-cheap",
        "输出速度与成本都占优的模型应排在前面"
    );
}

#[test]
fn route_health_score_uses_rolling_samples_not_lifetime_average() {
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    let channel = &mut cfg.providers[0].channels[0];
    channel.models[0].name = "rolling-model".into();
    channel.models[0].alias = None;
    let health = health_map();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        record_model_sample(&health, "ch1", "rolling-model", false, 100, None, 300).await;
        record_model_sample(&health, "ch1", "rolling-model", false, 100, None, 300).await;
        record_model_sample(&health, "ch1", "rolling-model", true, 100, Some(100), 300).await;
    });
    let status = model_health_view(&cfg, "rolling-model", &health, 2, 2);
    assert_eq!(status["recent_samples"], 2);
    assert_eq!(status["success_rate"], 50.0);
}

#[tokio::test]
async fn route_requires_declared_window_and_filters_unknown_window() {
    // 链路 min_context_window 必须同时是硬约束：未声明窗口的模型不能进链（无法证明装得下）。
    let mut cfg = two_chan_cfg(RoutingStrategy::LatencyBased);
    cfg.providers[0].channels[0].models[0].name = "declared-big".into();
    cfg.providers[0].channels[0].models[0].alias = None;
    cfg.providers[0].channels[0].models[0].context_window = Some(200_000);
    cfg.providers[0].channels[1].models[0].name = "unknown-window".into();
    cfg.providers[0].channels[1].models[0].alias = None;
    cfg.providers[0].channels[1].models[0].context_window = None;
    cfg.model_routes.insert(
        "window-profile".into(),
        ModelRouteConfig {
            requirements: ModelRouteRequirements {
                capabilities: vec![],
                min_context_window: 128_000,
            },
            candidates: vec![
                ModelRouteNode {
                    model: "declared-big".into(),
                    priority: 100,
                    cost_per_1m_input: None,
                    cost_per_1m_output: None,
                },
                ModelRouteNode {
                    model: "unknown-window".into(),
                    priority: 90,
                    cost_per_1m_input: None,
                    cost_per_1m_output: None,
                },
            ],
            ..Default::default()
        },
    );
    let health = health_map();
    let payload = json!({"messages":[{"role":"user","content":"hello"}]});
    let targets = model_route_targets(&cfg, "window-profile", &payload, &health)
        .await
        .unwrap();
    assert_eq!(
        targets
            .iter()
            .map(|target| target.model.as_str())
            .collect::<Vec<_>>(),
        vec!["declared-big"],
        "未声明上下文窗口的模型在链路要求最低窗口时必须被硬过滤"
    );
}

#[test]
fn multi_provider_candidates_merged() {
    // 2 个 provider 各 1 通道 → auto_candidates 合并候选
    let mut cfg = GatewayConfig::default();
    cfg.routing = RoutingConfig {
        strategy: RoutingStrategy::LatencyBased,
        auto_mode_enabled: true,
        max_retries: 3,
        ..Default::default()
    };
    for (name, mid) in [("p1", "a-model"), ("p2", "b-model")] {
        cfg.providers.push(Provider {
            name: name.into(),
            base_url: format!("http://{name}/v1"),
            disabled: false,
            headers: HashMap::new(),
            keys: vec![NamedKey {
                name: "主".into(),
                api_key: "k".into(),
            }],
            channels: vec![Channel {
                id: format!("ch-{name}"),
                name: format!("ch-{name}"),
                path: None,
                key_name: None,
                models: vec![ChannelModel {
                    name: mid.into(),
                    alias: None,
                    capabilities: vec![],
                    ..Default::default()
                }],
                weight: 1,
                rpm: None,
                retry: None,
                max_input_tokens: None,
            }],
            proxy: String::new(),
            ..Default::default()
        });
    }
    let h = health_map();
    let payload = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
    let cands = auto_candidates(&cfg, &payload, &h, None);
    assert_eq!(cands.len(), 2, "两个 provider 候选应合并");
}

#[test]
fn disabled_provider_excluded_from_candidates() {
    let mut cfg = GatewayConfig::default();
    cfg.routing = RoutingConfig {
        strategy: RoutingStrategy::LatencyBased,
        auto_mode_enabled: true,
        max_retries: 3,
        ..Default::default()
    };
    for (name, mid, dis) in [("p-on", "on-model", false), ("p-off", "off-model", true)] {
        cfg.providers.push(Provider {
            name: name.into(),
            base_url: format!("http://{name}/v1"),
            disabled: dis,
            headers: HashMap::new(),
            keys: vec![NamedKey {
                name: "主".into(),
                api_key: "k".into(),
            }],
            channels: vec![Channel {
                id: format!("ch-{name}"),
                name: format!("ch-{name}"),
                path: None,
                key_name: None,
                models: vec![ChannelModel {
                    name: mid.into(),
                    alias: None,
                    capabilities: vec![],
                    ..Default::default()
                }],
                weight: 1,
                rpm: None,
                retry: None,
                max_input_tokens: None,
            }],
            proxy: String::new(),
            ..Default::default()
        });
    }
    let h = health_map();
    let payload = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
    let cands = auto_candidates(&cfg, &payload, &h, None);
    assert_eq!(cands.len(), 1, "disabled provider 应排除");
    assert_eq!(cands[0].upstream_model, "on-model");
}

#[test]
fn tier_pro_filters_to_pro_with_vision() {
    // pro 档 + 当前轮带图（硬需求 vision）→ 只 class:pro 且带 vision 能力
    let mut cfg = GatewayConfig::default();
    cfg.routing = RoutingConfig {
        strategy: RoutingStrategy::LatencyBased,
        auto_mode_enabled: true,
        max_retries: 3,
        ..Default::default()
    };
    cfg.providers.push(Provider {
        name: "p1".into(),
        base_url: "http://x/v1".into(),
        disabled: false,
        headers: HashMap::new(),
        keys: vec![NamedKey {
            name: "主".into(),
            api_key: "k".into(),
        }],
        channels: vec![Channel {
            id: "ch1".into(),
            name: "ch1".into(),
            path: None,
            key_name: None,
            models: vec![
                ChannelModel {
                    name: "pro-vision".into(),
                    alias: None,
                    capabilities: vec!["vision".into()],
                    class: Some("pro".into()),
                    ..Default::default()
                },
                ChannelModel {
                    name: "pro-plain".into(),
                    alias: None,
                    capabilities: vec![],
                    class: Some("pro".into()),
                    ..Default::default()
                },
                ChannelModel {
                    name: "flash-vision".into(),
                    alias: None,
                    capabilities: vec!["vision".into()],
                    class: Some("flash".into()),
                    ..Default::default()
                },
            ],
            weight: 1,
            rpm: None,
            retry: None,
            max_input_tokens: None,
        }],
        proxy: String::new(),
        ..Default::default()
    });
    let h = health_map();
    // 当前轮带图 → 硬需求 vision
    let payload = serde_json::json!({"messages": [{"role": "user", "content": [
        {"type": "text", "text": "hi"}, {"type": "image_url", "image_url": {"url": "x"}}]}]});
    let cands = auto_candidates(&cfg, &payload, &h, Some("pro"));
    assert_eq!(
        cands.len(),
        1,
        "pro 档 + 带图 → 只 pro-vision（pro-plain 无 vision、flash 非 pro 档）"
    );
    assert_eq!(cands[0].upstream_model, "pro-vision");
}

#[tokio::test]
async fn strategy_least_busy_picks_fewer_requests() {
    let cfg = two_chan_cfg(RoutingStrategy::LeastBusy);
    let h = health_map();
    // ch1 已经接了 100 单，ch2 只有 1 单
    for _ in 0..100 {
        record_outcome(&h, "ch1", true, 0, &cfg.circuit_breaker, false, false).await;
    }
    record_outcome(&h, "ch2", true, 0, &cfg.circuit_breaker, false, false).await;
    // 最闲策略应选 ch2
    let sel = select_channel(&cfg, "my-model", &h);
    assert_eq!(sel.unwrap().channel.id, "ch2", "最闲应选请求数最低的");
}

#[tokio::test]
async fn strategy_weight_skews_to_heavy() {
    let mut cfg = two_chan_cfg(RoutingStrategy::Weight);
    // ch1 权重 9，ch2 权重 1
    cfg.providers[0].channels[0].weight = 9;
    cfg.providers[0].channels[1].weight = 1;
    let h = health_map();
    // 跑 200 次，权重高的应明显多（统计断言，非精确）
    let mut ch1_count = 0;
    for _ in 0..200 {
        if select_channel(&cfg, "my-model", &h).unwrap().channel.id == "ch1" {
            ch1_count += 1;
        }
    }
    assert!(
        ch1_count > 120,
        "权重 9:1，ch1 应显著多（实际 {ch1_count}/200）"
    );
}

#[tokio::test]
async fn strategy_shuffle_always_valid() {
    let cfg = two_chan_cfg(RoutingStrategy::SimpleShuffle);
    let h = health_map();
    // 随机策略每次都应返回合法通道（不 panic、是两个之一）
    for _ in 0..50 {
        let id = select_channel(&cfg, "my-model", &h).unwrap().channel.id;
        assert!(id == "ch1" || id == "ch2");
    }
}

#[test]
fn ordered_candidates_filters_by_capability() {
    let mut cfg = GatewayConfig::default();
    cfg.providers.push(Provider {
        name: "p1".into(),
        base_url: "http://x/v1".into(),
        disabled: false,
        headers: HashMap::new(),
        keys: vec![NamedKey {
            name: "k".into(),
            api_key: "k".into(),
        }],
        channels: vec![Channel {
            id: "ch-text".into(),
            name: "t".into(),
            path: None,
            key_name: None,
            models: vec![ChannelModel {
                name: "my-model".into(),
                alias: None,
                capabilities: vec![],
                ..Default::default()
            }],
            weight: 1,
            rpm: None,
            retry: None,
            max_input_tokens: None,
        }],
        proxy: String::new(),

        ..Default::default()
    });
    let h = health_map();
    // 模型存在但缺 vision 能力 → 能力过滤后空（调用点据此返回 409，不静默降级）
    assert!(ordered_candidates(&cfg, "my-model", &h, None, 0, &["vision".into()]).is_empty());
    // 无硬需求 → 正常命中
    assert!(!ordered_candidates(&cfg, "my-model", &h, None, 0, &[]).is_empty());
}

#[tokio::test]
async fn ordered_candidates_pin_first_and_chain() {
    let mut cfg = GatewayConfig::default();
    cfg.routing.max_retries = 3;
    cfg.providers.push(Provider {
        name: "p1".into(),
        base_url: "http://x/v1".into(),
        disabled: false,
        headers: HashMap::new(),
        keys: vec![NamedKey {
            name: "主".into(),
            api_key: "k".into(),
        }],
        channels: vec![
            Channel {
                id: "chA".into(),
                name: "a".into(),
                path: None,
                key_name: None,
                models: vec![ChannelModel {
                    name: "m".into(),
                    alias: Some("my-model".into()),
                    capabilities: vec![],
                    ..Default::default()
                }],
                weight: 1,
                rpm: None,
                retry: None,
                max_input_tokens: None,
            },
            Channel {
                id: "chB".into(),
                name: "b".into(),
                path: None,
                key_name: None,
                models: vec![ChannelModel {
                    name: "m".into(),
                    alias: Some("my-model".into()),
                    capabilities: vec![],
                    ..Default::default()
                }],
                weight: 1,
                rpm: None,
                retry: None,
                max_input_tokens: None,
            },
        ],
        proxy: String::new(),

        ..Default::default()
    });
    let h = health_map();
    // 无 pin：应返回两条候选（failover 链完整）
    let cands = ordered_candidates(&cfg, "my-model", &h, None, 0, &[]);
    assert_eq!(cands.len(), 2, "应返回完整 failover 链");
    // pin chB：应提到链首
    let cands2 = ordered_candidates(&cfg, "my-model", &h, Some("chB"), 0, &[]);
    assert_eq!(cands2[0].channel.id, "chB", "pin 通道应优先");
}

#[tokio::test]
async fn ordered_candidates_skips_disabled_provider() {
    let mut cfg = GatewayConfig::default();
    cfg.providers.push(Provider {
        name: "off".into(),
        base_url: "http://x/v1".into(),
        disabled: true,
        headers: HashMap::new(),
        keys: vec![NamedKey {
            name: "主".into(),
            api_key: "k".into(),
        }],
        channels: vec![Channel {
            id: "chOff".into(),
            name: "off".into(),
            path: None,
            key_name: None,
            models: vec![ChannelModel {
                name: "m".into(),
                alias: Some("my-model".into()),
                capabilities: vec![],
                ..Default::default()
            }],
            weight: 1,
            rpm: None,
            retry: None,
            max_input_tokens: None,
        }],
        proxy: String::new(),

        ..Default::default()
    });
    cfg.providers.push(Provider {
        name: "on".into(),
        base_url: "http://y/v1".into(),
        disabled: false,
        headers: HashMap::new(),
        keys: vec![NamedKey {
            name: "主".into(),
            api_key: "k".into(),
        }],
        channels: vec![Channel {
            id: "chOn".into(),
            name: "on".into(),
            path: None,
            key_name: None,
            models: vec![ChannelModel {
                name: "m".into(),
                alias: Some("my-model".into()),
                capabilities: vec![],
                ..Default::default()
            }],
            weight: 1,
            rpm: None,
            retry: None,
            max_input_tokens: None,
        }],
        proxy: String::new(),

        ..Default::default()
    });
    let h = health_map();
    let cands = ordered_candidates(&cfg, "my-model", &h, None, 0, &[]);
    assert_eq!(cands.len(), 1, "disabled provider 应被跳过");
    assert_eq!(cands[0].channel.id, "chOn");
}
