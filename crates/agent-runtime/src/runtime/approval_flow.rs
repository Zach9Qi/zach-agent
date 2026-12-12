//! 运行期异步人工审批解析流：由 `SessionSlot::Running` 托管串行锁，持锁后二次复查活跃槽位并核验 `optionId`（ADR-0028 第 4 节）。

use agent_core::{ApprovalBroker, ApprovalDecision, ApprovalRequest, RememberScope};
use workspace_sandbox::is_forbidden_remember_directory;

use crate::dto::{
    ApprovalDecisionDto, IpcError, ResolveApprovalAck, ResolveApprovalInput, redact_sensitive_text,
};
use crate::policy_config::{WorkspaceTrustDelta, validate_persistent_policy_config};

use super::ChatRuntime;
use super::registry::RunApprovalContext;

impl ChatRuntime {
    /// 按本次运行槽位托管的异步互斥锁原子串行解析审批请求，严格校验 `Running` 槽位 `run_id` 与该运行专属 `ApprovalBroker`。
    ///
    /// - 未知 `session_id`、过期 `run_id` 或非运行态：首查即返回 `Ok({ resolved: false })`；
    /// - 命中活跃槽位后持异步 `resolve_lock` 并**持锁后再次复查** `running_approval_slot`；
    /// - `ApproveAndRemember`：必须命中当前挂起 `pending.prompt.remember_options` 中的 `optionId`；
    ///   按 `RememberScope::Session`（写入内存 `SessionTrust`）或 `RememberScope::Workspace`（在 `policy_write_lock` 下增量追加并原子写盘），
    ///   先写入信任、再唤醒 `ApprovalBroker`；若唤醒返回 `false`，仅精确回滚本次新增/升级的单一变更。
    pub async fn resolve_approval(
        &self,
        input: ResolveApprovalInput,
    ) -> Result<ResolveApprovalAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if input.run_id.trim().is_empty() {
            return Err(IpcError::invalid_input("runId 不能为空"));
        }
        if input.tool_use_id.trim().is_empty() {
            return Err(IpcError::invalid_input("toolUseId 不能为空"));
        }

        let Some(initial_slot) = self
            .sessions
            .runs()
            .running_approval_slot(&input.session_id, &input.run_id)
        else {
            return Ok(ResolveApprovalAck { resolved: false });
        };

        let _serial = initial_slot.resolve_lock.lock().await;

        let Some(active_slot) = self
            .sessions
            .runs()
            .running_approval_slot(&input.session_id, &input.run_id)
        else {
            return Ok(ResolveApprovalAck { resolved: false });
        };
        let (broker, approval_context) = (active_slot.broker, active_slot.approval_context);

        let Some(pending) = broker.pending_request_for(&input.session_id, &input.tool_use_id)
        else {
            return Ok(ResolveApprovalAck { resolved: false });
        };

        match input.decision {
            ApprovalDecisionDto::Deny { feedback } => {
                let reason = feedback
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(redact_sensitive_text);
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Deny { reason },
                );
                Ok(ResolveApprovalAck { resolved })
            }
            ApprovalDecisionDto::ApproveOnce => {
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Approve,
                );
                Ok(ResolveApprovalAck { resolved })
            }
            ApprovalDecisionDto::ApproveAndRemember { option_id, scope } => {
                self.resolve_and_remember(
                    &input.session_id,
                    &input.tool_use_id,
                    &broker,
                    &pending,
                    approval_context.as_ref(),
                    &option_id,
                    scope,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_and_remember(
        &self,
        session_id: &str,
        tool_use_id: &str,
        broker: &ApprovalBroker,
        pending: &ApprovalRequest,
        approval_context: Option<&RunApprovalContext>,
        option_id: &str,
        scope: RememberScope,
    ) -> Result<ResolveApprovalAck, IpcError> {
        if option_id.trim().is_empty() {
            return Err(IpcError::invalid_input("optionId 不能为空"));
        }
        let Some(selected) = pending
            .prompt
            .remember_options
            .iter()
            .find(|opt| opt.option_id == option_id)
        else {
            return Err(IpcError::invalid_input(format!(
                "当前审批请求不存在授权选项 `{option_id}`"
            )));
        };
        let Some(ctx) = approval_context else {
            return Err(IpcError::invalid_input(
                "当前运行尚未挂载审批上下文，禁止写入记住授权",
            ));
        };

        // 核验受保护目录黑名单与命令前缀的本轮 Shell 一致性。
        if let agent_core::RememberPayload::ExternalDirectory { canonical_dir, .. } =
            &selected.payload
            && is_forbidden_remember_directory(canonical_dir, &ctx.protected_paths)
        {
            return Err(IpcError::invalid_input(
                "候选目录命中禁止记忆边界或敏感文件保护模式，禁止授权",
            ));
        }
        if let agent_core::RememberPayload::CommandPrefix { shell, .. } = &selected.payload
            && ctx.shell_kind != Some(*shell)
        {
            return Err(IpcError::invalid_input(
                "候选命令前缀的 Shell 与本轮生效终端 Shell 不一致，禁止授权",
            ));
        }

        match scope {
            RememberScope::Session => {
                let delta = self.approvals.session_trust().apply_remember_payload(
                    session_id,
                    ctx.canonical_workspace_root.as_deref(),
                    ctx.shell_kind,
                    &ctx.protected_paths,
                    &selected.payload,
                )?;
                let resolved =
                    broker.resolve_for(session_id, tool_use_id, ApprovalDecision::Approve);
                if !resolved {
                    self.approvals.session_trust().rollback(delta);
                }
                Ok(ResolveApprovalAck { resolved })
            }
            RememberScope::Workspace => {
                let Some(ws_root) = ctx.canonical_workspace_root.as_deref() else {
                    return Err(IpcError::invalid_input(
                        "未绑定工作区的会话不能保存到工作区信任，请改选“本会话内记住”",
                    ));
                };

                let write_guard = self.config.lock_policy_write().await;
                let mut next_policy = self.config.policy_snapshot();
                let delta = next_policy.apply_remember_payload(ws_root, &selected.payload)?;
                if !matches!(delta, WorkspaceTrustDelta::Noop) {
                    let validated = validate_persistent_policy_config(&next_policy)?;
                    self.config.persist_policy(&write_guard, validated).await?;
                }

                // 在仍持 policy_write_lock 内唤醒 broker；若唤醒失败则同一临界区内精确回滚，
                // 防止跨会话并发写入/回滚出现 TOCTOU 竞态。
                let resolved =
                    broker.resolve_for(session_id, tool_use_id, ApprovalDecision::Approve);
                if !resolved && !matches!(delta, WorkspaceTrustDelta::Noop) {
                    let mut latest = self.config.policy_snapshot();
                    latest.rollback_remember_delta(delta);
                    self.config.persist_policy(&write_guard, latest).await?;
                }
                drop(write_guard);
                Ok(ResolveApprovalAck { resolved })
            }
        }
    }
}
