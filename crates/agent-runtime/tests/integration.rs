//! `agent-runtime` 统一无头集成测试入口：收口为单个二进制，零 `tauri`/`keyring`/`storage-sqlite` 依赖。

#![allow(clippy::too_many_lines)]

mod common;

mod approval_workspace;
mod chat_bridge;
mod context_budget;
mod providers_and_policy;
mod stream_redact;
