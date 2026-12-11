//! 声明式命令工具省略 `cwd` 复用持久 `Agent` PTY 时的工作目录投影（完全由 `ToolPolicyMetadata` 驱动，零硬编码工具名）。

use std::borrow::Cow;

use agent_core::ToolCallContext;
use approval_policy::ApprovalPolicyEngine;
use serde_json::Value;
use terminal_pty::{CommandState, CwdTrust, PtyManager, TerminalRole};
use tool_terminal::{ApprovedOmittedCwd, ShellKind};

/// 将持久 `Agent` PTY 的可信 `cwd` 投影至命令调用参数后的结果。
pub(crate) struct ProjectedToolCall<'a> {
    pub(crate) call: Cow<'a, ToolCallContext>,
    /// 本次调用属于声明式命令工具且省略了 `cwd` 参数（存在复用持久 `Agent` PTY 的资格）。
    pub(crate) omitted_cwd_eligible: bool,
    /// 命中空闲且 `cwd_trust == Verified` 的 `Agent` PTY 时记录的 `(terminal_id, canonical_cwd)`。
    pub(crate) projected_target: Option<ApprovedOmittedCwd>,
    /// 目标 PTY 处于全屏备用缓冲区且 `cwd_trust == Untrusted`。
    pub(crate) untrusted_alternate_screen: bool,
}

/// 当声明式命令工具（`metadata.command_args` 含 `optional_cwd_key`）省略 `cwd` 复用持久 `Agent` PTY 时，
/// 将目标 PTY 当前可信 `cwd` 投影为有效 `cwd` 送入无状态 `ApprovalPolicyEngine::evaluate` 重评沙箱边界；
/// 若目标 PTY 处于全屏备用缓冲区且 `cwd_trust == Untrusted`，标记 `untrusted_alternate_screen` 升格高风险审批。
pub(crate) fn project_call_with_pty_cwd<'a>(
    base_engine: &ApprovalPolicyEngine,
    call: &'a ToolCallContext,
    shell: Option<ShellKind>,
    pty: Option<&PtyManager>,
) -> ProjectedToolCall<'a> {
    let unchanged = |omitted_cwd_eligible: bool| ProjectedToolCall {
        call: Cow::Borrowed(call),
        omitted_cwd_eligible,
        projected_target: None,
        untrusted_alternate_screen: false,
    };
    let Some(pty) = pty else {
        return unchanged(false);
    };
    let metadata = base_engine.tool_metadata(&call.tool_name);
    if !metadata.declared {
        return unchanged(false);
    }
    let Some(cwd_key) = metadata
        .command_args
        .iter()
        .find_map(|spec| spec.optional_cwd_key.as_deref())
    else {
        return unchanged(false);
    };
    let Some(obj) = call.arguments.as_object() else {
        return unchanged(false);
    };
    if obj.get(cwd_key).is_some_and(|v| !v.is_null()) {
        return unchanged(false);
    }

    let target_meta = if let Some(raw_tid) = obj.get("terminal_id").and_then(Value::as_str) {
        let tid = raw_tid.trim();
        pty.get_session_meta(tid).ok().filter(|meta| {
            meta.role == TerminalRole::Agent
                && meta.session_id.as_deref() == Some(call.session_id.as_str())
                && matches!(meta.command_state, CommandState::Idle)
                && shell.is_none_or(|expected| meta.shell_kind == expected)
        })
    } else {
        pty.find_idle_agent_session(&call.session_id, shell)
    };
    let Some(meta) = target_meta else {
        return unchanged(true);
    };

    match meta.cwd_trust {
        CwdTrust::Verified => {
            let mut cloned = call.clone();
            if let Some(map) = cloned.arguments.as_object_mut() {
                map.insert(
                    cwd_key.to_owned(),
                    Value::String(meta.cwd.to_string_lossy().into_owned()),
                );
            }
            ProjectedToolCall {
                call: Cow::Owned(cloned),
                omitted_cwd_eligible: true,
                projected_target: Some(ApprovedOmittedCwd::new(meta.terminal_id, meta.cwd)),
                untrusted_alternate_screen: false,
            }
        }
        CwdTrust::Untrusted => ProjectedToolCall {
            call: Cow::Borrowed(call),
            omitted_cwd_eligible: true,
            projected_target: None,
            untrusted_alternate_screen: meta.alternate_screen,
        },
    }
}
