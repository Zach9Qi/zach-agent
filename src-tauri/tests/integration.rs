//! 统一集成测试入口：把 `src-tauri/tests/` 下的桌面壳与分层测试模块收口为单个二进制，
//! 避免 Windows 下每个文件重复执行完整 MSVC 链接；无头运行时集成测试归属 `crates/agent-runtime/tests/`。

#![allow(clippy::too_many_lines)]

mod common;

mod app_info;
mod chat_bridge;
mod config_contract;
mod context_budget;
mod ipc_contract;
mod keychain;
mod layering;
mod workspace_layering;
