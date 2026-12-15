//! 协议无关、可中断的 ReAct 执行运行时 `AgentRuntime`。
//!
//! 串联 `Context`、`Hook`、`ModelProvider`、`ResponseAccumulator`、`Tool`、`ApprovalHandler`
//! 与 `Storage`，保持严格的生命周期事件顺序与步末原子消息配对不变量。

mod compaction;
mod defaults;
mod futures;
mod init;
mod retry_loop;
mod state;
mod step;
mod tool_approval;
mod tool_dispatch;
mod tool_image_ext;
mod trace;

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cancel::CancelToken;
use crate::compaction::{ActiveSkillReinjection, CompactionTriggerKind};
use crate::error::{CoreError, ProviderRecoveryAction};
use crate::ir::{
    AgentEvent, LastStepUsage, Message, PromptCachePolicy, ReasoningConfig, Role, RunResult,
    StopReason, SystemPrompt,
};
use crate::retry::RetryPolicy;
use crate::run_control::RunControlToken;
use crate::spi::{
    ApprovalHandler, BoxFuture, Context, CostCalculator, Hook, ModelProvider, NoopRetrySleeper,
    RetrySleeper, Storage, Tool,
};

pub use compaction::{CompactionExecutionOutcome, CompactionRunEnv, run_compaction};
pub use defaults::{NoopStorage, PassThroughContext, now_unix_ms};
pub use trace::{duration_to_ms, is_first_token_event};

use compaction::TurnCompactionOutcome;
use step::{CompletedModelStep, StepFlow, StreamOutcome, TurnState, emit_event};
use tool_dispatch::extract_tool_uses;
use trace::StepTrace;

enum SingleStepFlow {
    AdvanceStep,
    Finish(Box<Result<RunResult, CoreError>>),
}

/// 发起单轮 ReAct 执行的输入请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnRequest {
    pub session_id: String,
    pub model: String,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    /// `max_context_tokens` 是否来自模型目录或用户覆写的明确对齐窗口（非 200k 兜底值）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens_known: Option<bool>,
    /// 单轮最大执行步数上限；`None` 表示不设上限（以 `u32::MAX` 为步序号物理边界，ADR-0014 决策 7）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<NonZeroU32>,
    /// 宿主分配的运行 ID，用作 `TraceEntry.id` 前缀；缺省或空白时由运行时生成进程内唯一值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// 是否启用步前自动压缩；`None` 时由 SPI 侧按 `false` 处理（ADR-0025 第 2 节）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_enabled: Option<bool>,
    /// 自动压缩阈值百分比（`50..=85`）；`None` 时回落默认值 `85`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold_percent: Option<u8>,
    /// 跨轮恢复的最近一步真实模型 Token 用量锚点。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_last_usage: Option<LastStepUsage>,
    /// 已由上层原子落盘的用户消息序号；存在时复用该记录作本轮锚点并跳过追加。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_persisted_user_seq: Option<u64>,
    /// 是否为检查点续跑模式（`true` 时沿用已有用户消息锚点，仅在前端流桥接层跳过重复的用户提交事件）。
    #[serde(default)]
    pub resume_turn: bool,
    /// 本轮首个执行步的起始 `step_index`（默认 `0`；续跑时从该 `turn_seq` 已落盘最大 `step_index + 1` 起算）。
    #[serde(default)]
    pub initial_step_index: u32,
    /// 本轮初始已激活的技能 ID 列表（按 LRU 从旧到新排列，已按当前授权策略收敛）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initial_active_skill_ids: Vec<String>,
    /// 本轮已授权且可读取正文的技能快照，供活跃技能微裁剪豁免与压缩重注使用。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
    /// 本轮模型调用的前缀缓存策略（默认 `Enabled { ttl: Default }`）。
    #[serde(default)]
    pub cache_policy: PromptCachePolicy,
}

impl TurnRequest {
    /// 构造默认不设步数上限的单轮请求。
    #[must_use]
    pub fn new(
        session_id: impl Into<String>,
        model: impl Into<String>,
        messages: Vec<Message>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            model: model.into(),
            messages,
            system: None,
            max_tokens: None,
            temperature: None,
            stop_sequences: Vec::new(),
            reasoning: None,
            max_context_tokens: None,
            window_tokens_known: None,
            max_steps: None,
            run_id: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            initial_last_usage: None,
            pre_persisted_user_seq: None,
            resume_turn: false,
            initial_step_index: 0,
            initial_active_skill_ids: Vec::new(),
            authorized_skill_contents: BTreeMap::new(),
            cache_policy: PromptCachePolicy::default(),
        }
    }
}

/// 组装模型适配器与各类 SPI 插件的可中断 ReAct 运行时。
pub struct AgentRuntime {
    provider: Arc<dyn ModelProvider>,
    tools: Vec<Arc<dyn Tool>>,
    storage: Arc<dyn Storage>,
    context: Arc<dyn Context>,
    hooks: Vec<Arc<dyn Hook>>,
    approval: Option<Arc<dyn ApprovalHandler>>,
    cost_calculator: Option<Arc<dyn CostCalculator>>,
    retry_policy: RetryPolicy,
    retry_sleeper: Arc<dyn RetrySleeper>,
}

impl fmt::Debug for AgentRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentRuntime")
            .field("provider_id", &self.provider.id())
            .field("protocol", &self.provider.protocol())
            .field("tool_count", &self.tools.len())
            .field("hook_count", &self.hooks.len())
            .field("has_approval", &self.approval.is_some())
            .field("has_cost_calculator", &self.cost_calculator.is_some())
            .finish()
    }
}

impl AgentRuntime {
    /// 以必填的 `ModelProvider` 构造运行时，其余插件默认为轻量空实现。
    #[must_use]
    pub fn new(provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            provider,
            tools: Vec::new(),
            storage: Arc::new(NoopStorage),
            context: Arc::new(PassThroughContext),
            hooks: Vec::new(),
            approval: None,
            cost_calculator: None,
            retry_policy: RetryPolicy::default(),
            retry_sleeper: Arc::new(NoopRetrySleeper),
        }
    }

    /// 注入可供模型调用的工具清单。
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<Arc<dyn Tool>>) -> Self {
        self.tools = tools;
        self
    }

    /// 注入会话与消息存储插件。
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn Storage>) -> Self {
        self.storage = storage;
        self
    }

    /// 注入上下文准备与裁剪插件。
    #[must_use]
    pub fn with_context(mut self, context: Arc<dyn Context>) -> Self {
        self.context = context;
        self
    }

    /// 注入生命周期 Hook 列表。
    #[must_use]
    pub fn with_hooks(mut self, hooks: Vec<Arc<dyn Hook>>) -> Self {
        self.hooks = hooks;
        self
    }

    /// 注入人工或宿主审批处理器。
    #[must_use]
    pub fn with_approval_handler(mut self, approval: Arc<dyn ApprovalHandler>) -> Self {
        self.approval = Some(approval);
        self
    }

    /// 注入模型单步与压缩微美元计费器。
    #[must_use]
    pub fn with_cost_calculator(mut self, cost_calculator: Arc<dyn CostCalculator>) -> Self {
        self.cost_calculator = Some(cost_calculator);
        self
    }

    /// 覆写单步模型调用重试策略（默认最多重试 4 次、60s 封顶快败）。
    #[must_use]
    pub fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    /// 注入退避休眠实现（生产环境由 `agent-runtime` 注入 `TokioRetrySleeper`）。
    #[must_use]
    pub fn with_retry_sleeper(mut self, retry_sleeper: Arc<dyn RetrySleeper>) -> Self {
        self.retry_sleeper = retry_sleeper;
        self
    }

    /// 执行单轮 ReAct 循环。
    pub fn run_turn(
        &self,
        request: TurnRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<RunResult, CoreError>> {
        self.run_turn_with_sink(request, cancel, |_| {})
    }

    /// 执行单轮 ReAct 循环，并向外部同步事件接收端实时广播每条 `AgentEvent`。
    ///
    /// 受控终态（`Completed` / `Cancelled` / `MaxStepsExceeded`）发出对应 `RunFinished` 后返回 `Ok(RunResult)`；
    /// 非取消的未恢复错误先发出 `RunFinished(Failed)`，再向上返回 `Err(CoreError)`。
    pub fn run_turn_with_sink<'a, F>(
        &'a self,
        request: TurnRequest,
        cancel: CancelToken,
        event_sink: F,
    ) -> BoxFuture<'a, Result<RunResult, CoreError>>
    where
        F: FnMut(&AgentEvent) + Send + 'a,
    {
        self.run_turn_with_control(request, RunControlToken::from_cancel(cancel), event_sink)
    }

    /// 使用统一 `RunControlToken`（同时支持 `cancel` 与分代 `skip_retry_wait`）执行单轮 ReAct 循环。
    pub fn run_turn_with_control<'a, F>(
        &'a self,
        request: TurnRequest,
        control: RunControlToken,
        event_sink: F,
    ) -> BoxFuture<'a, Result<RunResult, CoreError>>
    where
        F: FnMut(&AgentEvent) + Send + 'a,
    {
        Box::pin(self.execute_turn(request, control, event_sink))
    }

    async fn execute_turn<F>(
        &self,
        request: TurnRequest,
        control: RunControlToken,
        mut event_sink: F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let cancel = control.cancel_token();
        let mut state = match self
            .init_turn_state(&request, cancel, &mut event_sink)
            .await
        {
            StepFlow::Continue(state) => state,
            StepFlow::Finish(terminal) => return *terminal,
        };

        let limit = request.max_steps.map_or(u32::MAX, NonZeroU32::get);
        let mut step_index: u32 = request.initial_step_index;
        while state.steps_completed < limit {
            if control.is_cancelled() {
                // 步间取消：本步尚未开始，直接通过显式 TurnOutcomeRecord 落盘终态，不写入伪步骤 Trace（ADR-0024 第 2 节）。
                return state
                    .finish_cancelled(&*self.storage, &self.hooks, &mut event_sink)
                    .await;
            }

            match self
                .run_single_step(step_index, &request, &mut state, &control, &mut event_sink)
                .await
            {
                SingleStepFlow::AdvanceStep => {
                    let Some(next) = step_index.checked_add(1) else {
                        break;
                    };
                    step_index = next;
                }
                SingleStepFlow::Finish(terminal) => return *terminal,
            }
        }

        state
            .finish_max_steps(&*self.storage, &self.hooks, &mut event_sink)
            .await
    }

    async fn run_single_step<F>(
        &self,
        step_index: u32,
        request: &TurnRequest,
        state: &mut TurnState,
        control: &RunControlToken,
        event_sink: &mut F,
    ) -> SingleStepFlow
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let cancel = control.cancel_token();
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::StepStarted {
                session_id: state.session_id.clone(),
                step_index,
                model: Some(request.model.clone()),
            },
        )
        .await;
        let mut step = StepTrace::new(step_index, request.model.clone());

        let completed = loop {
            let allow_auto_compact = !step.overflow_attempted && !state.awaiting_overflow_retry;
            let prepared_call = match self
                .prepare_model_request(
                    request,
                    state,
                    &mut step,
                    allow_auto_compact,
                    cancel,
                    event_sink,
                )
                .await
            {
                StepFlow::Continue(prepared_call) => prepared_call,
                StepFlow::Finish(terminal) => return SingleStepFlow::Finish(terminal),
            };

            match self
                .stream_model_response_or_overflow(
                    prepared_call.model_request,
                    state,
                    &mut step,
                    control,
                    event_sink,
                )
                .await
            {
                StreamOutcome::Completed(response) => {
                    break CompletedModelStep {
                        response,
                        effective: prepared_call.effective,
                    };
                }
                StreamOutcome::PreOutputOverflow(err) => {
                    if step.overflow_attempted
                        || state.awaiting_overflow_retry
                        || state.consecutive_compaction_failures >= 2
                    {
                        return SingleStepFlow::Finish(Box::new(
                            self.abort_step_and_finish(state, &step, err, event_sink)
                                .await,
                        ));
                    }
                    step.overflow_attempted = true;
                    if let StepFlow::Finish(terminal) = self
                        .recover_pre_output_overflow(request, state, &step, err, cancel, event_sink)
                        .await
                    {
                        return SingleStepFlow::Finish(terminal);
                    }
                    step.reset_for_retry(&request.model);
                }
                StreamOutcome::Finished(terminal) => return SingleStepFlow::Finish(terminal),
            }
        };

        self.handle_model_response(request, state, &mut step, completed, cancel, event_sink)
            .await
    }

    async fn recover_pre_output_overflow<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        step: &StepTrace,
        overflow_err: CoreError,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<()>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        match self
            .run_turn_compaction(
                request,
                state,
                CompactionTriggerKind::OverflowRecovery,
                cancel,
                event_sink,
            )
            .await
        {
            TurnCompactionOutcome::Compacted => {
                state.awaiting_overflow_retry = true;
                StepFlow::Continue(())
            }
            TurnCompactionOutcome::NoChange => StepFlow::finish(
                self.abort_step_and_finish(state, step, overflow_err, event_sink)
                    .await,
            ),
            TurnCompactionOutcome::Cancelled => StepFlow::finish(
                self.abort_step_and_finish(state, step, CoreError::Cancelled, event_sink)
                    .await,
            ),
            TurnCompactionOutcome::Failed(compact_err) => StepFlow::finish(
                self.abort_step_and_finish(state, step, compact_err, event_sink)
                    .await,
            ),
        }
    }

    async fn handle_model_response<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        step: &mut StepTrace,
        completed: CompletedModelStep,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> SingleStepFlow
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let CompletedModelStep {
            response,
            effective,
        } = completed;
        if response.stop_reason == StopReason::ContextWindowExceeded {
            return self
                .handle_path2_overflow(request, state, step, cancel, event_sink)
                .await;
        }

        state.awaiting_overflow_retry = false;
        let assistant_message = Message {
            role: Role::Assistant,
            content: response.content.clone(),
        };
        let tool_uses = extract_tool_uses(&response.content);

        if response.stop_reason != StopReason::ToolUse || tool_uses.is_empty() {
            // 仅当终步无须补写未执行工具的错误 ToolResult 且未取消时，补发步末精确上下文遥测。
            if tool_uses.is_empty() && !cancel.is_cancelled() {
                self.emit_post_model_context_status(
                    request,
                    state,
                    step,
                    effective,
                    &assistant_message,
                    event_sink,
                )
                .await;
            }
            return SingleStepFlow::Finish(Box::new(
                self.finalize_terminal_step(
                    state,
                    step,
                    &response,
                    assistant_message,
                    &tool_uses,
                    event_sink,
                )
                .await,
            ));
        }

        if !cancel.is_cancelled() {
            self.emit_post_model_context_status(
                request,
                state,
                step,
                effective,
                &assistant_message,
                event_sink,
            )
            .await;
        }
        match self
            .execute_tool_step(
                state,
                step,
                assistant_message,
                &tool_uses,
                cancel,
                event_sink,
            )
            .await
        {
            StepFlow::Continue(()) => SingleStepFlow::AdvanceStep,
            StepFlow::Finish(terminal) => SingleStepFlow::Finish(terminal),
        }
    }

    async fn handle_path2_overflow<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        step: &StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> SingleStepFlow
    where
        F: FnMut(&AgentEvent) + Send,
    {
        // Path 2：不持久化残缺助手消息、不推进 steps_completed，仅提交 Completed(ContextWindowExceeded) Trace 并清除用量锚点。
        state.last_usage = None;
        let step_finished = match self.commit_step_trace(&state.scope, step).await {
            Ok((event, trace_ts)) => {
                state.record_trace_persisted(trace_ts);
                event
            }
            Err(CoreError::Cancelled) => {
                return SingleStepFlow::Finish(Box::new(
                    state
                        .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                        .await,
                ));
            }
            Err(err) => {
                return SingleStepFlow::Finish(Box::new(
                    state
                        .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                        .await,
                ));
            }
        };
        emit_event(&self.hooks, event_sink, step_finished).await;

        if cancel.is_cancelled() {
            return SingleStepFlow::Finish(Box::new(
                state
                    .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                    .await,
            ));
        }
        if step.overflow_attempted
            || state.awaiting_overflow_retry
            || state.consecutive_compaction_failures >= 2
        {
            return SingleStepFlow::Finish(Box::new(
                state
                    .finish_failed(
                        &*self.storage,
                        &self.hooks,
                        event_sink,
                        CoreError::Provider {
                            message:
                                "模型在超窗恢复或连续压缩失败熔断后仍返回 context_window_exceeded"
                                    .into(),
                            status_code: None,
                            recovery: ProviderRecoveryAction::ContextOverflow,
                            retry_after_ms: None,
                            code: Some("context_length_exceeded".into()),
                        },
                    )
                    .await,
            ));
        }

        match self
            .run_turn_compaction(
                request,
                state,
                CompactionTriggerKind::OverflowRecovery,
                cancel,
                event_sink,
            )
            .await
        {
            TurnCompactionOutcome::Compacted => {
                state.awaiting_overflow_retry = true;
                SingleStepFlow::AdvanceStep
            }
            TurnCompactionOutcome::NoChange => SingleStepFlow::Finish(Box::new(
                state
                    .finish_failed(
                        &*self.storage,
                        &self.hooks,
                        event_sink,
                        CoreError::Context {
                            message: "模型返回 context_window_exceeded，但当前会话历史无可安全压缩的切分点".into(),
                        },
                    )
                    .await,
            )),
            TurnCompactionOutcome::Cancelled => SingleStepFlow::Finish(Box::new(
                state
                    .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                    .await,
            )),
            TurnCompactionOutcome::Failed(compact_err) => SingleStepFlow::Finish(Box::new(
                state
                    .finish_failed(&*self.storage, &self.hooks, event_sink, compact_err)
                    .await,
            )),
        }
    }
}
