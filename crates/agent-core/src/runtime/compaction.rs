//! 上下文摘要压缩编排辅助：串联前置 Hook、事件广播、`Context::compact`、校验落盘与后置 Hook。

use std::fmt;
use std::sync::Arc;

use crate::cancel::CancelToken;
use crate::compaction::{
    CompactionHookContext, CompactionHookDecision, CompactionRecord, CompactionRequest,
    CompactionTriggerKind,
};
use crate::error::CoreError;
use crate::ir::{AgentEvent, ProtocolKind};
use crate::spi::{Context, CostCalculator, Hook, ModelProvider, Storage};

use super::AgentRuntime;
use super::TurnRequest;
use super::futures::race_cancel;
use super::state::TurnState;
use super::step::emit_event;

/// 压缩编排所需的插件与存储依赖束，供微内核运行时与外部手动入口共用。
#[derive(Clone, Copy)]
pub struct CompactionRunEnv<'a> {
    pub context: &'a dyn Context,
    pub provider: &'a dyn ModelProvider,
    pub storage: &'a dyn Storage,
    pub hooks: &'a [Arc<dyn Hook>],
    pub cost_calculator: Option<&'a dyn CostCalculator>,
}

impl fmt::Debug for CompactionRunEnv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompactionRunEnv")
            .field("provider_id", &self.provider.id())
            .field("protocol", &self.provider.protocol())
            .field("hook_count", &self.hooks.len())
            .field("has_cost_calculator", &self.cost_calculator.is_some())
            .finish()
    }
}

/// 单次压缩编排的成功分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionExecutionOutcome {
    /// 已校验并落盘的新检查点（`Hook::after_compact` 与 `ContextCompacted` 已触发）。
    Compacted(Box<CompactionRecord>),
    /// 未生成检查点：`Hook::before_compact` 返回 `Skip` 短路，或 `Context::compact` 返回 `Ok(None)`。
    NoChange,
}

/// 执行完整的检查点式上下文压缩流程（ADR-0025 第 2 节）。
///
/// 顺序：`Hook::before_compact`（`Skip` 短路；`Override` 跳过 `Context::compact`）->
/// `ContextCompactionStarted` -> `Context::compact` -> 校验 `CompactionRecord` 不变量与 `session_id` ->
/// `Storage::append_compaction` -> `Hook::after_compact` -> `ContextCompacted` / `ContextCompactionFailed`。
/// 若任意阶段遇到 `CoreError::Cancelled` 或 `cancel.is_cancelled()`，立即向上返回 `Err(CoreError::Cancelled)`，
/// 不发出 `ContextCompactionFailed` 且不触发硬裁剪回退。
pub async fn run_compaction<F>(
    env: CompactionRunEnv<'_>,
    mut request: CompactionRequest,
    cancel: &CancelToken,
    event_sink: &mut F,
) -> Result<CompactionExecutionOutcome, CoreError>
where
    F: FnMut(&AgentEvent) + Send,
{
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let session_id = request.session_id.clone();
    let trigger_kind = request.trigger_kind;
    let mut hook_ctx = CompactionHookContext {
        session_id: session_id.clone(),
        protocol: request.protocol,
        model: request.model.clone(),
        trigger_kind,
        history_len: request.history.len(),
        latest_compaction: request.latest_compaction.clone(),
        focus_prompt: request.focus_prompt.clone(),
        extra_instructions: request.extra_instructions.clone(),
    };

    let mut override_record: Option<CompactionRecord> = None;
    for hook in env.hooks {
        match race_cancel(cancel, hook.before_compact(&mut hook_ctx)).await {
            Ok(CompactionHookDecision::Continue) => {}
            Ok(CompactionHookDecision::Skip { .. }) => {
                return Ok(CompactionExecutionOutcome::NoChange);
            }
            Ok(CompactionHookDecision::Override { record }) => {
                override_record = Some(*record);
                break;
            }
            Err(err) => {
                return fail_or_cancel(
                    env.hooks,
                    event_sink,
                    &session_id,
                    trigger_kind,
                    err,
                    cancel,
                )
                .await;
            }
        }
    }

    emit_event(
        env.hooks,
        event_sink,
        AgentEvent::ContextCompactionStarted {
            session_id: session_id.clone(),
            trigger_kind,
        },
    )
    .await;

    let record = if let Some(record) = override_record {
        record
    } else {
        let request_model = hook_ctx.model.clone();
        request.model = hook_ctx.model;
        request.latest_compaction = hook_ctx.latest_compaction;
        request.focus_prompt = hook_ctx.focus_prompt;
        request.extra_instructions = hook_ctx.extra_instructions;

        match race_cancel(
            cancel,
            env.context.compact(request, env.provider, cancel.clone()),
        )
        .await
        {
            Ok(Some(mut record)) => {
                if let (Some(calc), Some(usage)) =
                    (env.cost_calculator, record.details.usage.as_ref())
                {
                    record.details.cost_micro_usd = calc.calculate_cost_micro_usd(
                        &request_model,
                        record.details.model.as_deref(),
                        usage,
                    );
                }
                record
            }
            Ok(None) => return Ok(CompactionExecutionOutcome::NoChange),
            Err(err) => {
                return fail_or_cancel(
                    env.hooks,
                    event_sink,
                    &session_id,
                    trigger_kind,
                    err,
                    cancel,
                )
                .await;
            }
        }
    };

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    if let Err(err) = validate_compaction_for_session(&record, &session_id) {
        return fail_or_cancel(
            env.hooks,
            event_sink,
            &session_id,
            trigger_kind,
            err,
            cancel,
        )
        .await;
    }

    if let Err(err) = env.storage.append_compaction(&record).await {
        return fail_or_cancel(
            env.hooks,
            event_sink,
            &session_id,
            trigger_kind,
            err,
            cancel,
        )
        .await;
    }

    for hook in env.hooks {
        hook.after_compact(&record).await;
    }

    emit_event(
        env.hooks,
        event_sink,
        AgentEvent::ContextCompacted {
            session_id,
            record: record.clone(),
        },
    )
    .await;

    Ok(CompactionExecutionOutcome::Compacted(Box::new(record)))
}

/// 单轮循环内执行压缩后的统一分类，供步前自动压缩与双路径超窗恢复复用。
pub(super) enum TurnCompactionOutcome {
    Compacted,
    NoChange,
    Cancelled,
    Failed(CoreError),
}

impl AgentRuntime {
    /// 使用当前运行时的插件与模型适配器执行单次压缩（供内部循环与外部手动 `/compact` 共用）。
    pub async fn compact<F>(
        &self,
        request: CompactionRequest,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> Result<CompactionExecutionOutcome, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        run_compaction(
            CompactionRunEnv {
                context: &*self.context,
                provider: &*self.provider,
                storage: &*self.storage,
                hooks: &self.hooks,
                cost_calculator: self.cost_calculator.as_deref(),
            },
            request,
            cancel,
            event_sink,
        )
        .await
    }

    /// 构造本轮压缩请求、执行压缩、应用新检查点并统一收敛取消与错误结果。
    pub(super) async fn run_turn_compaction<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        trigger: CompactionTriggerKind,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> TurnCompactionOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let compact_req =
            build_compaction_request(request, state, self.provider.protocol(), trigger);
        match self.compact(compact_req, cancel, event_sink).await {
            Ok(CompactionExecutionOutcome::Compacted(record)) => {
                state.apply_compacted_record(*record);
                TurnCompactionOutcome::Compacted
            }
            Ok(CompactionExecutionOutcome::NoChange) => TurnCompactionOutcome::NoChange,
            Err(CoreError::Cancelled) => TurnCompactionOutcome::Cancelled,
            Err(_) if cancel.is_cancelled() => TurnCompactionOutcome::Cancelled,
            Err(err) => TurnCompactionOutcome::Failed(err),
        }
    }
}

fn validate_compaction_for_session(
    record: &CompactionRecord,
    expected_session_id: &str,
) -> Result<(), CoreError> {
    record.validate()?;
    if record.session_id != expected_session_id {
        return Err(CoreError::InvalidInput {
            message: format!(
                "压缩检查点 `{}` 的 session_id（`{}`）与目标会话 `{expected_session_id}` 不一致",
                record.id, record.session_id
            ),
        });
    }
    Ok(())
}

async fn fail_or_cancel<F>(
    hooks: &[Arc<dyn Hook>],
    event_sink: &mut F,
    session_id: &str,
    trigger_kind: CompactionTriggerKind,
    err: CoreError,
    cancel: &CancelToken,
) -> Result<CompactionExecutionOutcome, CoreError>
where
    F: FnMut(&AgentEvent) + Send,
{
    if matches!(err, CoreError::Cancelled) || cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    emit_event(
        hooks,
        event_sink,
        AgentEvent::ContextCompactionFailed {
            session_id: session_id.to_owned(),
            trigger_kind,
            error: err.to_string(),
        },
    )
    .await;
    Err(err)
}

fn build_compaction_request(
    request: &TurnRequest,
    state: &TurnState,
    protocol: ProtocolKind,
    trigger_kind: CompactionTriggerKind,
) -> CompactionRequest {
    CompactionRequest {
        session_id: state.session_id.clone(),
        protocol,
        model: request.model.clone(),
        system: request.system.clone(),
        history: state.history.clone(),
        tools: state.tool_definitions.clone(),
        latest_compaction: state.latest_compaction.clone(),
        max_context_tokens: request.max_context_tokens,
        max_output_tokens: request.max_tokens.map(u64::from),
        trigger_kind,
        focus_prompt: None,
        extra_instructions: None,
        active_skill_ids: state.current_active_skill_ids(),
        authorized_skill_contents: request.authorized_skill_contents.clone(),
        reasoning: request.reasoning.clone(),
        cache_policy: request.cache_policy,
    }
}
