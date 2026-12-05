//! 网关转发核心（照 LiteLLM router-core 建模）
//! 网关转发核心（照 LiteLLM router-core 建模，最小可跑通管道）
//!
//! 数据流：/v1/chat/completions → 选通道（按模型）→ 转发上游 → 流式回传
//! 智能路由（黏性/熔断/延迟感知）先留接口，管道通了再加。

use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

// ==================== 数据结构（对接前端 types.ts 的 Provider/Channel）====================

/// 列出所有对外可用模型名（/v1/models 用）：**只暴露命名链**（链键名 + public_models 别名）。
/// 不聚合 Provider/Channel 的具体上游模型（避免噪音），也不再暴露 auto/pro/flash 三档位（已废弃）。
/// 未配置任何链时返回空列表；转发仍用链名→模型节点→通道，不受影响。
pub fn list_models(config: &GatewayConfig) -> Vec<serde_json::Value> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (name, route) in &config.model_routes {
        // ① 链名 + public_models 别名（下游正常入口）
        for alias in std::iter::once(name).chain(route.public_models.iter().filter(|a| *a != name)) {
            if seen.insert(alias.clone()) {
                out.push(serde_json::json!({
                    "id": alias, "object": "model", "owned_by": "model_route",
                    "route": name
                }));
            }
        }
        // ② 链内具体模型（面板测试台用）：选具体模型测链路内单点，
        //    但仍归属该链（route 字段），不绕过链的健康路由/退化换模型。
        for node in &route.candidates {
            if seen.insert(node.model.clone()) {
                out.push(serde_json::json!({
                    "id": node.model, "object": "model", "owned_by": "model_route",
                    "route": name
                }));
            }
        }
    }
    out
}

mod cache;
mod circuit;
mod config;
mod debug_log;
mod forward;
mod headers;
mod model_probe;
mod nginx;
pub(crate) mod protocol_path;
pub(crate) mod protocol_path_exec;
mod rectifier;
mod routing;
mod runtime_persist;
mod sniff;
mod usage;
pub(crate) use cache::*;
pub(crate) use circuit::*;
pub(crate) use config::*;
pub(crate) use forward::*;
pub(crate) use model_probe::*;
pub(crate) use nginx::*;
pub(crate) use routing::*;
pub(crate) use runtime_persist::*;
pub(crate) use sniff::*;
pub(crate) use usage::*;

#[cfg(test)]
mod tests;
