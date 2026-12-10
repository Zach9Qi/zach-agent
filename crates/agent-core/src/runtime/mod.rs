//! 协议无关、可中断的 ReAct 执行运行时 `AgentRuntime`。
//!
//! 串联 `Context`、`Hook`、`ModelProvider`、`ResponseAccumulator`、`Tool`、`ApprovalHandler`
//! 与 `Storage`，保持严格的生命周期事件顺序与步末原子消息配对不变量。

mod defaults;
mod futures;
mod state;
mod step;
mod tool_approval;
mod tool_dispatch;
mod trace;

use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cancel::CancelToken;
use crate::error::CoreError;
use crate::ir::{AgentEvent, LastStepUsage, Message, ReasoningConfig, Role, RunResult, StopReason};
use crate::spi::{ApprovalHandler, BoxFuture, Context, Hook, ModelProvider, Storage, Tool};

pub use defaults::{NoopStorage, PassThroughContext, now_unix_ms};
pub use trace::{duration_to_ms, is_first_token_event};

use step::{StepFlow, emit_event};
use tool_dispatch::extract_tool_uses;
use trace::StepTrace;

/// 发起单轮 ReAct 执行的输入请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnRequest {
    pub session_id: String,
    pub model: String,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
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
            max_steps: None,
            run_id: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            initial_last_usage: None,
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
}

impl fmt::Debug for AgentRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentRuntime")
            .field("provider_id", &self.provider.id())
            .field("protocol", &self.provider.protocol())
            .field("tool_count", &self.tools.len())
            .field("hook_count", &self.hooks.len())
            .field("has_approval", &self.approval.is_some())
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
        Box::pin(self.execute_turn(request, cancel, event_sink))
    }

    async fn execute_turn<F>(
        &self,
        request: TurnRequest,
        cancel: CancelToken,
        mut event_sink: F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let mut state = match self
            .init_turn_state(&request, &cancel, &mut event_sink)
            .await
        {
            StepFlow::Continue(state) => state,
            StepFlow::Finish(terminal) => return *terminal,
        };

        let limit = request.max_steps.map_or(u32::MAX, NonZeroU32::get);
        for step_index in 0..limit {
            if cancel.is_cancelled() {
                // 步间取消：本步尚未开始，直接通过显式 TurnOutcomeRecord 落盘终态，不写入伪步骤 Trace（ADR-0024 第 2 节）。
                return state
                    .finish_cancelled(&*self.storage, &self.hooks, &mut event_sink)
                    .await;
            }

            emit_event(
                &self.hooks,
                &mut event_sink,
                AgentEvent::StepStarted {
                    session_id: state.session_id.clone(),
                    step_index,
                    model: Some(request.model.clone()),
                },
            )
            .await;
            let mut step = StepTrace::new(step_index, request.model.clone());

            let model_request = match self
                .prepare_model_request(&request, &mut state, &mut step, &cancel, &mut event_sink)
                .await
            {
                StepFlow::Continue(model_request) => model_request,
                StepFlow::Finish(terminal) => return *terminal,
            };

            let response = match self
                .stream_model_response(
                    model_request,
                    &mut state,
                    &mut step,
                    &cancel,
                    &mut event_sink,
                )
                .await
            {
                StepFlow::Continue(response) => response,
                StepFlow::Finish(terminal) => return *terminal,
            };

            let assistant_message = Message {
                role: Role::Assistant,
                content: response.content.clone(),
            };
            let tool_uses = extract_tool_uses(&response.content);

            if response.stop_reason != StopReason::ToolUse || tool_uses.is_empty() {
                return self
                    .finalize_terminal_step(
                        state,
                        &step,
                        &response,
                        assistant_message,
                        &tool_uses,
                        &mut event_sink,
                    )
                    .await;
            }

            if let StepFlow::Finish(terminal) = self
                .execute_tool_step(
                    &mut state,
                    &mut step,
                    assistant_message,
                    &tool_uses,
                    &cancel,
                    &mut event_sink,
                )
                .await
            {
                return *terminal;
            }
        }

        state
            .finish_max_steps(&*self.storage, &self.hooks, &mut event_sink)
            .await
    }
}
