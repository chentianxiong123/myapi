//! 运行时持久化的 root 注入。main 启动时设置；circuit/routing 用它与 SQLite 交互，
//! 使模型健康样本、轮换位置、评分顺序、决策日志跨重启保留。未设置时静默跳过（纯内存模式）。
use std::path::PathBuf;
use std::sync::OnceLock;

static RUNTIME_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn set_runtime_root(root: PathBuf) {
    let _ = RUNTIME_ROOT.set(root);
}
pub fn runtime_root() -> Option<PathBuf> {
    RUNTIME_ROOT.get().cloned()
}

/// 把已持久化的样本播种回内存健康表（启动时调用一次）。
pub async fn seed_from_disk(health: &crate::gateway::HealthMap) {
    let Some(root) = runtime_root() else {
        return;
    };
    let rows = crate::gateway_logs::load_model_samples(&root, 100);
    let mut map = health.write().await;
    for (channel_id, upstream_model, ok, ttft_ms, degeneration) in rows {
        let entry = map.entry(channel_id).or_default();
        let metric = entry.model_stats.entry(upstream_model).or_default();
        metric.total_requests += 1;
        if !ok {
            metric.failed_requests += 1;
        }
        metric.samples.push(crate::gateway::ModelHealthSample {
            at_ms: crate::gateway::now_millis(),
            success: ok,
            ttft_ms: if ok { Some(ttft_ms) } else { None },
            output_tokens: None,
            latency_ms: 0,
            degeneration,
        });
        if metric.samples.len() > 100 {
            metric.samples.remove(0);
        }
    }
}

/// 播种轮换位置（启动时调用一次）。
pub fn seed_rotation() {
    let Some(root) = runtime_root() else {
        return;
    };
    let rows = crate::gateway_logs::load_route_rotation(&root);
    for (name, fingerprint, index, used) in rows {
        crate::gateway::seed_rotation_state(name, fingerprint, index, used);
    }
}

/// 播种评分排序（启动时调用一次）。
pub fn seed_scored_order() {
    let Some(root) = runtime_root() else {
        return;
    };
    let rows = crate::gateway_logs::load_scored_order(&root);
    for (name, priority, fingerprint, order, updated_at) in rows {
        crate::gateway::seed_scored_order_state(name, priority, fingerprint, order, updated_at);
    }
}

/// 把已持久化的决策日志读回内存（启动时调用一次）。
pub fn seed_decisions() {
    let Some(root) = runtime_root() else {
        return;
    };
    let rows = crate::gateway_logs::load_route_decisions(&root, 100);
    crate::gateway::seed_decision_log(rows);
}
