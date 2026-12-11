//! 工具前置 Hook 汇聚评估与人工审批挂起门禁。

use std::sync::Arc;
use std::time::Instant;

use crate::cancel::CancelToken;
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalRequest, RiskLevel, ToolOutput, ToolResultContent,
};
use crate::spi::{Hook, ToolCallContext, ToolHookDecision};

use super::AgentRuntime;
use super::futures::race_cancel;
use super::step::emit_event;
use super::tool_dispatch::{
    ToolStepCtx, cancelled_tool_output, error_tool_output, tool_result_block,
};

pub(super) enum ApprovalGateOutcome {
    Allow,
    Denied,
    Cancelled,
    Failed(CoreError),
}

/// 汇聚多 Hook 的 `before_tool` 裁决，严格遵守 `Deny > RequireApproval（取高风险） > Allow`。
pub(super) async fn evaluate_before_tool(
    hooks: &[Arc<dyn Hook>],
    call: &ToolCallContext,
    cancel: &CancelToken,
) -> Result<ToolHookDecision, CoreError> {
    let mut denied = false;
    let mut deny_reasons = Vec::new();
    let mut approval_reasons = Vec::new();
    let mut max_risk: Option<RiskLevel> = None;

    for hook in hooks {
        match race_cancel(cancel, hook.before_tool(call)).await? {
            ToolHookDecision::Allow => {}
            ToolHookDecision::RequireApproval { reason, risk_level } => {
                if !reason.trim().is_empty() && !approval_reasons.contains(&reason) {
                    approval_reasons.push(reason);
                }
                max_risk = Some(max_risk.map_or(risk_level, |curr| curr.max(risk_level)));
            }
            ToolHookDecision::Deny { reason } => {
                denied = true;
                if !reason.trim().is_empty() && !deny_reasons.contains(&reason) {
                    deny_reasons.push(reason);
                }
            }
        }
    }

    if denied {
        let reason = if deny_reasons.is_empty() {
            "策略拒绝执行".into()
        } else {
            deny_reasons.join("; ")
        };
        return Ok(ToolHookDecision::Deny { reason });
    }
    if let Some(risk_level) = max_risk {
        let reason = if approval_reasons.is_empty() {
            "需要人工审批".into()
        } else {
            approval_reasons.join("; ")
        };
        return Ok(ToolHookDecision::RequireApproval { reason, risk_level });
    }
    Ok(ToolHookDecision::Allow)
}

impl AgentRuntime {
    pub(super) async fn resolve_before_tool_decision<F>(
        &self,
        ctx: &mut ToolStepCtx<'_, F>,
        call: &ToolCallContext,
        decision: ToolHookDecision,
    ) -> ApprovalGateOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        match decision {
            ToolHookDecision::Allow => ApprovalGateOutcome::Allow,
            ToolHookDecision::Deny { reason } => {
                let output = ToolOutput {
                    content: vec![ToolResultContent::Text(reason)],
                    is_error: true,
                    display_text: None,
                };
                self.finish_skipped_tool(ctx, call, output).await;
                ApprovalGateOutcome::Denied
            }
            ToolHookDecision::RequireApproval { reason, risk_level } => {
                self.request_tool_approval(ctx, call, reason, risk_level)
                    .await
            }
        }
    }

    async fn request_tool_approval<F>(
        &self,
        ctx: &mut ToolStepCtx<'_, F>,
        call: &ToolCallContext,
        reason: String,
        risk_level: RiskLevel,
    ) -> ApprovalGateOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let Some(handler) = &self.approval else {
            // 未配置审批处理器时严格失败关闭，避免静默放行高风险工具。
            let output = ToolOutput {
                content: vec![ToolResultContent::Text(format!(
                    "工具 `{}` 需要审批但未配置审批处理器: {reason}",
                    call.tool_name
                ))],
                is_error: true,
                display_text: None,
            };
            self.finish_skipped_tool(ctx, call, output).await;
            return ApprovalGateOutcome::Denied;
        };

        let approval_req = ApprovalRequest {
            session_id: call.session_id.clone(),
            step_index: call.step_index,
            tool_use_id: call.tool_use_id.clone(),
            tool_name: call.tool_name.clone(),
            arguments: call.arguments.clone(),
            reason,
            risk_level,
        };
        // 先向审批处理器注册等待 Future，再广播 ApprovalRequested，
        // 确保监听该事件后同步或跨线程立即调用 resolve() 时槽位已就绪。
        let approval_fut = handler.request_approval(approval_req.clone(), ctx.cancel.clone());
        emit_event(
            &self.hooks,
            ctx.event_sink,
            AgentEvent::ApprovalRequested {
                request: approval_req,
            },
        )
        .await;

        // 人工审批挂起时间不计入步耗时（ADR-0011 第 1 节）。
        let wait_started = Instant::now();
        let decision = race_cancel(ctx.cancel, approval_fut).await;
        ctx.step.exclude_wait(wait_started.elapsed());
        match decision {
            Ok(ApprovalDecision::Approve) => {
                emit_event(
                    &self.hooks,
                    ctx.event_sink,
                    AgentEvent::ApprovalResolved {
                        session_id: call.session_id.clone(),
                        step_index: call.step_index,
                        tool_use_id: call.tool_use_id.clone(),
                        approved: true,
                        reason: None,
                    },
                )
                .await;
                ApprovalGateOutcome::Allow
            }
            Ok(ApprovalDecision::Deny { reason }) => {
                emit_event(
                    &self.hooks,
                    ctx.event_sink,
                    AgentEvent::ApprovalResolved {
                        session_id: call.session_id.clone(),
                        step_index: call.step_index,
                        tool_use_id: call.tool_use_id.clone(),
                        approved: false,
                        reason: Some(reason.clone()),
                    },
                )
                .await;
                let output = ToolOutput {
                    content: vec![ToolResultContent::Text(reason)],
                    is_error: true,
                    display_text: None,
                };
                self.finish_skipped_tool(ctx, call, output).await;
                ApprovalGateOutcome::Denied
            }
            Err(CoreError::Cancelled) => {
                ctx.step
                    .record_cancelled_tool(call, cancelled_tool_output(), 0);
                ApprovalGateOutcome::Cancelled
            }
            Err(err) => {
                ctx.step.record_tool(call, error_tool_output(&err), 0);
                ApprovalGateOutcome::Failed(err)
            }
        }
    }

    pub(super) async fn finish_skipped_tool<F>(
        &self,
        ctx: &mut ToolStepCtx<'_, F>,
        call: &ToolCallContext,
        output: ToolOutput,
    ) where
        F: FnMut(&AgentEvent) + Send,
    {
        emit_event(
            &self.hooks,
            ctx.event_sink,
            AgentEvent::ToolCallFinished {
                session_id: call.session_id.clone(),
                step_index: call.step_index,
                tool_use_id: call.tool_use_id.clone(),
                tool_name: call.tool_name.clone(),
                output: output.clone(),
                duration_ms: 0,
            },
        )
        .await;
        ctx.step.record_tool(call, output.clone(), 0);
        ctx.tool_result_blocks
            .push(tool_result_block(call.tool_use_id.clone(), output));
    }
}
