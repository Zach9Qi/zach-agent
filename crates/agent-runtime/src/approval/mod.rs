//! 运行期审批子域：宿主工具与线性策略装配、内存 `SessionTrust` 与实时 `RuntimeTrustView`（ADR-0028）。
//!
//! 边界约定（`G-11`）：
//! - `crates/approval-policy` 仅承载无状态 6 步线性管线与 `TrustLookup` SPI，零 `tool-*`/`dto` 依赖；
//! - `crates/agent-runtime/src/approval/` 全目录严禁硬编码内置工具名或旧规则常量。

mod assembly;
mod session;

#[cfg(test)]
mod tests;

pub use assembly::{
    WorkspaceRuntimeServices, WorkspaceToolsAndEngine, build_policy_config,
    build_tools_and_engine_with_runtime_services, build_workspace_tools_and_engine,
};
pub use session::{RuntimeTrustView, SessionTrust, SessionTrustDelta};
