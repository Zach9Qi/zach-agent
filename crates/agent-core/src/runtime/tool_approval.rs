//! 工具前置 Hook 汇聚评估与人工审批挂起门禁。

use std::sync::Arc;
use std::time::Instant;

use crate::cancel::CancelToken;
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalPrompt, ApprovalRequest, ToolOutput, ToolResultContent,
};
use crate::spi::{BeforeToolCall, Hook, ToolCallContext, ToolHookDecision};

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

/// 汇聚多 Hook 的 `before_tool` 裁决，遵守 `Deny > RequireApproval > Allow`。
///
/// 当多个 Hook 同时返回 `RequireApproval` 时合并 `reason` 并清空 `remember_options`，
/// 防止单次记住选择绕过另一 Hook 的前置收紧拦截。
pub(super) async fn evaluate_before_tool(
    hooks: &[Arc<dyn Hook>],
    call: &BeforeToolCall<'_>,
    cancel: &CancelToken,
) -> Result<ToolHookDecision, CoreError> {
    let mut denied = false;
    let mut deny_reasons = Vec::new();
    let mut approval_reasons = Vec::new();
    let mut approval_prompts: Vec<ApprovalPrompt> = Vec::new();

    for hook in hooks {
        match race_cancel(cancel, hook.before_tool(call)).await? {
            ToolHookDecision::Allow => {}
            ToolHookDecision::RequireApproval(prompt) => {
                if !prompt.reason.trim().is_empty() && !approval_reasons.contains(&prompt.reason) {
                    approval_reasons.push(prompt.reason.clone());
                }
                approval_prompts.push(prompt);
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
    if let Some(mut first) = approval_prompts.first().cloned() {
        let multiple = approval_prompts.len() > 1;
        first.tool_use_id = call.tool_use_id.to_owned();
        first.tool_name = call.tool_name.to_owned();
        first.reason = if approval_reasons.is_empty() {
            "需要人工审批".into()
        } else {
            approval_reasons.join("; ")
        };
        if multiple {
            first.remember_options.clear();
        }
        return Ok(ToolHookDecision::RequireApproval(first));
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
            ToolHookDecision::RequireApproval(prompt) => {
                self.request_tool_approval(ctx, call, prompt).await
            }
        }
    }

    async fn request_tool_approval<F>(
        &self,
        ctx: &mut ToolStepCtx<'_, F>,
        call: &ToolCallContext,
        prompt: ApprovalPrompt,
    ) -> ApprovalGateOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let Some(handler) = &self.approval else {
            // 未配置审批处理器时严格失败关闭，避免静默放行高风险工具。
            let output = ToolOutput {
                content: vec![ToolResultContent::Text(format!(
                    "工具 `{}` 需要审批但未配置审批处理器: {}",
                    call.tool_name, prompt.reason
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
            prompt,
            arguments: call.arguments.clone(),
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
                let deny_text = reason
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or("用户拒绝执行工具调用")
                    .to_owned();
                emit_event(
                    &self.hooks,
                    ctx.event_sink,
                    AgentEvent::ApprovalResolved {
                        session_id: call.session_id.clone(),
                        step_index: call.step_index,
                        tool_use_id: call.tool_use_id.clone(),
                        approved: false,
                        reason,
                    },
                )
                .await;
                let output = ToolOutput {
                    content: vec![ToolResultContent::Text(deny_text)],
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
