//! 运行期人工审批解析流：由 `SessionSlot::Running` 托管串行锁，持锁后二次复查活跃槽位。

use std::sync::Arc;

use agent_core::{
    ApprovalBroker, ApprovalDecision, ApprovalRequest, RiskLevel, ToolCallContext,
    ToolHookDecision, lock_unpoisoned,
};
use approval_policy::{PathCheckOutcome, PathViolation};
use tool_terminal::ApprovedOmittedCwdStore;

use crate::approval::{project_call_with_pty_cwd, validate_always_upgrade};
use crate::dto::{
    ApprovalDecisionDto, IpcError, ResolveApprovalAck, ResolveApprovalInput, redact_sensitive_text,
};

use super::ChatRuntime;
use super::registry::RunApprovalContext;

fn call_from_pending(pending: &ApprovalRequest) -> ToolCallContext {
    ToolCallContext {
        session_id: pending.session_id.clone(),
        step_index: pending.step_index,
        tool_use_id: pending.tool_use_id.clone(),
        tool_name: pending.tool_name.clone(),
        arguments: pending.arguments.clone(),
    }
}

fn validate_and_record_once_projection(
    input: &ResolveApprovalInput,
    pending: &ApprovalRequest,
    ctx: &RunApprovalContext,
) -> Result<Option<Arc<ApprovedOmittedCwdStore>>, IpcError> {
    let call = call_from_pending(pending);
    let projected =
        project_call_with_pty_cwd(&ctx.base_engine, &call, ctx.shell_kind, ctx.pty.as_deref());
    if !projected.omitted_cwd_eligible {
        return Ok(None);
    }

    let eval = ctx.base_engine.evaluate(projected.call.as_ref());
    if matches!(eval.decision, ToolHookDecision::Deny { .. }) {
        return Err(IpcError::invalid_input(
            "目标终端当前工作目录已命中安全策略拒绝，无法批准此次调用",
        ));
    }
    let escalated_to_high = projected.untrusted_alternate_screen
        || matches!(
            eval.decision,
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::High,
                ..
            }
        );
    if pending.risk_level != RiskLevel::High && escalated_to_high {
        return Err(IpcError::invalid_input(
            "目标终端当前状态或工作目录已变更为高风险路径，请拒绝后重新发起高风险确认",
        ));
    }
    let has_outside = eval.path_checks.iter().any(|c| {
        matches!(
            c.outcome,
            PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { .. })
        )
    });
    let Some(store) = &ctx.approved_omitted_cwds else {
        return Ok(None);
    };
    if has_outside && let Some(prev) = store.evaluated_for(&input.session_id, &input.tool_use_id) {
        let still_same = match (&prev, &projected.projected_target) {
            (Some(p), Some(curr)) => p.matches(&curr.terminal_id, &curr.cwd),
            _ => false,
        };
        if !still_same {
            return Err(IpcError::invalid_input(
                "目标终端在等待确认期间变更了工作区外目录，请拒绝后重新发起确认",
            ));
        }
    }
    if let Some(target) = projected.projected_target {
        store.record_approved(&input.session_id, &input.tool_use_id, target);
        return Ok(Some(Arc::clone(store)));
    }
    Ok(None)
}

impl ChatRuntime {
    /// 按本次运行槽位托管的互斥锁原子串行解析审批请求，严格校验 `Running` 槽位 `run_id` 与该运行专属 `ApprovalBroker`。
    ///
    /// - 未知 `session_id`、过期 `run_id` 或非运行态：首查即返回 `Ok({ resolved: false })`，零分配、零写入、零泄漏；
    /// - 命中活跃槽位后克隆并锁定该槽位 `resolve_lock`，**持锁后再次复查** `running_approval_slot`，
    ///   消除等锁期间运行结束释放槽位或 `approval_context` 刚写入的并发竞态；
    /// - `decision == Once`：若调用具备省略 `cwd` 复用持久 PTY 资格，二次投影目标 PTY 当前 `cwd` 并复评基线策略，
    ///   拦截等待确认期间目录切换至禁用/高风险/另一工作区外目录的 TOCTOU 竞态，并在唤醒前登记一次性执行期凭证；
    /// - `decision == Always`：经 Rust 硬防线重评拒绝高风险/基线 `Deny`/显式 `Ask`/越界路径/命令解析异常
    ///   （返回 `INVALID_INPUT` 且不解锁挂起任务）；通过后先写内存规则再唤醒，若唤醒返回 `false` 立即回滚。
    pub fn resolve_approval(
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

        let _serial = lock_unpoisoned(&initial_slot.resolve_lock);

        // 持锁后二次复查：若等锁期间运行已释放槽位则直接返回 false，同时确保读到最新挂载的 approval_context。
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
            ApprovalDecisionDto::Deny => {
                if let Some(store) = approval_context
                    .as_ref()
                    .and_then(|c| c.approved_omitted_cwds.as_ref())
                {
                    store.clear_evaluated(&input.session_id, &input.tool_use_id);
                }
                let reason = input
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(redact_sensitive_text)
                    .unwrap_or_else(|| "用户拒绝执行该工具调用".to_owned());
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Deny { reason },
                );
                Ok(ResolveApprovalAck { resolved })
            }
            ApprovalDecisionDto::Once => {
                self.resolve_once_approval(&input, &broker, &pending, approval_context.as_ref())
            }
            ApprovalDecisionDto::Always => {
                self.resolve_always_approval(&input, &broker, &pending, approval_context.as_ref())
            }
        }
    }

    fn resolve_once_approval(
        &self,
        input: &ResolveApprovalInput,
        broker: &ApprovalBroker,
        pending: &ApprovalRequest,
        approval_context: Option<&RunApprovalContext>,
    ) -> Result<ResolveApprovalAck, IpcError> {
        let recorded_approved = match approval_context {
            Some(ctx) => validate_and_record_once_projection(input, pending, ctx)?,
            None => None,
        };
        let resolved = broker.resolve_for(
            &input.session_id,
            &input.tool_use_id,
            ApprovalDecision::Approve,
        );
        if resolved {
            if let Some(store) = approval_context.and_then(|c| c.approved_omitted_cwds.as_ref()) {
                store.clear_evaluated(&input.session_id, &input.tool_use_id);
            }
        } else if let Some(store) = recorded_approved {
            drop(store.take_approved(&input.session_id, &input.tool_use_id));
        }
        Ok(ResolveApprovalAck { resolved })
    }

    fn resolve_always_approval(
        &self,
        input: &ResolveApprovalInput,
        broker: &ApprovalBroker,
        pending: &ApprovalRequest,
        approval_context: Option<&RunApprovalContext>,
    ) -> Result<ResolveApprovalAck, IpcError> {
        if pending.risk_level == RiskLevel::High {
            return Err(IpcError::invalid_input("高风险操作禁止设为始终允许"));
        }
        let Some(ctx) = approval_context else {
            return Err(IpcError::invalid_input(
                "当前运行未绑定工作区审批策略，禁止设为始终允许",
            ));
        };
        let call = call_from_pending(pending);
        let projected =
            project_call_with_pty_cwd(&ctx.base_engine, &call, ctx.shell_kind, ctx.pty.as_deref());
        if projected.untrusted_alternate_screen {
            return Err(IpcError::invalid_input("高风险操作禁止设为始终允许"));
        }
        let effective_call = projected.call.as_ref();
        let eval = ctx.base_engine.evaluate(effective_call);
        let grant =
            validate_always_upgrade(&ctx.base_engine, effective_call, &eval, ctx.shell_kind)?;

        let rollback = self.approvals.session_approvals().insert_grant(
            &input.session_id,
            &ctx.canonical_workspace_root,
            grant,
        );
        let resolved = broker.resolve_for(
            &input.session_id,
            &input.tool_use_id,
            ApprovalDecision::Approve,
        );
        if resolved {
            if let Some(store) = &ctx.approved_omitted_cwds {
                store.clear_evaluated(&input.session_id, &input.tool_use_id);
            }
        } else {
            self.approvals.session_approvals().rollback(rollback);
        }
        Ok(ResolveApprovalAck { resolved })
    }
}
