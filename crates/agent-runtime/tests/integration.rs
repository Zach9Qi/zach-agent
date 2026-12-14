//! `agent-runtime` 统一无头集成测试入口：收口为单个二进制，零 `tauri`/`keyring`/`storage-sqlite` 依赖。

mod common;

mod agent_terminal_loop;
mod approval_workspace;
mod chat_bridge;
mod compaction_orchestration;
mod context_budget;
mod ipc_projection;
mod prompt_assets;
mod prompt_wiring;
mod providers_and_policy;
mod skill_runtime;
mod stream_redact;
mod terminal_orchestration;
