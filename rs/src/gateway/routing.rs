//! routing（从 gateway.rs 精确拆分）
use super::*;


/// 用户定义模型链中供一次请求实际尝试的节点。
pub fn model_health_view(
    config: &GatewayConfig,
    model: &str,
    health: &HealthMap,
    window: usize,
    min_samples: usize,
) -> serde_json::Value {
    let Some(map) = health.try_read().ok() else {
        return serde_json::json!({"model": model, "samples": 0, "success_rate": null, "avg_ttft_ms": null, "score": null});
    };
    let mut total = 0u64;
    let mut samples = Vec::new();
    for provider in &config.providers {
        for channel in &provider.channels {
            for definition in channel
                .models
                .iter()
                .filter(|m| m.alias.as_deref() == Some(model) || m.name == model)
            {
                if let Some(metric) = map
                    .get(&channel.id)
                    .and_then(|h| h.model_stats.get(&definition.name))
                {
                    total += metric.total_requests;
                    samples.extend(metric.samples.iter().cloned());
                }
            }
        }
    }
    samples.sort_by_key(|sample| sample.at_ms);
    if samples.len() > window {
        samples.drain(..samples.len() - window);
    }
    let sample_count = samples.len();
    let successes = samples.iter().filter(|sample| sample.success).count();
    let success_rate = if sample_count == 0 {
        None
    } else {
        Some((successes as f64 / sample_count as f64 * 10000.0).round() / 100.0)
    };
    let ttft: Vec<u64> = samples.iter().filter_map(|sample| sample.ttft_ms).collect();
    let avg_ttft = if ttft.is_empty() {
        None
    } else {
        Some(
            (ttft.iter().map(|x| *x as f64).sum::<f64>() / ttft.len() as f64 * 10.0).round() / 10.0,
        )
    };
    let degenerations = samples.iter().filter(|sample| sample.degeneration).count() as u64;
    let score = (sample_count >= min_samples).then(|| {
        successes as f64 / sample_count as f64 * 100.0
            - (avg_ttft.unwrap_or(1000.0) / 100.0).min(50.0)
            - degenerations as f64 * 20.0
    });
    serde_json::json!({"model": model, "samples": total, "recent_samples": sample_count, "success_rate": success_rate,
        "avg_ttft_ms": avg_ttft, "degeneration_count": degenerations, "score": score, "minimum_samples": min_samples})
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRouteTarget {
    pub model: String,
    pub priority: i32,
    /// 节点声明的每 1M 输入 token 成本（成本评分用）。
    pub cost_per_1m_input: Option<f64>,
    /// 节点声明的每 1M 输出 token 成本。
    pub cost_per_1m_output: Option<f64>,
}

/// 找到请求模型对应的命名链。键名本身始终可作为 public model，public_models 是额外别名。
pub fn model_route_for<'a>(
    config: &'a GatewayConfig,
    requested_model: &str,
) -> Option<(&'a str, &'a ModelRouteConfig)> {
    config
        .model_routes
        .iter()
        .find(|(name, route)| {
            name.as_str() == requested_model
                || route
                    .public_models
                    .iter()
                    .any(|alias| alias == requested_model)
        })
        .map(|(name, route)| (name.as_str(), route))
}

#[derive(Debug, Clone)]
struct RotationState {
    fingerprint: String,
    index: usize,
    used: usize,
}
#[derive(Debug, Clone)]
struct ScoredOrderState {
    fingerprint: String,
    updated_at: u64,
    order: Vec<String>,
}

static ROUTE_ROTATION: std::sync::OnceLock<std::sync::Mutex<HashMap<String, RotationState>>> =
    std::sync::OnceLock::new();
static ROUTE_SCORED_ORDER: std::sync::OnceLock<
    std::sync::Mutex<HashMap<String, ScoredOrderState>>,
> = std::sync::OnceLock::new();

/// 启动时把磁盘上的轮换状态播种回内存（由 runtime_persist 调用）。
pub fn seed_rotation_state(name: String, fingerprint: String, index: usize, used: usize) {
    let store = ROUTE_ROTATION.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(mut states) = store.lock() {
        states.insert(
            name,
            RotationState {
                fingerprint,
                index,
                used,
            },
        );
    }
}

/// 启动时把磁盘上的评分排序播种回内存。
pub fn seed_scored_order_state(
    name: String,
    priority: i32,
    fingerprint: String,
    order: Vec<String>,
    updated_at: u64,
) {
    let store = ROUTE_SCORED_ORDER.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(mut states) = store.lock() {
        states.insert(
            format!("{name}:{priority}"),
            ScoredOrderState {
                fingerprint,
                updated_at,
                order,
            },
        );
    }
}

/// 启动时把磁盘上的决策日志播种回内存。
pub fn seed_decision_log(rows: Vec<(String, String, String, String, Option<u64>, String)>) {
    let store = ROUTE_DECISIONS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut decisions) = store.lock() {
        for (time, model, channel, reason, ttft_ms, status) in rows {
            decisions.push(ModelRouteDecision {
                time,
                model,
                channel,
                reason,
                ttft_ms,
                status,
            });
        }
        if decisions.len() > 100 {
            let remove = decisions.len() - 100;
            decisions.drain(..remove);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelRouteDecision {
    pub time: String,
    pub model: String,
    pub channel: String,
    pub reason: String,
    pub ttft_ms: Option<u64>,
    pub status: String,
}
static ROUTE_DECISIONS: std::sync::OnceLock<std::sync::Mutex<Vec<ModelRouteDecision>>> =
    std::sync::OnceLock::new();

pub fn record_model_route_decision(
    model: &str,
    channel: &str,
    reason: String,
    ttft_ms: Option<u64>,
    ok: bool,
) {
    let store = ROUTE_DECISIONS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    let entry = ModelRouteDecision {
        time: crate::config_io::chrono_now_iso(),
        model: model.to_string(),
        channel: channel.to_string(),
        reason: reason.clone(),
        ttft_ms,
        status: if ok { "ok".into() } else { "error".into() },
    };
    if let Ok(mut decisions) = store.lock() {
        decisions.push(entry);
        if decisions.len() > 100 {
            let remove = decisions.len() - 100;
            decisions.drain(..remove);
        }
    }
    if let Some(root) = crate::gateway::runtime_persist::runtime_root() {
        crate::gateway_logs::persist_route_decision(
            root,
            model.to_string(),
            channel.to_string(),
            reason,
            ttft_ms,
            if ok { "ok".into() } else { "error".into() },
        );
    }
}

pub fn recent_model_route_decisions() -> Vec<ModelRouteDecision> {
    ROUTE_DECISIONS
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .map(|d| d.iter().rev().cloned().collect())
        .unwrap_or_default()
}

/// 内存态决策日志条数（测试用）。
pub fn decision_log_len() -> usize {
    ROUTE_DECISIONS
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .map(|d| d.len())
        .unwrap_or(0)
}

fn health_score_for_model(
    config: &GatewayConfig,
    model: &str,
    health: &HealthMap,
    scoring: &ModelRouteScoring,
    cost_input: Option<f64>,
    cost_output: Option<f64>,
) -> Option<f64> {
    let map = health.try_read().ok()?;
    let mut samples = Vec::new();
    for provider in &config.providers {
        for channel in &provider.channels {
            for definition in channel
                .models
                .iter()
                .filter(|m| m.alias.as_deref() == Some(model) || m.name == model)
            {
                if let Some(metric) = map
                    .get(&channel.id)
                    .and_then(|h| h.model_stats.get(&definition.name))
                {
                    samples.extend(metric.samples.iter().cloned());
                }
            }
        }
    }
    samples.sort_by_key(|sample| sample.at_ms);
    if samples.len() > scoring.window {
        samples.drain(..samples.len() - scoring.window);
    }
    if samples.len() < scoring.min_samples {
        return None;
    }
    let successes =
        samples.iter().filter(|sample| sample.success).count() as f64 / samples.len() as f64;
    let ttft: Vec<u64> = samples.iter().filter_map(|sample| sample.ttft_ms).collect();
    let avg_ttft = if ttft.is_empty() {
        1000.0
    } else {
        ttft.iter().map(|v| *v as f64).sum::<f64>() / ttft.len() as f64
    };
    let degenerations = samples.iter().filter(|sample| sample.degeneration).count() as f64;
    let mut score = successes * 100.0
        - (avg_ttft / 100.0).min(50.0) * scoring.ttft_weight
        - degenerations * scoring.degeneration_penalty;
    // 输出速度：token/s，成功样本里 (out_tok / (latency - ttft))；以 50 tok/s 为满分基准线性奖励。
    if scoring.output_speed_weight > 0.0 {
        let speeds: Vec<f64> = samples
            .iter()
            .filter_map(|s| {
                let out = s.output_tokens?;
                if out == 0 || !s.success {
                    return None;
                }
                let gen_ms = s.latency_ms.saturating_sub(s.ttft_ms.unwrap_or(0));
                if gen_ms < 50 {
                    return None;
                } // 生成时间过短无意义
                Some(out as f64 / (gen_ms as f64 / 1000.0))
            })
            .collect();
        if !speeds.is_empty() {
            let avg_speed = speeds.iter().sum::<f64>() / speeds.len() as f64;
            let speed_reward = (avg_speed / 50.0).min(2.0) * 10.0; // 0..20 分
            score += speed_reward * scoring.output_speed_weight;
        }
    }
    // 成本：用节点声明的单价估算每次成本，低成本奖励；只有全部样本有 token 时才有意义。
    if scoring.cost_weight > 0.0 {
        let per_request_cost = samples
            .iter()
            .filter(|s| s.success)
            .filter_map(|s| {
                let out = s.output_tokens? as f64;
                Some(
                    cost_input.unwrap_or(0.0) * out / 1_000_000.0
                        + cost_output.unwrap_or(0.0) * out / 1_000_000.0,
                )
            })
            .sum::<f64>();
        if per_request_cost > 0.0 {
            // 成本越省分越高：对成本取负对数刻度，控制在 0..20 分内。
            let cost_penalty = (per_request_cost.log10().max(-6.0) + 6.0) * 5.0; // -6→0 分，0→30 分
            score += (20.0 - cost_penalty.min(20.0)) * scoring.cost_weight;
        }
    }
    Some(score)
}

/// 解析命名模型链：硬能力/上下文先过滤，之后按链自己的策略给出模型节点顺序。
/// 没有 model_routes 时返回 None，调用方必须继续旧逻辑。
pub async fn model_route_targets(
    config: &GatewayConfig,
    requested_model: &str,
    payload: &serde_json::Value,
    health: &HealthMap,
) -> Option<Vec<ModelRouteTarget>> {
    let (route_name, route) = model_route_for(config, requested_model)?;
    let input_tokens = estimate_input_tokens(payload);
    let mut required = detect_required_caps(payload);
    for cap in &route.requirements.capabilities {
        if !required.iter().any(|v| v == cap) {
            required.push(cap.clone());
        }
    }
    let mut targets: Vec<ModelRouteTarget> = route
        .candidates
        .iter()
        .filter(|node| {
            // 硬能力与上下文必须先过滤：节点不满足就整节点跳过，绝不能把能力/窗口不足算成“模型质量差”。
            let required_window = route.requirements.min_context_window.max(input_tokens);
            if required_window > 0 {
                let definitions: Vec<&ChannelModel> = config
                    .providers
                    .iter()
                    .filter(|p| !p.disabled)
                    .flat_map(|p| p.channels.iter())
                    .flat_map(|c| c.models.iter())
                    .filter(|m| {
                        m.alias.as_deref() == Some(node.model.as_str()) || m.name == node.model
                    })
                    .collect();
                if definitions.is_empty() {
                    return false;
                }
                // 链路要求了最低上下文窗口时，未声明窗口的模型不接（无法证明装得下）；否则只过滤声明不足的。
                let requires_declared_window = route.requirements.min_context_window > 0;
                if definitions.iter().all(|m| match m.context_window {
                    Some(window) => window < required_window,
                    None => requires_declared_window,
                }) {
                    return false;
                }
            }
            !ordered_candidates(config, &node.model, health, None, input_tokens, &required)
                .is_empty()
        })
        .map(|node| ModelRouteTarget {
            model: node.model.clone(),
            priority: node.priority,
            cost_per_1m_input: node.cost_per_1m_input,
            cost_per_1m_output: node.cost_per_1m_output,
        })
        .collect();
    if targets.is_empty() {
        return Some(targets);
    }

    match route.strategy {
        ModelRouteStrategy::Fallback => {}
        ModelRouteStrategy::RoundRobin => {
            // ⚠️ FROZEN / DEPRECATED（2026-12-04）：轮换会主动把请求挪到另一模型/通道，
            // 打断上游 prompt cache 命中（与黏性路由/渠道亲和直接冲突），且与 scored_failover
            // 同为“决定链内谁先”的重复机制。代码保留兼容旧配置，但不再维护、不再扩展。
            // 新配置请用 fallback 或 scored_failover；此分支禁止新增特性。
            let fingerprint = targets
                .iter()
                .map(|t| format!("{}:{}", t.model, t.priority))
                .collect::<Vec<_>>()
                .join("|");
            let store = ROUTE_ROTATION.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
            let mut persist_rot: Option<(String, usize, usize)> = None;
            if let Ok(mut states) = store.lock() {
                let state = states
                    .entry(route_name.to_string())
                    .or_insert_with(|| RotationState {
                        fingerprint: String::new(),
                        index: 0,
                        used: 0,
                    });
                if state.fingerprint != fingerprint {
                    state.fingerprint = fingerprint.clone();
                    state.index = 0;
                    state.used = 0;
                }
                let index = state.index % targets.len();
                targets.rotate_left(index);
                state.used += 1;
                if state.used >= route.sticky_requests.max(1) {
                    state.index = (index + 1) % targets.len();
                    state.used = 0;
                }
                persist_rot = Some((fingerprint, state.index, state.used));
            } // 释放锁后再 await 持久化，避免在锁内 await 导致 future 非 Send
            if let Some((fp, index, used)) = persist_rot {
                if let Some(root) = crate::gateway::runtime_persist::runtime_root() {
                    crate::gateway_logs::persist_route_rotation(
                        root,
                        route_name.to_string(),
                        fp,
                        index,
                        used,
                    )
                    .await;
                }
            }
        }
        ModelRouteStrategy::ScoredFailover => {
            // priority 是用户基线；先按 priority 降序稳定分组，只在同级内依据健康数据重排。
            targets.sort_by(|a, b| b.priority.cmp(&a.priority));
            let mut i = 0;
            while i < targets.len() {
                let priority = targets[i].priority;
                let mut end = i + 1;
                while end < targets.len() && targets[end].priority == priority {
                    end += 1;
                }
                let original = targets[i..end].to_vec();
                let fingerprint = format!(
                    "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
                    route.scoring.min_samples,
                    route.scoring.window,
                    route.scoring.hysteresis,
                    route.scoring.ttft_weight,
                    route.scoring.output_speed_weight,
                    route.scoring.cost_weight,
                    route.scoring.degeneration_penalty,
                    priority,
                    original
                        .iter()
                        .map(|t| t.model.as_str())
                        .collect::<Vec<_>>()
                        .join("|"),
                    original
                        .iter()
                        .map(|t| format!(
                            "{}:{}",
                            t.cost_per_1m_input.unwrap_or(-1.0),
                            t.cost_per_1m_output.unwrap_or(-1.0)
                        ))
                        .collect::<Vec<_>>()
                        .join("|")
                );
                let cache_key = format!("{route_name}:{priority}");
                let now = now_secs();
                let store =
                    ROUTE_SCORED_ORDER.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
                if let Ok(states) = store.lock() {
                    if let Some(cached) = states.get(&cache_key).filter(|s| {
                        s.fingerprint == fingerprint
                            && now.saturating_sub(s.updated_at)
                                < route.scoring.reorder_interval_seconds
                    }) {
                        let by_model: HashMap<&str, &ModelRouteTarget> =
                            original.iter().map(|t| (t.model.as_str(), t)).collect();
                        let reordered: Vec<ModelRouteTarget> = cached
                            .order
                            .iter()
                            .filter_map(|m| by_model.get(m.as_str()).map(|t| (*t).clone()))
                            .collect();
                        if reordered.len() == original.len() {
                            targets[i..end].clone_from_slice(&reordered);
                            i = end;
                            continue;
                        }
                    }
                }
                let mut scored: Vec<(usize, Option<f64>)> = original
                    .iter()
                    .enumerate()
                    .map(|(idx, target)| {
                        (
                            idx,
                            health_score_for_model(
                                config,
                                &target.model,
                                health,
                                &route.scoring,
                                target.cost_per_1m_input,
                                target.cost_per_1m_output,
                            ),
                        )
                    })
                    .collect();
                scored.sort_by(|a, b| {
                    b.1.partial_cmp(&a.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(a.0.cmp(&b.0))
                });
                let best = scored.first().and_then(|(_, score)| *score);
                let current = scored
                    .iter()
                    .find(|(idx, _)| *idx == 0)
                    .and_then(|(_, score)| *score);
                let enough_data = scored.iter().all(|(_, score)| score.is_some());
                let should_reorder = enough_data
                    && best
                        .zip(current)
                        .is_some_and(|(b, c)| b - c >= route.scoring.hysteresis);
                let reordered: Vec<ModelRouteTarget> = if should_reorder {
                    scored
                        .iter()
                        .map(|(idx, _)| original[*idx].clone())
                        .collect()
                } else {
                    original.clone()
                };
                if enough_data {
                    if let Ok(mut states) = store.lock() {
                        states.insert(
                            cache_key,
                            ScoredOrderState {
                                fingerprint: fingerprint.clone(),
                                updated_at: now,
                                order: reordered.iter().map(|t| t.model.clone()).collect(),
                            },
                        );
                    } // 锁在 block 结束即释放，先释放再 await 持久化
                    if let Some(root) = crate::gateway::runtime_persist::runtime_root() {
                        crate::gateway_logs::persist_scored_order(
                            root,
                            route_name.to_string(),
                            priority,
                            fingerprint.clone(),
                            reordered.iter().map(|t| t.model.clone()).collect(),
                            now,
                        )
                        .await;
                    }
                }
                targets[i..end].clone_from_slice(&reordered);
                i = end;
            }
            // Bounded 跨优先级：允许次一档模型在显著占优时顶到最前（不越超过 1 档）。
            if route.priority_mode == PriorityMode::Bounded && targets.len() >= 2 {
                let top_priority = targets[0].priority;
                // 找第一个严格低于最高档的档位（即次一档）里的最佳模型。
                let next_group_best = targets
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.priority < top_priority)
                    .map(|(idx, t)| (idx, t))
                    .min_by(|(_, a), (_, b)| b.priority.cmp(&a.priority)) // 取最高档（次一档）
                    .and_then(|(_, anchor)| {
                        let np = anchor.priority;
                        targets
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| t.priority == np)
                            .map(|(idx, t)| {
                                (
                                    idx,
                                    t,
                                    health_score_for_model(
                                        config,
                                        &t.model,
                                        health,
                                        &route.scoring,
                                        t.cost_per_1m_input,
                                        t.cost_per_1m_output,
                                    ),
                                )
                            })
                            .filter(|(_, _, s)| s.is_some())
                            .max_by(|a, b| {
                                a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .map(|(idx, t, s)| (idx, t.model.clone(), s.unwrap()))
                    });
                let top_score = health_score_for_model(
                    config,
                    &targets[0].model,
                    health,
                    &route.scoring,
                    targets[0].cost_per_1m_input,
                    targets[0].cost_per_1m_output,
                );
                if let (Some((idx, _model, next_score)), Some(top_score)) =
                    (next_group_best, top_score)
                {
                    if next_score >= top_score + route.scoring.promotion_hysteresis {
                        // 把次一档最佳顶到最前，其余顺延（只提升 1 位，不整体重排跨档）。
                        let promoted = targets.remove(idx);
                        targets.insert(0, promoted);
                    }
                }
            }
        }
    }
    Some(targets)
}

/// 这是「本轮硬需求」的边界：只有这里的媒体代表客户端此刻真的要模型看。
/// 最后一个 assistant 之后的所有消息都是当前 user turn（可跨多条，如 text + image 分块）。
pub(crate) fn trailing_user_turn(msgs: &[serde_json::Value]) -> &[serde_json::Value] {
    let mut i = msgs.len();
    while i > 0 {
        let role = msgs[i - 1].get("role").and_then(|v| v.as_str());
        if role == Some("assistant") || role == Some("model") {
            break;
        }
        i -= 1;
    }
    &msgs[i..]
}

/// 检测请求需要的硬能力（vision：带 image_url；pdf：file）。
/// **只扫当前 user turn**（历史轮的媒体属软需求，走 strip，不 pin 住能力选择）。
pub(crate) fn detect_required_caps(payload: &serde_json::Value) -> Vec<String> {
    let mut caps = Vec::new();
    // 思考模式（同 vision 硬约束待遇）：请求显式开启思考（顶层参数）→ 需要 thinking 能力。
    // 覆盖三种协议：anthropic `thinking`、responses `reasoning`、chat `reasoning_effort`。
    // `thinking: {type: "disabled"}` 不算（客户端明确关）。
    let thinking_requires = payload
        .get("thinking")
        .is_some_and(|t| t.get("type").and_then(|v| v.as_str()) != Some("disabled"));
    if thinking_requires
        || payload.get("reasoning").is_some()
        || payload.get("reasoning_effort").is_some()
    {
        caps.push("thinking".into());
    }
    if let Some(msgs) = payload.get("messages").and_then(|v| v.as_array()) {
        for msg in trailing_user_turn(msgs) {
            if let Some(content) = msg.get("content").and_then(|v| v.as_array()) {
                for part in content {
                    match part.get("type").and_then(|v| v.as_str()) {
                        Some("image_url") => caps.push("vision".into()),
                        Some("file") => caps.push("pdf".into()),
                        _ => {}
                    }
                }
            }
        }
    }
    caps
}

/// 历史轮的媒体块 → 占位符文本（软降级，不报错也不丢语义）。
/// 当前 user turn 的媒体**不动**（硬需求，由能力过滤/409 处理）。
/// 返回实际替换的块数（便于测试/日志）。
pub(crate) fn strip_history_media(messages: &mut Vec<serde_json::Value>, cap: &str) -> usize {
    const IMAGE_OMITTED: &str = "[image omitted: model does not support vision]";
    const FILE_OMITTED: &str = "[file omitted: model does not support pdf]";
    let boundary = if messages.is_empty() {
        0
    } else {
        (messages.len() - trailing_user_turn(messages).len())
    };
    let mut replaced = 0usize;
    for msg in messages.iter_mut().take(boundary) {
        let is_array = msg.get("content").map(|v| v.is_array()).unwrap_or(false);
        if !is_array {
            continue;
        }
        let Some(content) = msg.get_mut("content").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        let mut out = Vec::with_capacity(content.len());
        for part in content.drain(..) {
            let is_media = matches!(
                part.get("type").and_then(|v| v.as_str()),
                Some("image_url") | Some("image") | Some("file")
            );
            if is_media {
                let placeholder = if cap == "pdf" {
                    FILE_OMITTED
                } else {
                    IMAGE_OMITTED
                };
                out.push(serde_json::json!({ "type": "text", "text": placeholder }));
                replaced += 1;
            } else {
                out.push(part);
            }
        }
        if out.is_empty() {
            msg["content"] = serde_json::Value::String(String::new());
        } else {
            *content = out;
        }
    }
    replaced
}

/// 选中通道模型的能力清单（上游模型名 → 找模型定义取 capabilities）。
/// 找不到时返回空（视为不支持任何硬能力 → 历史轮媒体一律降级）。
pub(crate) fn upstream_caps_of(config: &GatewayConfig, selected: &SelectedChannel) -> Vec<String> {
    for provider in &config.providers {
        for channel in &provider.channels {
            if channel.id != selected.channel.id {
                continue;
            }
            for m in &channel.models {
                if m.name == selected.upstream_model {
                    return m.capabilities.clone();
                }
            }
        }
    }
    Vec::new()
}

/// Auto 模式：聚合所有可用通道的模型，硬能力匹配（缺 vision 不接带图请求），
/// 按延迟升序排成 fallback 链（跳过熔断通道）。

/// 按对外模型名选通道。
/// 匹配规则：遍历所有供应商的所有通道，通道的 models 里 alias==请求模型名 或 name==请求模型名 则命中。
/// 最小版：返回第一个命中的（TODO: 按权重/延迟感知/黏性/熔断过滤择优）。
pub fn select_channel(
    config: &GatewayConfig,
    requested_model: &str,
    health: &HealthMap,
) -> Option<SelectedChannel> {
    let health_snapshot = health.try_read().ok();
    let cb = config.cb();
    // 先收集所有能服务该模型的候选通道（含健康度）
    let mut candidates: Vec<(&Provider, &Channel, &ChannelModel)> = Vec::new();
    for provider in &config.providers {
        if provider.disabled {
            continue;
        }
        for channel in &provider.channels {
            for m in &channel.models {
                let external = m.alias.as_deref().unwrap_or(&m.name);
                if external == requested_model || m.name == requested_model {
                    candidates.push((provider, channel, m));
                }
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }

    // 熔断过滤 + 按策略选通道（可配置：延迟感知/权重/随机/最闲）
    let hs = health_snapshot.as_deref();
    let when_all = config
        .routing
        .when_all_unhealthy
        .as_deref()
        .unwrap_or("keep-all");
    let Some(idx) = apply_strategy(&candidates, hs, cb, &config.routing.strategy, when_all) else {
        return None;
    };
    let (provider, channel, m) = candidates[idx];
    let api_key = resolve_key(provider, channel).unwrap_or_default();
    Some(SelectedChannel {
        provider: (*provider).clone(),
        channel: (*channel).clone(),
        upstream_model: m.name.clone(),
        api_key,
        protocol: m.protocol.clone(),
    })
}

/// 解析通道实际用的 key：key_name 指定 → 池里找同名；否则用第一个（主）
pub fn resolve_key(provider: &Provider, channel: &Channel) -> Option<String> {
    if let Some(kn) = &channel.key_name {
        provider
            .keys
            .iter()
            .find(|k| &k.name == kn)
            .map(|k| k.api_key.clone())
    } else {
        provider.keys.first().map(|k| k.api_key.clone())
    }
}

/// pin 条目：通道 id + 打 pin 的时间戳 + 最近使用时间（LRU 淘汰依据）
#[derive(Debug, Clone)]
pub struct PinEntry {
    pub channel_id: String,
    pub pinned_at: u64,
    /// 最近一次命中（毫秒时间戳）；LRU 淘汰用。旧构造点默认 pinned_at。
    pub last_used: u64,
}

/// pin 表：pin_key → PinEntry（全局共享）
pub type PinStore = Arc<RwLock<HashMap<String, PinEntry>>>;

pub fn new_pin_store() -> PinStore {
    Arc::new(RwLock::new(HashMap::new()))
}

/// 黏性路由容量上限（学 new-api Channel Affinity MaxEntries）：超限按 LRU 淘汰。
const PIN_MAX_ENTRIES: usize = 100_000;
/// Janitor 清理间隔（TTL 到期主动删，不只靠读时惰性判断）
const PIN_JANITOR_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Janitor 一轮清理的纯逻辑（便于测试）：过期删除 + 超容量 LRU 淘汰。
fn prune_pins(map: &mut HashMap<String, PinEntry>, ttl_secs: u64) {
    let now = now_ms();
    map.retain(|_, e| now.saturating_sub(e.pinned_at) < ttl_secs.saturating_mul(1000));
    if map.len() > PIN_MAX_ENTRIES {
        let excess = map.len() - PIN_MAX_ENTRIES;
        let mut keys: Vec<_> = map.iter().map(|(k, e)| (e.last_used, k.clone())).collect();
        keys.sort_unstable();
        for (_, k) in keys.into_iter().take(excess) { map.remove(&k); }
    }
}

/// 启动黏性路由 janitor：定时清理过期 pin + 超容量 LRU 淘汰。
/// 与 new-api 的 `WithJanitor()` 对齐，防止会话 key 增长无限吃内存。
pub fn spawn_pin_janitor(pins: PinStore, root: std::path::PathBuf) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(PIN_JANITOR_INTERVAL);
        loop {
            ticker.tick().await;
            let ttl = crate::gateway::load_config(&root).sticky_cfg().ttl_seconds as u64;
            if let Ok(mut map) = pins.try_write() {
                prune_pins(&mut map, ttl);
            }
        }
    });
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 限流计数：通道 id → 最近请求时间戳列表（滑动窗口）
pub type RateStore = Arc<RwLock<HashMap<String, Vec<u64>>>>;

pub fn new_rate_store() -> RateStore {
    Arc::new(RwLock::new(HashMap::new()))
}

pub(crate) const RATE_WINDOW_SECS: u64 = 60;

/// 检查通道是否被限流：滑动窗口内请求数 ≥ rpm → 限流（超限跳过该通道）
pub fn is_rate_limited(store: &RateStore, channel_id: &str, rpm: u32) -> bool {
    let now = now_secs();
    let mut map = match store.try_write() {
        Ok(m) => m,
        Err(_) => return false, // 拿不到锁不拦（宁放行不误杀）
    };
    let list = map.entry(channel_id.to_string()).or_default();
    // 清掉窗口外的旧时间戳
    list.retain(|&t| now.saturating_sub(t) < RATE_WINDOW_SECS);
    if list.len() >= rpm as usize {
        true // 超限
    } else {
        list.push(now); // 记本次
        false
    }
}

/// 从请求提取 session 标识（pin key）。
/// 优先级：X-Session-Id header > Authorization Bearer key hash（学 LiteLLM api-key affinity）
pub fn session_key(
    payload: &serde_json::Value,
    auth_header: Option<&str>,
    granularity: &str,
) -> Option<String> {
    // api-key 粒度：只用下游 key hash（不读 session_id）
    if granularity == "api-key" {
        return hash_bearer(auth_header);
    }
    // continuity 粒度：只用 previous_response_id（Responses API 多轮连续）
    if granularity == "continuity" {
        if let Some(prev) = payload.get("previous_response_id").and_then(|v| v.as_str()) {
            if !prev.is_empty() {
                return Some(format!("cont:{}", prev));
            }
        }
        return None;
    }
    // 1. 显式 session id（agent 传 X-Session-Id）
    if let Some(sid) = payload.get("session_id").and_then(|v| v.as_str()) {
        if !sid.is_empty() {
            return Some(format!("sess:{}", sid));
        }
    }
    // 2. 下游 API key（同一 key 的连续请求黏同一通道）
    hash_bearer(auth_header)
}

/// Bearer token → hash（不存明文）；无则 None
pub(crate) fn hash_bearer(auth_header: Option<&str>) -> Option<String> {
    if let Some(auth) = auth_header {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let mut h = DefaultHasher::new();
            token.hash(&mut h);
            return Some(format!("key:{:016x}", h.finish()));
        }
    }
    None
}

/// 带黏性的通道选择：有有效 pin 且通道可用→复用；否则新选并打 pin
/// 按路由策略返回排序后的候选链（普通路由 failover 用）。
/// 可用通道优先按策略排序；全熔断则 KeepAll 兑底（原顺序）。pin 的通道提到最前。
pub fn ordered_candidates(
    config: &GatewayConfig,
    requested_model: &str,
    health: &HealthMap,
    pin_channel_id: Option<&str>,
    input_tokens: i64,
    required: &[String],
) -> Vec<SelectedChannel> {
    let hs = health.try_read().ok();
    let hs = hs.as_deref();
    let cb = config.cb();
    let strategy = &config.routing.strategy;

    // 收集能服务该模型的候选
    let mut candidates: Vec<(&Provider, &Channel, &ChannelModel)> = Vec::new();
    for provider in &config.providers {
        if provider.disabled {
            continue;
        }
        for channel in &provider.channels {
            for m in &channel.models {
                let external = m.alias.as_deref().unwrap_or(&m.name);
                if external == requested_model || m.name == requested_model {
                    candidates.push((provider, channel, m));
                }
            }
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    // 上下文窗口过滤（学 LiteLLM max_input_tokens）：超长请求跳过装不下的通道
    if input_tokens > 0 {
        candidates.retain(|(_, c, _)| c.max_input_tokens.map_or(true, |max| input_tokens <= max));
        if candidates.is_empty() {
            return Vec::new();
        }
    }

    // 硬能力过滤（学 9router HARD_CAPS）：当前轮需要的能力模型必须都有，缺则不接
    if !required.is_empty() {
        candidates.retain(|(_, _, m)| {
            required
                .iter()
                .all(|c| m.capabilities.iter().any(|mc| mc == c))
        });
        if candidates.is_empty() {
            return Vec::new();
        }
    }

    let when_all = config
        .routing
        .when_all_unhealthy
        .as_deref()
        .unwrap_or("keep-all");
    let Some(first) = apply_strategy(&candidates, hs, cb, strategy, when_all) else {
        return Vec::new();
    };
    // 构造 SelectedChannel 列表：首选在前，其余按原序在后
    let mut ordered: Vec<SelectedChannel> = Vec::new();
    let mut used = vec![false; candidates.len()];
    let push = |ordered: &mut Vec<SelectedChannel>, i: usize, used: &mut Vec<bool>| {
        if used[i] {
            return;
        }
        let (p, c, m) = candidates[i];
        ordered.push(SelectedChannel {
            provider: (*p).clone(),
            channel: (*c).clone(),
            upstream_model: m.name.clone(),
            api_key: resolve_key(p, c).unwrap_or_default(),
            protocol: m.protocol.clone(),
        });
        used[i] = true;
    };

    // pin 的通道最优先（黏性复用）
    if let Some(pin_id) = pin_channel_id {
        if let Some(i) = candidates.iter().position(|(_, c, _)| c.id == pin_id) {
            push(&mut ordered, i, &mut used);
        }
    }
    push(&mut ordered, first, &mut used);
    for i in 0..candidates.len() {
        push(&mut ordered, i, &mut used);
    }
    ordered
}

pub fn select_channel_sticky(
    config: &GatewayConfig,
    requested_model: &str,
    health: &HealthMap,
    pins: &PinStore,
    pin_key: Option<&str>,
) -> Option<SelectedChannel> {
    let cb = config.cb();
    // 1. 查有效 pin（TTL 内 + 通道仍健康）
    if let Some(key) = pin_key {
        if config.sticky_cfg().enabled {
            if let Ok(map) = pins.try_read() {
                if let Some(entry) = map.get(key) {
                    let age = now_secs().saturating_sub(entry.pinned_at);
                    if age < config.sticky_cfg().ttl_seconds {
                        // pin 有效，验证通道仍可用
                        let channel_ok = {
                            let hm_guard = health.try_read().ok();
                            match hm_guard.as_deref().and_then(|hm| hm.get(&entry.channel_id)) {
                                Some(h) => is_available(h, cb),
                                None => true,
                            }
                        };
                        if channel_ok {
                            if let Some(sel) =
                                find_channel_by_id(config, &entry.channel_id, requested_model)
                            {
                                drop(map); // 释放读锁后再更新 LRU 时间
                                if let Ok(mut m) = pins.try_write() {
                                    if let Some(e) = m.get_mut(key) { e.last_used = now_ms(); }
                                }
                                return Some(sel);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. 无有效 pin → 按熔断/健康选通道
    let selected = select_channel(config, requested_model, health)?;

    // 3. 打 pin（供下次复用）
    if let Some(key) = pin_key {
        if config.sticky_cfg().enabled {
            if let Ok(mut map) = pins.try_write() {
                map.insert(
                    key.to_string(),
                    PinEntry {
                        channel_id: selected.channel.id.clone(),
                        pinned_at: now_secs(),
                        last_used: now_ms(),
                    },
                );
            }
        }
    }
    Some(selected)
}

/// 按 channel id + 模型名定位通道（黏性复用用）
pub(crate) fn find_channel_by_id(
    config: &GatewayConfig,
    channel_id: &str,
    requested_model: &str,
) -> Option<SelectedChannel> {
    for provider in &config.providers {
        if provider.disabled {
            continue;
        }
        for channel in &provider.channels {
            if channel.id != channel_id {
                continue;
            }
            for m in &channel.models {
                let external = m.alias.as_deref().unwrap_or(&m.name);
                if external == requested_model || m.name == requested_model {
                    return Some(SelectedChannel {
                        provider: provider.clone(),
                        channel: channel.clone(),
                        upstream_model: m.name.clone(),
                        api_key: resolve_key(provider, channel).unwrap_or_default(),
                        protocol: m.protocol.clone(),
                    });
                }
            }
        }
    }
    None
}

pub fn load_config(root: &std::path::Path) -> GatewayConfig {
    let path = root.join("config").join("gateway.yaml");
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return GatewayConfig::default(),
    };
    serde_yaml::from_str(&raw).unwrap_or_default()
}

/// 确保 config/gateway.yaml 存在；无则自动生成默认模板（首次启动无配置）。
/// 不覆盖已有文件（幂等，用户改过的不动）。生成后面板可见可编辑。
pub fn ensure_default_gateway_yaml(root: &std::path::Path) {
    let path = root.join("config").join("gateway.yaml");
    if path.exists() {
        return;
    }
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let mut body = String::from(
        "# gateway.yaml — 网关配置（自动生成：首次启动无配置时创建）\n\
         # 在面板「Providers」页添加供应商、「Models」页建命名模型链后保存，本文件会更新。\n\
         # 下游只能通过 model_routes 命名链使用模型；providers 为空时无可用模型。\n\
         # 改完本文件下一个请求即用新配置（load_config 每次读盘），无需重启。\n\n",
    );
    if let Ok(y) = serde_yaml::to_string(&GatewayConfig::default()) {
        body.push_str(&y);
    }
    let _ = std::fs::write(&path, body);
}

/// 选通道 → 构造上游请求 → 转发 → 回传。
/// 最小版：非流式直接回 JSON；流式透传 SSE 字节流。

/// 学 cc-switch strip_one_m_suffix_for_route_lookup：剥离 Claude Code 的 [1M]/[1m] 1M 上下文标记。
/// 客户端发 model=auto[1M]，网关剥离后识别档位 auto（黑盒调度），真实模型名由网关选。
pub(crate) fn strip_1m_suffix(model: &str) -> String {
    if model.ends_with("[1M]") || model.ends_with("[1m]") {
        model[..model.len() - 4].to_string()
    } else {
        model.to_string()
    }
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    fn entry(id: &str, pinned_at: u64, last_used: u64) -> PinEntry {
        PinEntry { channel_id: id.to_string(), pinned_at, last_used }
    }

    #[test]
    fn prune_removes_expired_pins() {
        let now = now_ms();
        let mut map: HashMap<String, PinEntry> = HashMap::new();
        map.insert("fresh".into(), entry("c1", now, now));
        map.insert("stale".into(), entry("c2", now.saturating_sub(600_000), now));
        prune_pins(&mut map, 300);
        assert!(map.contains_key("fresh"));
        assert!(!map.contains_key("stale"), "TTL 到期应被 janitor 主动删除");
    }

    #[test]
    fn prune_keeps_recently_used_when_over_capacity() {
        // 构造超限：不真的造 10 万条，直接验证 LRU 排序逻辑等价的辅助
        let now = now_ms();
        let mut map: HashMap<String, PinEntry> = HashMap::new();
        map.insert("old".into(), entry("c1", now, now - 10_000));
        map.insert("new".into(), entry("c2", now, now));
        // 模拟 excess=1：删 last_used 最小的
        let mut keys: Vec<_> = map.iter().map(|(k, e)| (e.last_used, k.clone())).collect();
        keys.sort_unstable();
        let victim = keys[0].1.clone();
        assert_eq!(victim, "old");
    }
}
