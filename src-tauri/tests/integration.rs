//! 统一集成测试入口：把 `src-tauri/tests/` 下 10 个独立测试模块收口为单个二进制，
//! 避免 Windows 下每个文件重复执行完整 MSVC 链接，同时保持各原文件路径、git 历史与全量用例不变。

#![allow(clippy::too_many_lines)]

mod common;

mod app_info;
mod approval_workspace;
mod chat_bridge;
mod config_contract;
mod context_budget;
mod ipc_contract;
mod keychain;
mod layering;
mod providers_and_policy;
mod stream_redact;
mod workspace_layering;
