//! 主动模型质量探测：周期性对命名链的首选模型发最小请求，补足冷启动评分。
//! 默认关闭（probe.enabled=false）。开启后每个探测间隔对每条链的首选模型打一次
//! 真实上游，记录成功/首字延迟，让 scored_failover 冷启动即有数据，不等真实流量积累。
use crate::gateway::config::model_routes::ModelRouteStrategy;
use crate::gateway::config::GatewayConfig;
use crate::gateway::{record_model_sample, HealthMap};
use std::sync::Arc;

/// 计算该链当前应探测的模型（与 scored_failover 的首选一致：最高 priority 档）。
fn probe_target_for_route(
    route: &crate::gateway::config::model_routes::ModelRouteConfig,
) -> Option<String> {
    if route.candidates.is_empty() {
        return None;
    }
    let top_priority = route.candidates.iter().map(|c| c.priority).max()?;
    route
        .candidates
        .iter()
        .filter(|c| c.priority == top_priority)
        .next()
        .map(|c| c.model.clone())
}

/// 找能服务该模型的第一条可用通道（provider 未禁用、模型匹配）。
fn channel_for_model<'a>(
    config: &'a GatewayConfig,
    model: &str,
) -> Option<(
    &'a crate::gateway::config::channel::Channel,
    &'a crate::gateway::config::channel::ChannelModel,
    String,
    String,
    Vec<(String, String)>,
)> {
    for provider in &config.providers {
        if provider.disabled {
            continue;
        }
        for channel in &provider.channels {
            for def in &channel.models {
                if def.alias.as_deref() == Some(model) || def.name == model {
                    let key = channel
                        .key_name
                        .as_ref()
                        .and_then(|kn| provider.keys.iter().find(|k| &k.name == kn))
                        .map(|k| k.api_key.clone())
                        .or_else(|| provider.keys.first().map(|k| k.api_key.clone()))?;
                    let headers = provider
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    return Some((channel, def, key, provider.base_url.clone(), headers));
                }
            }
        }
    }
    None
}

/// 对单个模型发一次最小探测请求，返回 (ok, ttft_ms)。
async fn probe_once(config: &GatewayConfig, model: &str) -> (bool, u64) {
    let Some((_channel, _def, api_key, base_url, headers)) = channel_for_model(config, model)
    else {
        return (false, 0);
    };
    let client = match reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(_) => return (false, 0),
    };
    let base = base_url.trim_end_matches('/');
    let url = format!("{base}/chat/completions");
    let body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": "ping"}],
        "max_tokens": 8,
        "stream": false,
    });
    let mut req = client
        .post(&url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", "application/json");
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let start = std::time::Instant::now();
    match req.json(&body).send().await {
        Ok(resp) => {
            let ttft = start.elapsed().as_millis() as u64;
            (resp.status().is_success(), ttft)
        }
        Err(_) => (false, start.elapsed().as_millis() as u64),
    }
}

/// 后台探测任务。由 main 启动一次，持有配置快照 + 健康表。
pub fn spawn_model_probe(config: Arc<GatewayConfig>, health: HealthMap) {
    tokio::spawn(async move {
        // 收集所有开启探测的链（取最小间隔作为主循环节拍，逐条链各自判断到点与否）。
        loop {
            let mut earliest = 60u64;
            for route in config.model_routes.values().filter(|r| r.probe.enabled) {
                earliest = earliest.min(route.probe.interval_seconds.max(10));
            }
            if earliest >= 60 {
                earliest = 300;
            }
            tokio::time::sleep(std::time::Duration::from_secs(earliest)).await;
            for (name, route) in &config.model_routes {
                if !route.probe.enabled || route.strategy != ModelRouteStrategy::ScoredFailover {
                    continue;
                }
                let Some(model) = probe_target_for_route(route) else {
                    continue;
                };
                let channel = channel_for_model(&config, &model);
                let Some((ch, _def, ..)) = channel else {
                    continue;
                };
                let (ok, ttft) = probe_once(&config, &model).await;
                record_model_sample(&health, &ch.id, &model, ok, ttft, None, 0).await;
                if ok {
                    eprintln!("[model-probe] {name}/{model} ok ttft={ttft}ms");
                } else {
                    eprintln!("[model-probe] {name}/{model} 探测失败 ttft={ttft}ms");
                }
            }
        }
    });
}
