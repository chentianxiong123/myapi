//! 面板 API（配置读写）

//! Web API（对应 web/app.py）：配置读写
use serde_json::Value;
use serde_json::json;
use std::path::PathBuf;



mod io;
pub(crate) use io::*;
mod config_api;
pub(crate) use config_api::*;
mod run_api;
pub(crate) use run_api::*;

#[cfg(test)]
mod tests;