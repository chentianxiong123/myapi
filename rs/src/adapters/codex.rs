//! codex 适配器（对照 adapters/codex.py）
//! 同步网关 到 cc-switch.db（app_type='codex'），每模型一条 provider
//! settings_config = auth + config(TOML) + modelCatalog
use crate::core::ir::ModelIR;
use crate::core::ir::ProviderIR;
use crate::core::remote::RemoteIO;
use crate::adapters::ccswitch;
use crate::adapters::{Adapter, AdapterInstance, Rendered, base_diff, DEFAULT_PROVIDER_ID};
use serde_json::{json, Value};

const APP_TYPE: &str = "codex";

pub struct CodexAdapter { pub io: RemoteIO }

impl CodexAdapter {
    pub fn new(_inst: &AdapterInstance) -> Self { CodexAdapter { io: RemoteIO::new(None, None) } }
    fn iter(&self, _instances: &[AdapterInstance]) -> Vec<(String, Box<dyn Adapter>)> {
        vec![("default".into(), Box::new(CodexAdapter::new(&AdapterInstance::default())))]
    }

    /// 从 config 文本里取 base_url（对照 re.search(r'base_url\s*=\s*"([^"]+)"')）
    fn parse_base_url(cfg: &str) -> String {
        let key = "base_url";
        let Some(i) = cfg.find(key) else { return String::new() };
        let rest = &cfg[i..];
        let Some(q1) = rest.find('"') else { return String::new() };
        let after = &rest[q1 + 1..];
        match after.find('"') { Some(q2) => after[..q2].to_string(), None => String::new() }
    }
}

impl Adapter for CodexAdapter {
    fn name(&self) -> &str { "codex" }
    fn iter_instances(&self, instances: &[AdapterInstance]) -> Vec<(String, Box<dyn Adapter>)> { self.iter(instances) }

    fn load_current(&self) -> Option<ProviderIR> {
        let recs = ccswitch::get_myapi_providers(APP_TYPE);
        if recs.is_empty() { return None; }
        let mut base = String::new();
        let mut key = String::new();
        let mut seen: Vec<String> = Vec::new();
        for rec in &recs {
            let cfg = ccswitch::parse_settings(rec);
            if base.is_empty() { base = Self::parse_base_url(cfg.get("config").and_then(|v| v.as_str()).unwrap_or("")); }
            if key.is_empty() {
                key = cfg.get("auth").and_then(|a| a.get("OPENAI_API_KEY")).and_then(|v| v.as_str()).unwrap_or("").to_string();
            }
            if let Some(list) = cfg.get("modelCatalog").and_then(|c| c.get("models")).and_then(|v| v.as_array()) {
                for m in list {
                    let mid = m.get("model").and_then(|v| v.as_str()).or_else(|| m.get("displayName").and_then(|v| v.as_str())).unwrap_or("");
                    if !mid.is_empty() && !seen.contains(&mid.to_string()) { seen.push(mid.to_string()); }
                }
            }
        }
        if seen.is_empty() { return None; }
        let models = seen.into_iter().map(|id| ModelIR {
            id, context_window: 0, max_tokens: 0,
            input_modes: vec!["text".into()], reasoning: true, extra: Default::default(),
        }).collect();
        Some(ProviderIR {
            provider_id: DEFAULT_PROVIDER_ID.into(), api: "responses".into(),
            base_url: base, api_key: key, models, meta: Default::default(),
        })
    }

    fn diff(&self, _current: &Option<ProviderIR>, _target: &ProviderIR) -> Vec<String> {
        vec![format!("  [{}] 每次同步全盘重建（cc-switch 切换式，不增量）", self.name())]
    }

    /// 对应 render()：每模型一条 provider（含 modelCatalog）
    fn render(&self, ir: &ProviderIR) -> Rendered {
        if ir.models.is_empty() { return Rendered::Text(String::new()); }
        let base = ir.base_url.trim_end_matches('/');
        // 链属性（候选最大值）：链没给就是 None → 不写进配置（不兜底、不造假值）
        let ctx_win = ir.meta.get("chain_context_window").and_then(|v| v.as_u64());
        let max_out = ir.meta.get("chain_max_output").and_then(|v| v.as_u64());
        let mut providers: Vec<Value> = Vec::new();
        // 新设计：response 协议只接 codex，其他端点全接 chat。
        // Codex 单模型入口：只取 protocol=response 的链；若网关没配 response 链则该客户端无模型（明确不混用）。
        let inject_names = crate::adapters::response_names_for_inject(ir);
        if inject_names.is_empty() { return Rendered::Text(String::new()); }
        let default_model = inject_names.first().cloned().unwrap_or_default();
        let catalog_models: Vec<Value> = inject_names.iter().map(|m| json!({"model": m, "displayName": m})).collect();
        let mut config = format!(
            "model_provider = \"custom\"\nmodel = \"{}\"\nreview_model = \"{}\"\n",
            default_model, default_model);
        // 链给了窗口/输出才写（链没给 → 不写，让 codex 用自己的默认，不塞假值）
        if let Some(ctx) = ctx_win {
            config.push_str(&format!("model_context_window = {}\n", ctx));
        }
        if let Some(mo) = max_out {
            config.push_str(&format!("model_max_output_tokens = {}\n", mo));
        }
        config.push_str(&format!(
            "\n[model_providers]\n[model_providers.custom]\nname = \"custom\"\nwire_api = \"responses\"\nrequires_openai_auth = true\nbase_url = \"{}\"\n", base));
        providers.push(json!({
            "name": default_model,
            "notes": DEFAULT_PROVIDER_ID,
            "settings_config": {
                "auth": { "OPENAI_API_KEY": ir.api_key },
                "config": config,
                "modelCatalog": { "models": catalog_models }
            },
                "meta": {
                    "commonConfigEnabled": false,
                    "endpointAutoSelect": true,
                    "apiFormat": "openai_chat",
                    "codexChatReasoning": {
                        "supportsThinking": true, "supportsEffort": false,
                        "thinkingParam": "thinking", "effortParam": "none", "outputFormat": "auto"
                    },
                    "customUserAgent": "claude-cli/2.1.161 (external, cli)"
                }
            }));
        Rendered::Json(Value::Array(providers))
    }

    fn write(&self, rendered: &Rendered, backup: bool) -> Result<(), String> {
        let providers = match rendered {
            Rendered::Json(Value::Array(a)) => a.clone(),
            _ => return Err("codex 需要数组渲染".into()),
        };
        if providers.is_empty() { return Err("没有可用模型".into()); }
        if backup { ccswitch::backup_db(); }
        let cur = providers[0].get("name").and_then(|v| v.as_str()).unwrap_or("");
        ccswitch::sync_providers(APP_TYPE, &providers, Some(cur)).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[allow(dead_code)]
fn _keep() { let _ = base_diff; }

// ==================== 测试（render 纯逻辑：空模型/有模型）====================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ir::ModelIR;
    use crate::adapters::{Adapter, AdapterInstance, Rendered};
    use std::collections::HashMap;

    fn adapter() -> CodexAdapter {
        CodexAdapter::new(&AdapterInstance::default())
    }
    fn ir_with_models(ids: &[&str]) -> ProviderIR {
        let mut meta = HashMap::new();
        // codex 只接 response 链：测试 fixture 带上链名 meta（否则渲染空）
        if !ids.is_empty() {
            meta.insert("model_routes_response".into(), serde_json::to_value(ids).unwrap());
        }
        ProviderIR {
            provider_id: "myapi".into(),
            base_url: "http://x/v1".into(),
            api_key: "sk-test".into(),
            models: ids.iter().map(|id| ModelIR { id: id.to_string(), ..Default::default() }).collect(),
            meta,
            ..Default::default()
        }
    }

    #[test]
    fn render_empty_models_returns_empty_text() {
        let out = adapter().render(&ir_with_models(&[]));
        match out {
            Rendered::Text(s) => assert!(s.is_empty()),
            _ => panic!("空模型应返 Text"),
        }
    }

    #[test]
    fn render_with_models_returns_json_array() {
        let out = adapter().render(&ir_with_models(&["gpt-x", "gpt-y"]));
        match out {
            Rendered::Json(v) => {
                let arr = v.as_array().unwrap();
                assert_eq!(arr.len(), 1, "Codex 单模型入口：只生成一个 provider（首个注入模型，不按模型循环）");
                assert_eq!(arr[0].get("name").and_then(|x| x.as_str()), Some("gpt-x"), "provider 名为第一个注入模型");
                // config 里 model 下发注入模型名，不是档位名
                let cfg = arr[0].pointer("/settings_config/config").and_then(|x| x.as_str()).unwrap();
                assert!(cfg.contains("model = \"gpt-x\""), "Codex model 应下发注入模型名: {cfg}");
                assert_eq!(arr[0].get("notes").and_then(|x| x.as_str()), Some("myapi"));
                // settings_config.auth.OPENAI_API_KEY 带上 key
                let key = arr[0].pointer("/settings_config/auth/OPENAI_API_KEY").and_then(|x| x.as_str());
                assert_eq!(key, Some("sk-test"));
            }
            _ => panic!("有模型应返 Json"),
        }
    }

    #[test]
    fn codex_ignores_chat_chains_and_only_takes_response() {
        // 新设计：response 只接 codex，chat 链绝不进 codex（防混用打架）
        let mut ir = ir_with_models(&["gpt-x"]);
        ir.meta.insert("model_routes".into(), json!(["flash", "pro"]));
        let out = adapter().render(&ir);
        match out {
            Rendered::Json(v) => {
                let cfg = v.as_array().unwrap()[0]
                    .pointer("/settings_config/config").and_then(|x| x.as_str()).unwrap();
                assert!(cfg.contains("model = \"gpt-x\""), "codex 只用 response 链 gpt-x");
                assert!(!cfg.contains("flash"), "chat 链 flash 不得进 codex");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn render_base_url_strips_trailing_slash() {
        let mut ir = ir_with_models(&["gpt-x"]);
        ir.base_url = "http://x/v1/".into();
        let out = adapter().render(&ir);
        match out {
            Rendered::Json(v) => {
                let cfg = v.as_array().unwrap()[0]
                    .pointer("/settings_config/config").and_then(|x| x.as_str()).unwrap();
                assert!(cfg.contains("http://x/v1"), "base_url 去尾斜杠: {cfg}");
            }
            _ => panic!(),
        }
    }
}
