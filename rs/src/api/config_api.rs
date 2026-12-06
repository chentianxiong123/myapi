//! config_api（精确拆分）
use super::*;



/// 写探测结果缓存（前端手动触发探测后回写）。payload: {host, result, probed_at}。
/// result 为 null 时 = 删除该 host 的缓存条目。


// 已删：get_models() —— CPA 时代遗留的「读中央配置 → 拉上游 /v1/models → 拼模型列表」。
// 现在分发链路只认网关的命名链（/api/model-routes），链才是能力与窗口的真相源，
// 不再需要单独拼一份「模型列表」。恢复方式：git log -p rs/src/api/config_api.rs
//
// 已删：get_panel_config() —— 面板拓扑信息，前端与 CLI 都没有调用方。
// 恢复方式：git log -p rs/src/api/config_api.rs

/// 对应 get_adapters_info()


/// 探测选中 host 上的 agent 安装情况（web 面板「嗅探」用）。


/// 对应 get_version()
/// 版本号来自编译期 Cargo.toml（env!），永远有真值；不再依赖外部 VERSION= 文件（缺失曾显示 "?"）。
pub fn get_version() -> Value {
    let ver = env!("CARGO_PKG_VERSION");
    json!({(crate::adapters::DEFAULT_PROVIDER_ID): ver, "agent_sync": "1.0.0", "adapters": crate::adapters::available_names().len()})
}