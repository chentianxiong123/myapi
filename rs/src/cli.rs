//! 同步核心逻辑（对照 myapi CLI 的 check / apply）
use crate::adapters::{self, Adapter, Rendered};
use crate::core::config::{build_provider_ir, SyncConfig};
use crate::core::gateway_client::GatewayClient;
use crate::core::ir::ProviderIR;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

fn config_path(explicit: String) -> Option<String> {
    if explicit.is_empty() { None } else { Some(explicit) }
}

/// 确定本次要处理哪些 agent（对照 Python 的 pick_adapters）。
///
/// 优先级：命令行显式指定 > 配置里的 targets > 全部 adapter。
/// 这是同步范围的关键阀门：写错会把所有 agent 全量改写。
pub fn pick_agents(cfg: &SyncConfig, explicit: &[String]) -> Vec<String> {
    let all = adapters::available_names();
    // 先 clone 成 owned，避免引用临时值的生命周期错误
    let non_empty: Vec<String> = explicit.iter().filter(|s| !s.is_empty()).cloned().collect();
    if !non_empty.is_empty() {
        for n in &non_empty {
            if !all.contains(n) {
                eprintln!("未知 adapter: {}（可用: {}）", n, all.join(", "));
                std::process::exit(2);
            }
        }
        return non_empty;
    }
    if !cfg.targets.is_empty() {
        return cfg.targets.iter().filter(|n| all.contains(n)).cloned().collect();
    }
    adapters::available_names()
}

/// 连网关拉命名链 + 构建目标 IR（不再拉 /v1/models——没链就不下发）
async fn pull_target(cfg: &SyncConfig) -> Result<(ProviderIR, usize), String> {
    let client = GatewayClient::new(&cfg.myapi.base_url, &cfg.myapi.api_key, 10);
    // 从网关自动拉命名链名，按协议分流（chat / response），覆盖手写配置。
    // 网关加链 → 下游 apply 自动跟上；网关不可达 → 报错（不静默当成无链）。
    let mut effective = cfg.clone();
    let auto_routes = client.list_model_routes().await.map_err(|e| e.to_string())?;
    if !auto_routes.is_empty() {
        let (chat, response, caps, ctx_map, out_map) = split_routes_by_protocol(&auto_routes);
        effective.myapi.model_routes = chat;
        effective.myapi.model_routes_response = response;
        effective.myapi.chain_capabilities = caps;
        effective.myapi.chain_context_window = ctx_map;
        effective.myapi.chain_max_output = out_map;
    } else {
        // 网关可达但没配链 → 明确清空，什么都不下发
        effective.myapi.model_routes.clear();
        effective.myapi.model_routes_response.clear();
        effective.myapi.chain_capabilities.clear();
    }
    let total = effective.myapi.model_routes.len() + effective.myapi.model_routes_response.len();
    // 构建 IR：models 留空（没有上游模型下发，注入只看 meta 里的链名）
    let ir = build_provider_ir(&effective, Vec::new());
    Ok((ir, total))
}

/// 把网关拉到的 [(链名, protocol, capabilities)] 分成 chat / response 两组，
/// 并把每条链的能力记进 meta（供适配器声明“支持识图/思考”），纯函数便于测试。
pub(crate) fn split_routes_by_protocol(
    routes: &[(String, String, Vec<String>, u64, u64)],
) -> (
    Vec<String>,
    Vec<String>,
    HashMap<String, Vec<String>>,
    HashMap<String, u64>,
    HashMap<String, u64>,
) {
    let chat = routes.iter().filter(|(_, p, ..)| p == "chat").map(|(n, ..)| n.clone()).collect();
    let response = routes.iter().filter(|(_, p, ..)| p == "response").map(|(n, ..)| n.clone()).collect();
    let caps: HashMap<String, Vec<String>> = routes
        .iter()
        .map(|(n, _, c, ..)| (n.clone(), c.clone()))
        .collect();
    // 链窗口/输出（候选最大值）：链没给就是 0，meta 里不下发（不兜底）
    let ctx_map: HashMap<String, u64> = routes.iter().map(|(n, .., ctx, _)| (n.clone(), *ctx)).collect();
    let out_map: HashMap<String, u64> = routes.iter().map(|(n, .., _, out)| (n.clone(), *out)).collect();
    (chat, response, caps, ctx_map, out_map)
}

/// 对应 myapi check
pub async fn check(cfg_path: &str) -> Value {
    check_hosts(cfg_path, &[]).await
}

/// check + 只处理指定 host 的实例（空 = 全部）
pub async fn check_hosts(cfg_path: &str, only_hosts: &[String]) -> Value {
    let cfg = match SyncConfig::load(config_path(cfg_path.to_string()).as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e.to_string()}),
    };
    let (target, total) = match pull_target(&cfg).await {
        Ok(v) => v,
        Err(e) => return json!({"ok": false, "error": format!("连网关失败: {}", e)}),
    };
    let mut diffs = Vec::new();
    let mut agents = 0usize;
    for agent in pick_agents(&cfg, &[String::new()]) {
        let insts = adapters::factory::build_filtered(&cfg, agent.as_str(), only_hosts);
        for (name, adapter) in insts {
            if adapter.diff(&None, &target).is_empty() { continue; }
            let cur = adapter.load_current();
            let lines = adapter.diff(&cur, &target);
            if lines.is_empty() { continue; }
            agents += 1;
            diffs.push(json!({"agent": agent, "instance": name, "lines": lines}));
        }
    }
    json!({
        "ok": true,
        "models_total": total,
        "models_kept": target.models.len(),
        "changed_agents": agents,
        "diffs": diffs,
        "summary": format!("共 {} 个模型（{} 个命中过滤器），{} 个 agent 需更新", total, target.models.len(), agents),
    })
}

/// 对应 myapi apply
/// 对应 myapi apply
pub async fn apply(cfg_path: &str, dry_run: bool, sync_only: &[String]) -> Value {
    apply_hosts(cfg_path, dry_run, sync_only, &[]).await
}

/// apply + 只处理指定 host（空 = 全部）。中心下发选目标用。
pub async fn apply_hosts(cfg_path: &str, dry_run: bool, sync_only: &[String], only_hosts: &[String]) -> Value {
    let cfg = match SyncConfig::load(config_path(cfg_path.to_string()).as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e.to_string()}),
    };
    let (target, total) = match pull_target(&cfg).await {
        Ok(v) => v,
        Err(e) => return json!({"ok": false, "error": format!("连网关失败: {}", e)}),
    };
    let mut results = Vec::new();
    let mut ok = 0usize;
    let mut fail = 0usize;
    for agent in pick_agents(&cfg, sync_only) {
        let insts = adapters::factory::build_filtered(&cfg, agent.as_str(), only_hosts);
        for (name, adapter) in insts {
            let cur = adapter.load_current();
            let diff_lines = adapter.diff(&cur, &target);
            if diff_lines.is_empty() {
                // 无 diff：仍同步 side_effects（如 omp enabledModels），确保深度裁剪始终下发
                let se_ok = if dry_run { true } else { adapter.side_effects().is_ok() };
                results.push(json!({"agent": agent, "instance": name, "status": "已同步", "lines": [], "side_effects": se_ok}));
                continue;
            }
            if dry_run {
                results.push(json!({"agent": agent, "instance": name, "status": "待应用（dry-run）", "lines": diff_lines}));
                continue;
            }
            let rendered = adapter.render(&target);
            match adapter.write(&rendered, true) {
                Ok(()) => { ok += 1; let se_ok = adapter.side_effects().is_ok(); results.push(json!({"agent": agent, "instance": name, "status": "已应用", "lines": diff_lines, "side_effects": se_ok})); }
                Err(e) => { fail += 1; results.push(json!({"agent": agent, "instance": name, "status": "失败", "error": e, "lines": diff_lines})); }
            }
        }
    }
    json!({
        "ok": fail == 0,
        "dry_run": dry_run,
        "models_total": total,
        "models_kept": target.models.len(),
        "applied": ok,
        "failed": fail,
        "results": results,
        "summary": if dry_run { format!("dry-run：{} 个模型待同步", target.models.len()) } else { format!("已同步 {} 个 agent，失败 {} 个（共 {} 个模型）", ok, fail, target.models.len()) },
    })
}

/// 对应 myapi models：只打印会同步的模型清单
pub async fn models(cfg_path: &str) -> Value {
    let cfg = match SyncConfig::load(config_path(cfg_path.to_string()).as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e.to_string()}),
    };
    let (target, total) = match pull_target(&cfg).await {
        Ok(v) => v,
        Err(e) => return json!({"ok": false, "error": format!("连网关失败: {}", e)}),
    };
    let list: Vec<Value> = target.models.iter().map(|m| json!({
        "id": m.id,
        "input": m.input_modes.join("/"),
        "context": m.context_window,
        "max_tokens": m.max_tokens,
        "reasoning": m.reasoning,
    })).collect();
    json!({"ok": true, "models_total": total, "kept": list.len(), "models": list})
}

/// 查 OpenRouter 模型目录（接入新模型时自动补能力配置）。
/// 返回能力 JSON + 可直接粘进 gateway.yaml 的 YAML 片段。
pub async fn model_info(query: &str) -> Value {
    if query.trim().is_empty() {
        return json!({"ok": false, "error": "用法：myapi model-info <model>"});
    }
    match crate::core::model_catalog::lookup(query).await {
        Ok(r) => {
            let c = &r.caps;
            // 可直接粘进 gateway.yaml 的通道模型片段
            let mut yaml = String::new();
            yaml.push_str(&format!("- name: {}\n", c.id));
            yaml.push_str(&format!(
                "  capabilities: [{}]\n",
                c.gateway_capabilities().join(", ")
            ));
            if c.context_window > 0 {
                yaml.push_str(&format!("  context_window: {}\n", c.context_window));
            }
            if c.max_output > 0 {
                yaml.push_str(&format!("  max_output: {}\n", c.max_output));
            }
            // 兜底（官网也没有）：明确提示这是保守最小值，请手填真实值
            let hint = if r.source.starts_with("fallback") {
                Some("目录里没有这个模型：已给保守最小配置（ctx 32k / out 4k），请手动改成上游真实值")
            } else {
                None
            };
            let mut out = json!({"ok": true, "caps": c, "source": r.source, "yaml_snippet": yaml});
            if let Some(h) = hint {
                out["hint"] = json!(h);
            }
            out
        }
        Err(e) => json!({"ok": false, "error": e}),
    }
}

/// 对应 myapi probe：探测选中 host 上的 agent 安装情况
pub fn probe(cfg_path: &str, hosts_csv: &str) -> Value {
    crate::core::probe::probe(cfg_path, hosts_csv)
}

/// 对应 myapi list：列出全部 agent 的实例（不发网络）
pub fn list(cfg_path: &str) -> Value {
    let cfg = match SyncConfig::load(config_path(cfg_path.to_string()).as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e.to_string()}),
    };
    let mut out = Vec::new();
    for agent in pick_agents(&cfg, &[]) {
        for (name, adapter) in adapters::factory::build(&cfg, agent.as_str()) {
            out.push(json!({"agent": adapter.name(), "instance": name}));
        }
    }
    json!({"ok": true, "instances": out})
}

/// 对应 myapi CLI 入口（面板「同步」按钮走这里）
pub async fn run_central(cmd: &str) -> (i32, String) {
    let arg = if cmd.is_empty() { "check" } else { cmd };
    let v = if arg.starts_with("apply") {
        cli_apply("").await
    } else if arg.starts_with("models") {
        cli_models("").await
    } else if arg.starts_with("probe") {
        probe("", "")
    } else {
        check("").await
    };
    if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) { (0, serde_json::to_string_pretty(&v).unwrap_or_default()) }
    else { (1, serde_json::to_string_pretty(&v).unwrap_or_default()) }
}

/// 对应 agent-sync CLI 入口
pub async fn run_client(cmd: &str) -> (i32, String) {
    let arg = if cmd.is_empty() { "check" } else { cmd };
    let v = if arg.starts_with("models") { cli_models("").await } else { check("").await };
    if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) { (0, serde_json::to_string_pretty(&v).unwrap_or_default()) }
    else { (1, serde_json::to_string_pretty(&v).unwrap_or_default()) }
}

async fn cli_apply(_p: &str) -> Value { apply("", false, &[]).await }
async fn cli_models(_p: &str) -> Value { models("").await }

/// 对应 myapi doctor：连接检查 + 白名单校验 + adapter 健康（纯读诊断）
pub async fn doctor(cfg_path: &str) -> Value {
    let cfg = match SyncConfig::load(config_path(cfg_path.to_string()).as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e.to_string()}),
    };
    let mut checks: Vec<Value> = Vec::new();

    // 1) 网关连接检查
    let (target, total) = match pull_target(&cfg).await {
        Ok(v) => v,
        Err(e) => {
            checks.push(json!({"kind": "conn", "ok": false, "line": format!("✗ 连网关失败: {}", e)}));
            return json!({"ok": false, "checks": checks});
        }
    };
    checks.push(json!({"kind": "conn", "ok": true,
        "line": format!("✓ {} 可达，暴露 {} 个模型", cfg.myapi.base_url, total)}));

    // 2) 网关链检查（include/exclude 已删，不再校验模型白名单；没链就不下发）
    let chain_count = target.meta.get("model_routes").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0)
        + target.meta.get("model_routes_response").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    checks.push(json!({"kind": "chains", "ok": chain_count > 0,
        "line": format!("{} 网关链 {} 条", if chain_count > 0 { "✓" } else { "⚠" }, chain_count)}));

    // 3) adapter 健康（幽灵模型检测）
    for agent in pick_agents(&cfg, &[]) {
        let insts = adapters::factory::build(&cfg, agent.as_str());
        for (name, adapter) in insts {
            let cur = adapter.load_current();
            match cur {
                None => checks.push(json!({"kind": "adapter", "ok": true, "agent": agent,
                    "line": format!("  {}: 未配置", name)})),
                Some(c) => {
                    // 幽灵链检查：当前客户端配的模型名是否还在网关链里（链名即模型名）
                    let chain_names: Vec<String> = target.meta.get("model_routes")
                        .and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    let ghosts: Vec<&String> = c.models.iter()
                        .filter(|m| !chain_names.contains(&m.id))
                        .map(|m| &m.id).collect();
                    let ghost_s = ghosts.iter().map(|s| s.as_str())
                        .collect::<Vec<_>>().join(", ");
                    let line = format!("  {}: {}  models={}  {}",
                        name, c.base_url, c.models.len(),
                        if ghosts.is_empty() { String::new() } else {
                            format!("⚠ 幽灵模型: {}", ghost_s)
                        });
                    checks.push(json!({"kind": "adapter", "ok": ghosts.is_empty(),
                        "agent": agent, "ghosts": ghosts, "line": line}));
                }
            }
        }
    }
    let bad = checks.iter().filter(|c| c.get("ok").and_then(|v| v.as_bool()) == Some(false)).count();
    json!({"ok": true, "checks": checks, "summary": format!("共 {} 项检查，{} 项需注意", checks.len(), bad)})
}

#[cfg(test)]
mod protocol_split_tests {
    use super::*;

    #[test]
    fn split_routes_by_protocol_groups_chat_and_response() {
        let routes = vec![
            ("flash".to_string(), "chat".to_string(), vec!["vision".to_string()], 131072, 65536),
            ("pro".to_string(), "chat".to_string(), vec![], 0, 0),
            ("gpt".to_string(), "response".to_string(), vec![], 200000, 32768),
        ];
        let (chat, response, caps, ctx_map, out_map) = split_routes_by_protocol(&routes);
        assert_eq!(chat, vec!["flash", "pro"]);
        assert_eq!(response, vec!["gpt"]);
        // 不混用：response 链不会进 chat 组
        assert!(!chat.contains(&"gpt".to_string()));
        // 能力按链名记下来（下游据此声明识图等）
        assert_eq!(caps.get("flash").map(|v| v.as_slice()), Some(&["vision".to_string()][..]));
        assert!(caps.get("pro").map(|v| v.is_empty()).unwrap_or(false));
        // 链窗口/输出：候选最大值；链没给就是 0（不兜底）
        assert_eq!(ctx_map.get("flash"), Some(&131072));
        assert_eq!(out_map.get("flash"), Some(&65536));
        assert_eq!(ctx_map.get("pro"), Some(&0));
        assert_eq!(ctx_map.get("gpt"), Some(&200000));
    }

    #[test]
    fn split_routes_defaults_unknown_protocol_to_chat() {
        // 网关旧配置无 protocol 字段时 list_model_routes 返回 "chat"，这里确保不会误分到 response
        let routes = vec![("legacy".to_string(), "chat".to_string(), vec![], 0, 0)];
        let (chat, response, ..) = split_routes_by_protocol(&routes);
        assert_eq!(chat, vec!["legacy"]);
        assert!(response.is_empty());
    }
}
