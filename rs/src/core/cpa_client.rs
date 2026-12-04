//! CPA 客户端（对应 core/cpa_client.py）：拉 /v1/models
use super::ir::ModelIR;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, thiserror::Error)]
pub enum CPAError {
    #[error("{0}")]
    Msg(String),
}

/// OpenAI 兼容的 CPA 网关客户端
pub struct CPAClient {
    base_url: String,
    api_key: String,
    timeout: u64,
    client: reqwest::Client,
}

impl CPAClient {
    pub fn new(base_url: &str, api_key: &str, timeout: u64) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout))
            .build()
            .unwrap_or_default();
        CPAClient {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            timeout,
            client,
        }
    }

    fn endpoint(&self, path: &str) -> String {
        if self.base_url.ends_with("/v1") {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/v1{}", self.base_url, path)
        }
    }

    async fn get(&self, path: &str) -> Result<serde_json::Value, CPAError> {
        let url = self.endpoint(path);
        let resp = self.client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| CPAError::Msg(format!("GET {} 失败: {}", url, e)))?;
        let code = resp.status().as_u16();
        let ok = resp.status().is_success();
        let body = resp.text().await.map_err(|e| CPAError::Msg(e.to_string()))?;
        if !ok {
            return Err(CPAError::Msg(format!("GET {} 失败: HTTP {} {}", url, code, &body[..body.len().min(300)])));
        }
        serde_json::from_str(&body).map_err(|e| CPAError::Msg(format!("GET {} 返回非 JSON: {} ({})", url, e, &body[..body.len().min(200)])))
    }

    /// 拉取 CPA 实际暴露的模型列表（/v1/models）
    pub async fn list_models(&self) -> Result<Vec<ModelIR>, CPAError> {
        let payload = self.get("/models").await?;
        let data = payload.get("data").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let mut models = Vec::new();
        for item in data {
            let mid = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if mid.is_empty() { continue; }
            let extra: HashMap<String, serde_json::Value> = item.as_object().map(|o| {
                o.iter().filter(|(k, _)| k.as_str() != "id" && k.as_str() != "object")
                 .map(|(k, v)| (k.clone(), v.clone()))
                 .collect()
            }).unwrap_or_default();
            models.push(ModelIR { id: mid, extra, ..Default::default() });
        }
        Ok(models)
    }

    /// 拉取网关的命名链名 + 协议归属（面板 API /api/model-routes）。
    /// 现代化同步：不再手写链名，网关加链后下游 apply 自动跟上；
    /// 返回 [(链名, protocol)]，protocol 为 chat/response（默认 chat），供适配器分流到两个 provider。
    /// 失败时返回空列表（回退到手写配置/上游模型，不阻断同步）。
    pub async fn list_model_routes(&self) -> Result<Vec<(String, String)>, CPAError> {
        let root = self.base_url.strip_suffix("/v1").unwrap_or(&self.base_url);
        let url = format!("{}/api/model-routes", root.trim_end_matches('/'));
        let resp = self.client.get(&url).header("Accept", "application/json").send().await
            .map_err(|e| CPAError::Msg(format!("GET {} 失败: {}", url, e)))?;
        if !resp.status().is_success() {
            return Err(CPAError::Msg(format!("GET {} 失败: HTTP {}", url, resp.status().as_u16())));
        }
        let body = resp.text().await.map_err(|e| CPAError::Msg(e.to_string()))?;
        let payload: Value = serde_json::from_str(&body).map_err(|e| CPAError::Msg(format!("返回非 JSON: {}", e)))?;
        let Some(routes) = payload.get("model_routes").and_then(|v| v.as_object()) else { return Ok(Vec::new()); };
        let mut out = Vec::new();
        for (name, cfg) in routes {
            let protocol = cfg.get("protocol").and_then(|v| v.as_str()).unwrap_or("chat").to_string();
            out.push((name.clone(), protocol));
        }
        Ok(out)
    }

    /// 健康检查
    pub async fn ping(&self) -> bool {
        self.list_models().await.is_ok()
    }
}
