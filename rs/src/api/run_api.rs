//! 面板命令执行（中心命令 / 客户端命令 / 辅助脚本）
//! 这些是面板自己的功能，与上游节点无关（原来和 CPA 节点管理挤在一个文件里，已拆开）。
use serde_json::Value;
use serde_json::json;

/// 中心命令（对应 CLI 的 myapi <cmd>）。
pub async fn run_central(name: &str) -> Value {
    match name {
        "models" | "list" | "check" | "apply" | "doctor" | "probe" => {
            let code = crate::cli::run_central(name).await;
            json!({"code": code.0, "output": code.1})
        }
        _ => json!({"code": 2, "output": format!("未知中心命令: {}", name)}),
    }
}

/// 客户端命令（对已注册的下游机器执行）。
pub async fn run_client(name: &str) -> Value {
    match name {
        "list" | "check" | "apply" | "doctor" => {
            let code = crate::cli::run_client(name).await;
            json!({"code": code.0, "output": code.1})
        }
        _ => json!({"code": 2, "output": format!("未知客户端命令: {}", name)}),
    }
}
