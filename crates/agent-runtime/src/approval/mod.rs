//! 运行期审批子域：宿主工作区工具/策略装配、内存“始终允许”存储与元数据驱动复检钩子（见 ADR-0012 第 4 节、ADR-0020 第 3 节、ADR-0024 第 1 节）。
//!
//! 边界约定：
//! - `crates/approval-policy` 仅承载无状态策略评估引擎，零 `tool-*`/`dto` 依赖；
//! - `approval::session` 仅承载运行期会话记忆与元数据驱动校验，严禁硬编码内置工具名或常量（`G-11`）；
//! - `approval::assembly` 唯一承接工作区与未绑定会话的内置工具装配及 `append_builtin_tool_default_rules` 默认开关映射。

mod assembly;
mod session;

#[cfg(test)]
mod tests;

pub use assembly::{
    DEFAULT_DENIED_PATH_PATTERNS, UNBOUND_WORKSPACE_APPROVAL_KEY, WorkspaceRuntimeServices,
    WorkspaceToolsAndEngine, build_default_policy_config, build_policy_config_for_tools,
    build_policy_config_from_settings, build_unbound_terminal_tools_and_engine,
    build_workspace_tools_and_engine, build_workspace_tools_and_engine_with_policy,
    build_workspace_tools_and_engine_with_policy_and_tools,
    build_workspace_tools_and_engine_with_runtime_services,
    build_workspace_tools_and_engine_with_snapshot_recorder,
};
pub use command_guard::{
    SafeCommandPrefix, classify_safe_command_prefix_for, has_unquoted_redirection_or_wildcard_for,
};
pub use session::{
    AlwaysGrantRollback, SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore,
    has_explicit_ask_or_deny_rule, is_eligible_for_session_always, validate_always_upgrade,
};
