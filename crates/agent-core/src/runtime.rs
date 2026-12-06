//! 协议无关、可中断的 ReAct 执行运行时 `AgentRuntime`。
//!
//! 串联 `Context`、`Hook`、`ModelProvider`、`ResponseAccumulator`、`Tool`、`ApprovalHandler`
//! 与 `Storage`，保持严格的生命周期事件顺序与步末原子消息配对不变量。

use std::fmt;
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::accumulator::ResponseAccumulator;
use crate::cancel::{CancelFuture, CancelToken};
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalRequest, ContentBlock, Message, ModelRequest,
    ModelResponse, ModelStreamEvent, ReasoningConfig, RiskLevel, Role, RunOutcome, RunResult,
    SessionRecord, StopReason, StoredMessage, StreamBlockDelta, StreamBlockKind, TokenUsage,
    ToolDefinition, ToolOutput, ToolOutputDelta, ToolResultContent, TraceEntry, TraceStepStatus,
    TraceToolRecord, TraceToolStatus,
};
use crate::spi::{
    ApprovalHandler, BoxFuture, Context, ContextInput, Hook, ModelProvider, ModelStream,
    PreparedContext, ProgressQueue, Storage, Tool, ToolCallContext, ToolHookDecision, ToolProgress,
    lock_queue,
};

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
        }
    }
}

/// 默认透传上下文插件：原样返回系统提示与完整历史。
#[derive(Debug, Clone, Copy, Default)]
pub struct PassThroughContext;

impl Context for PassThroughContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        Box::pin(std::future::ready(Ok(PreparedContext {
            system: input.system,
            messages: input.history,
        })))
    }
}

/// 默认空操作存储插件：供尚未接入持久化后端的场景使用。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopStorage;

impl Storage for NoopStorage {
    fn create_session(&self, _session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn get_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_messages<'a>(
        &'a self,
        _session_id: &'a str,
        _messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_messages<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_traces<'a>(
        &'a self,
        _session_id: &'a str,
        _entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_traces<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn rename_session<'a>(
        &'a self,
        _session_id: &'a str,
        _title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn update_session_workspace<'a>(
        &'a self,
        _session_id: &'a str,
        _workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn delete_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(std::future::ready(Ok(false)))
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
        let session_id = request.session_id.clone();
        let mut total_usage = TokenUsage::default();
        let mut turn_messages: Vec<Message> = Vec::new();
        let mut steps_completed: u32 = 0;

        emit_event(
            &self.hooks,
            &mut event_sink,
            AgentEvent::RunStarted {
                session_id: session_id.clone(),
            },
        )
        .await;

        if let Err(err) = validate_turn_request(&request) {
            return finish_failed(&self.hooks, &mut event_sink, &session_id, total_usage, err)
                .await;
        }

        if cancel.is_cancelled() {
            return finish_cancelled(
                &self.hooks,
                &mut event_sink,
                session_id,
                turn_messages,
                steps_completed,
                total_usage,
            )
            .await;
        }

        let mut loaded = match race_cancel(&cancel, self.storage.load_messages(&session_id)).await {
            Ok(messages) => messages,
            Err(CoreError::Cancelled) => {
                return finish_cancelled(
                    &self.hooks,
                    &mut event_sink,
                    session_id,
                    turn_messages,
                    steps_completed,
                    total_usage,
                )
                .await;
            }
            Err(err) => {
                return finish_failed(&self.hooks, &mut event_sink, &session_id, total_usage, err)
                    .await;
            }
        };
        loaded.sort_by_key(|m| m.seq);
        let mut next_seq = loaded.last().map_or(0, |m| m.seq.saturating_add(1));
        let mut turn_seq = last_user_seq(&loaded).unwrap_or(0);
        let mut history: Vec<Message> = loaded.into_iter().map(|m| m.message).collect();

        if !request.messages.is_empty() {
            let initial_batch = make_stored_batch(&session_id, &mut next_seq, &request.messages);
            if let Some(seq) = last_user_seq(&initial_batch) {
                turn_seq = seq;
            }
            match race_cancel(
                &cancel,
                self.storage.append_messages(&session_id, &initial_batch),
            )
            .await
            {
                Ok(()) => history.extend(request.messages.iter().cloned()),
                Err(CoreError::Cancelled) => {
                    return finish_cancelled(
                        &self.hooks,
                        &mut event_sink,
                        session_id,
                        turn_messages,
                        steps_completed,
                        total_usage,
                    )
                    .await;
                }
                Err(err) => {
                    return finish_failed(
                        &self.hooks,
                        &mut event_sink,
                        &session_id,
                        total_usage,
                        err,
                    )
                    .await;
                }
            }
        }

        let tool_definitions: Vec<ToolDefinition> =
            self.tools.iter().map(|tool| tool.definition()).collect();
        let scope = TraceScope {
            run_id: resolve_run_id(request.run_id.as_deref(), &session_id, turn_seq),
            session_id: session_id.clone(),
            turn_seq,
        };

        let limit = request.max_steps.map_or(u32::MAX, NonZeroU32::get);
        for step_index in 0..limit {
            if cancel.is_cancelled() {
                // 步间取消：本步尚未开始，写一条零耗时、无响应的 Cancelled Trace（尽力单次写入）。
                // 否则回合最后一条 Trace 停在上一步的 Completed，重启后的历史投影会把取消误判为完成。
                // 不带模型名：本步从未请求模型，投影据此把它当回合边界标记而非一个步骤（ADR-0011 第 6 节）。
                let boundary = StepTrace::boundary(step_index);
                self.record_aborted_step(&scope, &boundary, None).await;
                return finish_cancelled(
                    &self.hooks,
                    &mut event_sink,
                    session_id,
                    turn_messages,
                    steps_completed,
                    total_usage,
                )
                .await;
            }

            emit_event(
                &self.hooks,
                &mut event_sink,
                AgentEvent::StepStarted {
                    session_id: session_id.clone(),
                    step_index,
                    model: Some(request.model.clone()),
                },
            )
            .await;
            let mut step = StepTrace::new(step_index, request.model.clone());

            let prepared = match race_cancel(
                &cancel,
                self.context.prepare(ContextInput {
                    session_id: session_id.clone(),
                    system: request.system.clone(),
                    history: history.clone(),
                    tools: tool_definitions.clone(),
                    max_context_tokens: request.max_context_tokens,
                    max_output_tokens: request.max_tokens.map(u64::from),
                }),
            )
            .await
            {
                Ok(prepared) => prepared,
                Err(CoreError::Cancelled) => {
                    self.record_aborted_step(&scope, &step, None).await;
                    return finish_cancelled(
                        &self.hooks,
                        &mut event_sink,
                        session_id,
                        turn_messages,
                        steps_completed,
                        total_usage,
                    )
                    .await;
                }
                Err(err) => {
                    self.record_aborted_step(&scope, &step, Some(&err)).await;
                    return finish_failed(
                        &self.hooks,
                        &mut event_sink,
                        &session_id,
                        total_usage,
                        err,
                    )
                    .await;
                }
            };

            let mut model_request = ModelRequest {
                model: request.model.clone(),
                system: prepared.system,
                messages: prepared.messages,
                tools: tool_definitions.clone(),
                max_tokens: request.max_tokens,
                temperature: request.temperature,
                stop_sequences: request.stop_sequences.clone(),
                reasoning: request.reasoning.clone(),
            };

            for hook in &self.hooks {
                match race_cancel(&cancel, hook.before_model(step_index, &mut model_request)).await
                {
                    Ok(()) => {}
                    Err(CoreError::Cancelled) => {
                        self.record_aborted_step(&scope, &step, None).await;
                        return finish_cancelled(
                            &self.hooks,
                            &mut event_sink,
                            session_id,
                            turn_messages,
                            steps_completed,
                            total_usage,
                        )
                        .await;
                    }
                    Err(err) => {
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                }
            }

            if !model_request.model.trim().is_empty() {
                step.observe_model(&model_request.model);
            }
            step.begin_model_call();

            let mut stream =
                match race_cancel(&cancel, self.provider.stream(model_request, cancel.clone()))
                    .await
                {
                    Ok(stream) => stream,
                    Err(CoreError::Cancelled) => {
                        step.finish_model_call();
                        self.record_aborted_step(&scope, &step, None).await;
                        return finish_cancelled(
                            &self.hooks,
                            &mut event_sink,
                            session_id,
                            turn_messages,
                            steps_completed,
                            total_usage,
                        )
                        .await;
                    }
                    Err(err) => {
                        step.finish_model_call();
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                };

            let mut acc = ResponseAccumulator::new();
            loop {
                match race_cancel(
                    &cancel,
                    NextStreamEvent {
                        stream: &mut stream,
                    },
                )
                .await
                {
                    Ok(Some(event)) => {
                        if let Err(err) = acc.push(&event) {
                            step.finish_model_call();
                            self.record_aborted_step(&scope, &step, Some(&err)).await;
                            return finish_failed(
                                &self.hooks,
                                &mut event_sink,
                                &session_id,
                                total_usage,
                                err,
                            )
                            .await;
                        }
                        step.observe_stream_event(&event);
                        emit_event(
                            &self.hooks,
                            &mut event_sink,
                            AgentEvent::ModelStream {
                                session_id: session_id.clone(),
                                step_index,
                                event,
                            },
                        )
                        .await;
                    }
                    Ok(None) => break,
                    Err(CoreError::Cancelled) => {
                        step.finish_model_call();
                        self.record_aborted_step(&scope, &step, None).await;
                        return finish_cancelled(
                            &self.hooks,
                            &mut event_sink,
                            session_id,
                            turn_messages,
                            steps_completed,
                            total_usage,
                        )
                        .await;
                    }
                    Err(err) => {
                        step.finish_model_call();
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                }
            }

            let response = match acc.finish() {
                Ok(response) => response,
                Err(err) => {
                    step.finish_model_call();
                    self.record_aborted_step(&scope, &step, Some(&err)).await;
                    return finish_failed(
                        &self.hooks,
                        &mut event_sink,
                        &session_id,
                        total_usage,
                        err,
                    )
                    .await;
                }
            };

            let model_duration_ms = step.finish_model_call();
            total_usage = add_token_usage(total_usage, response.usage);
            step.observe_response(&response);
            emit_event(
                &self.hooks,
                &mut event_sink,
                AgentEvent::ModelCompleted {
                    session_id: session_id.clone(),
                    step_index,
                    response: response.clone(),
                    model: step.model.clone(),
                    first_token_ms: step.first_token_ms,
                    model_duration_ms,
                },
            )
            .await;

            let assistant_message = Message {
                role: Role::Assistant,
                content: response.content.clone(),
            };
            let tool_uses = extract_tool_uses(&response.content);

            if response.stop_reason != StopReason::ToolUse || tool_uses.is_empty() {
                // 若非 ToolUse 停止原因（如 MaxTokens / PauseTurn）仍包含已闭合的 ToolUse 块，
                // 必须同步补齐配对的错误 ToolResult 一起原子落盘，避免后续轮次因孤立 ToolUse 触发 400。
                let step_messages = if tool_uses.is_empty() {
                    vec![assistant_message]
                } else {
                    let unmatched_results: Vec<ContentBlock> = tool_uses
                        .iter()
                        .map(|tool_use| ContentBlock::ToolResult {
                            tool_use_id: tool_use.id.clone(),
                            content: vec![ToolResultContent::Text(format!(
                                "工具调用因模型停止原因 {:?} 未执行",
                                response.stop_reason
                            ))],
                            is_error: true,
                        })
                        .collect();
                    let tool_message = Message {
                        role: Role::Tool,
                        content: unmatched_results,
                    };
                    vec![assistant_message, tool_message]
                };
                let batch = make_stored_batch(&session_id, &mut next_seq, &step_messages);
                match self.storage.append_messages(&session_id, &batch).await {
                    Ok(()) => {}
                    Err(CoreError::Cancelled) => {
                        return finish_cancelled(
                            &self.hooks,
                            &mut event_sink,
                            session_id,
                            turn_messages,
                            steps_completed,
                            total_usage,
                        )
                        .await;
                    }
                    Err(err) => {
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                }
                history.extend(step_messages.iter().cloned());
                turn_messages.extend(step_messages);
                steps_completed = steps_completed.saturating_add(1);

                let step_finished = match self.commit_step_trace(&scope, &step).await {
                    Ok(event) => event,
                    Err(CoreError::Cancelled) => {
                        return finish_cancelled(
                            &self.hooks,
                            &mut event_sink,
                            session_id,
                            turn_messages,
                            steps_completed,
                            total_usage,
                        )
                        .await;
                    }
                    Err(err) => {
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                };
                emit_event(&self.hooks, &mut event_sink, step_finished).await;
                emit_event(
                    &self.hooks,
                    &mut event_sink,
                    AgentEvent::RunFinished {
                        session_id: session_id.clone(),
                        outcome: RunOutcome::Completed,
                        usage: total_usage,
                    },
                )
                .await;
                return Ok(RunResult {
                    session_id,
                    outcome: RunOutcome::Completed,
                    messages: turn_messages,
                    steps_completed,
                    usage: total_usage,
                });
            }

            // 串行执行本步全部工具调用，在步末一次性原子落盘 [Assistant(ToolUse×N), Tool(ToolResult×N)]。
            let mut tool_result_blocks: Vec<ContentBlock> = Vec::with_capacity(tool_uses.len());
            let mut cancelled_in_tools = false;

            for tool_use in &tool_uses {
                if cancel.is_cancelled() {
                    cancelled_in_tools = true;
                    break;
                }

                let call = ToolCallContext {
                    session_id: session_id.clone(),
                    step_index,
                    tool_use_id: tool_use.id.clone(),
                    tool_name: tool_use.name.clone(),
                    arguments: tool_use.input.clone(),
                };

                emit_event(
                    &self.hooks,
                    &mut event_sink,
                    AgentEvent::ToolCallStarted {
                        session_id: session_id.clone(),
                        step_index,
                        tool_use_id: call.tool_use_id.clone(),
                        tool_name: call.tool_name.clone(),
                        arguments: call.arguments.clone(),
                    },
                )
                .await;

                let Some(tool) = self
                    .tools
                    .iter()
                    .find(|candidate| candidate.definition().name == call.tool_name)
                else {
                    let output = ToolOutput {
                        content: vec![ToolResultContent::Text(format!(
                            "未注册的工具: {}",
                            call.tool_name
                        ))],
                        is_error: true,
                    };
                    emit_event(
                        &self.hooks,
                        &mut event_sink,
                        AgentEvent::ToolCallFinished {
                            session_id: session_id.clone(),
                            step_index,
                            tool_use_id: call.tool_use_id.clone(),
                            tool_name: call.tool_name.clone(),
                            output: output.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    step.record_tool(&call, output.clone(), 0);
                    tool_result_blocks.push(tool_result_block(call.tool_use_id, output));
                    continue;
                };

                let hook_decision = match evaluate_before_tool(&self.hooks, &call, &cancel).await {
                    Ok(decision) => decision,
                    Err(CoreError::Cancelled) => {
                        step.record_cancelled_tool(&call, cancelled_tool_output(), 0);
                        cancelled_in_tools = true;
                        break;
                    }
                    Err(err) => {
                        step.record_tool(&call, error_tool_output(&err), 0);
                        self.persist_partial_on_error(
                            &session_id,
                            &mut next_seq,
                            &assistant_message,
                            &tool_uses,
                            &mut tool_result_blocks,
                            &err,
                        )
                        .await;
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                };

                let should_execute = match hook_decision {
                    ToolHookDecision::Allow => true,
                    ToolHookDecision::Deny { reason } => {
                        let output = ToolOutput {
                            content: vec![ToolResultContent::Text(reason)],
                            is_error: true,
                        };
                        emit_event(
                            &self.hooks,
                            &mut event_sink,
                            AgentEvent::ToolCallFinished {
                                session_id: session_id.clone(),
                                step_index,
                                tool_use_id: call.tool_use_id.clone(),
                                tool_name: call.tool_name.clone(),
                                output: output.clone(),
                                duration_ms: 0,
                            },
                        )
                        .await;
                        step.record_tool(&call, output.clone(), 0);
                        tool_result_blocks
                            .push(tool_result_block(call.tool_use_id.clone(), output));
                        false
                    }
                    ToolHookDecision::RequireApproval { reason, risk_level } => {
                        if let Some(handler) = &self.approval {
                            let approval_req = ApprovalRequest {
                                session_id: session_id.clone(),
                                step_index,
                                tool_use_id: call.tool_use_id.clone(),
                                tool_name: call.tool_name.clone(),
                                arguments: call.arguments.clone(),
                                reason,
                                risk_level,
                            };
                            // 先向审批处理器注册等待 Future，再广播 ApprovalRequested，
                            // 确保监听该事件后同步或跨线程立即调用 resolve() 时槽位已就绪。
                            let approval_fut =
                                handler.request_approval(approval_req.clone(), cancel.clone());
                            emit_event(
                                &self.hooks,
                                &mut event_sink,
                                AgentEvent::ApprovalRequested {
                                    request: approval_req,
                                },
                            )
                            .await;

                            // 人工审批挂起时间不计入步耗时（ADR-0011 第 1 节）。
                            let wait_started = Instant::now();
                            let decision = race_cancel(&cancel, approval_fut).await;
                            step.exclude_wait(wait_started.elapsed());
                            match decision {
                                Ok(ApprovalDecision::Approve) => {
                                    emit_event(
                                        &self.hooks,
                                        &mut event_sink,
                                        AgentEvent::ApprovalResolved {
                                            session_id: session_id.clone(),
                                            step_index,
                                            tool_use_id: call.tool_use_id.clone(),
                                            approved: true,
                                            reason: None,
                                        },
                                    )
                                    .await;
                                    true
                                }
                                Ok(ApprovalDecision::Deny { reason }) => {
                                    emit_event(
                                        &self.hooks,
                                        &mut event_sink,
                                        AgentEvent::ApprovalResolved {
                                            session_id: session_id.clone(),
                                            step_index,
                                            tool_use_id: call.tool_use_id.clone(),
                                            approved: false,
                                            reason: Some(reason.clone()),
                                        },
                                    )
                                    .await;
                                    let output = ToolOutput {
                                        content: vec![ToolResultContent::Text(reason)],
                                        is_error: true,
                                    };
                                    emit_event(
                                        &self.hooks,
                                        &mut event_sink,
                                        AgentEvent::ToolCallFinished {
                                            session_id: session_id.clone(),
                                            step_index,
                                            tool_use_id: call.tool_use_id.clone(),
                                            tool_name: call.tool_name.clone(),
                                            output: output.clone(),
                                            duration_ms: 0,
                                        },
                                    )
                                    .await;
                                    step.record_tool(&call, output.clone(), 0);
                                    tool_result_blocks
                                        .push(tool_result_block(call.tool_use_id.clone(), output));
                                    false
                                }
                                Err(CoreError::Cancelled) => {
                                    step.record_cancelled_tool(&call, cancelled_tool_output(), 0);
                                    cancelled_in_tools = true;
                                    break;
                                }
                                Err(err) => {
                                    step.record_tool(&call, error_tool_output(&err), 0);
                                    self.persist_partial_on_error(
                                        &session_id,
                                        &mut next_seq,
                                        &assistant_message,
                                        &tool_uses,
                                        &mut tool_result_blocks,
                                        &err,
                                    )
                                    .await;
                                    self.record_aborted_step(&scope, &step, Some(&err)).await;
                                    return finish_failed(
                                        &self.hooks,
                                        &mut event_sink,
                                        &session_id,
                                        total_usage,
                                        err,
                                    )
                                    .await;
                                }
                            }
                        } else {
                            // 未配置审批处理器时严格失败关闭，避免静默放行高风险工具。
                            let output = ToolOutput {
                                content: vec![ToolResultContent::Text(format!(
                                    "工具 `{}` 需要审批但未配置审批处理器: {reason}",
                                    call.tool_name
                                ))],
                                is_error: true,
                            };
                            emit_event(
                                &self.hooks,
                                &mut event_sink,
                                AgentEvent::ToolCallFinished {
                                    session_id: session_id.clone(),
                                    step_index,
                                    tool_use_id: call.tool_use_id.clone(),
                                    tool_name: call.tool_name.clone(),
                                    output: output.clone(),
                                    duration_ms: 0,
                                },
                            )
                            .await;
                            step.record_tool(&call, output.clone(), 0);
                            tool_result_blocks
                                .push(tool_result_block(call.tool_use_id.clone(), output));
                            false
                        }
                    }
                };

                if !should_execute {
                    continue;
                }

                let exec_started = Instant::now();
                let queue = Arc::new(Mutex::new(ProgressQueue::default()));
                let mut drive = ToolDrive::new(
                    &cancel,
                    Arc::clone(&queue),
                    tool.execute(
                        call.clone(),
                        cancel.clone(),
                        ToolProgress::from_queue(Arc::clone(&queue)),
                    ),
                );
                let driven = 'drive: loop {
                    match std::future::poll_fn(|cx| drive.poll_step(cx)).await {
                        DriveStep::Deltas(batch) => {
                            for delta in batch {
                                // 每条增量发出前复查取消，批量中途取消即停发（ADR-0015 第 2 节）。
                                if cancel.is_cancelled() {
                                    break 'drive drive.abort();
                                }
                                emit_event(
                                    &self.hooks,
                                    &mut event_sink,
                                    AgentEvent::ToolOutputDelta {
                                        session_id: session_id.clone(),
                                        step_index,
                                        tool_use_id: call.tool_use_id.clone(),
                                        channel: delta.channel,
                                        text: delta.text,
                                    },
                                )
                                .await;
                            }
                        }
                        DriveStep::Finished(result) => break DriveOutcome::Finished(result),
                        DriveStep::Cancelled => break drive.abort(),
                    }
                };
                let exec_ms = duration_to_ms(drive.exec_elapsed(exec_started));
                drop(drive);
                let executed = match driven {
                    DriveOutcome::Finished(result) => result,
                    DriveOutcome::Cancelled(None | Some(Err(CoreError::Cancelled))) => {
                        step.record_cancelled_tool(&call, cancelled_tool_output(), exec_ms);
                        cancelled_in_tools = true;
                        break;
                    }
                    DriveOutcome::Cancelled(Some(saved)) => {
                        // 工具已返回、排空阶段被取消：保留真实结果，避免已产生副作用的命令被记成“已取消”。
                        let output = match saved {
                            Ok(output) => output,
                            Err(err) => error_tool_output(&err),
                        };
                        step.record_cancelled_tool(&call, output.clone(), exec_ms);
                        tool_result_blocks.push(tool_result_block(call.tool_use_id, output));
                        cancelled_in_tools = true;
                        break;
                    }
                };
                let mut output = match executed {
                    Ok(output) => output,
                    Err(CoreError::Cancelled) => {
                        step.record_cancelled_tool(&call, cancelled_tool_output(), exec_ms);
                        cancelled_in_tools = true;
                        break;
                    }
                    Err(err) => {
                        step.record_tool(&call, error_tool_output(&err), exec_ms);
                        self.persist_partial_on_error(
                            &session_id,
                            &mut next_seq,
                            &assistant_message,
                            &tool_uses,
                            &mut tool_result_blocks,
                            &err,
                        )
                        .await;
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                };

                let mut after_err: Option<CoreError> = None;
                for hook in &self.hooks {
                    if let Err(err) =
                        race_cancel(&cancel, hook.after_tool(&call, &mut output)).await
                    {
                        after_err = Some(err);
                        break;
                    }
                }
                match after_err {
                    None => {
                        emit_event(
                            &self.hooks,
                            &mut event_sink,
                            AgentEvent::ToolCallFinished {
                                session_id: session_id.clone(),
                                step_index,
                                tool_use_id: call.tool_use_id.clone(),
                                tool_name: call.tool_name.clone(),
                                output: output.clone(),
                                duration_ms: exec_ms,
                            },
                        )
                        .await;
                        step.record_tool(&call, output.clone(), exec_ms);
                        tool_result_blocks.push(tool_result_block(call.tool_use_id, output));
                    }
                    Some(CoreError::Cancelled) => {
                        // 工具本身已执行完毕，保留其真实输出后再走取消收尾，绝不丢弃已产生的副作用记录。
                        // 该路径不发 ToolCallFinished，实时侧按取消收口；Trace 记 Cancelled 保持历史与实时一致。
                        step.record_cancelled_tool(&call, output.clone(), exec_ms);
                        tool_result_blocks.push(tool_result_block(call.tool_use_id, output));
                        cancelled_in_tools = true;
                        break;
                    }
                    Some(err) => {
                        step.record_tool(&call, output.clone(), exec_ms);
                        tool_result_blocks.push(tool_result_block(call.tool_use_id, output));
                        self.persist_partial_on_error(
                            &session_id,
                            &mut next_seq,
                            &assistant_message,
                            &tool_uses,
                            &mut tool_result_blocks,
                            &err,
                        )
                        .await;
                        self.record_aborted_step(&scope, &step, Some(&err)).await;
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                }
            }

            if cancelled_in_tools || cancel.is_cancelled() {
                for remaining in &tool_uses[tool_result_blocks.len()..] {
                    tool_result_blocks.push(ContentBlock::ToolResult {
                        tool_use_id: remaining.id.clone(),
                        content: vec![ToolResultContent::Text(TOOL_CANCELLED_TEXT.into())],
                        is_error: true,
                    });
                }
                let tool_message = Message {
                    role: Role::Tool,
                    content: tool_result_blocks,
                };
                let step_pair = [assistant_message.clone(), tool_message.clone()];
                let batch = make_stored_batch(&session_id, &mut next_seq, &step_pair);
                // 取消已生效，此处必须直接完成配对原子落盘，绝不能再套 race_cancel；
                // 若存储自身返回 Cancelled，则直接终止且不把未落盘消息混入 turn_messages。
                match self.storage.append_messages(&session_id, &batch).await {
                    Ok(()) => {
                        history.push(assistant_message.clone());
                        history.push(tool_message.clone());
                        turn_messages.push(assistant_message);
                        turn_messages.push(tool_message);
                        // 配对消息已落盘才写 Cancelled Trace；尽力单次写入，不改变取消终态。
                        self.record_aborted_step(&scope, &step, None).await;
                    }
                    // 存储自身返回取消时消息未落盘，跳过 Trace 以免产生孤儿记录。
                    Err(CoreError::Cancelled) => {}
                    Err(err) => {
                        return finish_failed(
                            &self.hooks,
                            &mut event_sink,
                            &session_id,
                            total_usage,
                            err,
                        )
                        .await;
                    }
                }
                return finish_cancelled(
                    &self.hooks,
                    &mut event_sink,
                    session_id,
                    turn_messages,
                    steps_completed,
                    total_usage,
                )
                .await;
            }

            let tool_message = Message {
                role: Role::Tool,
                content: tool_result_blocks,
            };
            let step_pair = [assistant_message.clone(), tool_message.clone()];
            let batch = make_stored_batch(&session_id, &mut next_seq, &step_pair);
            match self.storage.append_messages(&session_id, &batch).await {
                Ok(()) => {}
                Err(CoreError::Cancelled) => {
                    return finish_cancelled(
                        &self.hooks,
                        &mut event_sink,
                        session_id,
                        turn_messages,
                        steps_completed,
                        total_usage,
                    )
                    .await;
                }
                Err(err) => {
                    return finish_failed(
                        &self.hooks,
                        &mut event_sink,
                        &session_id,
                        total_usage,
                        err,
                    )
                    .await;
                }
            }
            history.push(assistant_message.clone());
            history.push(tool_message.clone());
            turn_messages.push(assistant_message);
            turn_messages.push(tool_message);
            steps_completed = steps_completed.saturating_add(1);

            let step_finished = match self.commit_step_trace(&scope, &step).await {
                Ok(event) => event,
                Err(CoreError::Cancelled) => {
                    return finish_cancelled(
                        &self.hooks,
                        &mut event_sink,
                        session_id,
                        turn_messages,
                        steps_completed,
                        total_usage,
                    )
                    .await;
                }
                Err(err) => {
                    return finish_failed(
                        &self.hooks,
                        &mut event_sink,
                        &session_id,
                        total_usage,
                        err,
                    )
                    .await;
                }
            };
            emit_event(&self.hooks, &mut event_sink, step_finished).await;
        }

        emit_event(
            &self.hooks,
            &mut event_sink,
            AgentEvent::RunFinished {
                session_id: session_id.clone(),
                outcome: RunOutcome::MaxStepsExceeded,
                usage: total_usage,
            },
        )
        .await;
        Ok(RunResult {
            session_id,
            outcome: RunOutcome::MaxStepsExceeded,
            messages: turn_messages,
            steps_completed,
            usage: total_usage,
        })
    }

    /// 正常步末：在配对消息落盘成功后写入 `Completed` Trace，并返回携带同一份
    /// 耗时、用量与停止原因的 `StepFinished` 事件。Trace 写入失败直接上抛，禁止兜底重试。
    async fn commit_step_trace(
        &self,
        scope: &TraceScope,
        step: &StepTrace,
    ) -> Result<AgentEvent, CoreError> {
        let entry = step.to_entry(scope, TraceStepStatus::Completed, None);
        self.storage
            .append_traces(&scope.session_id, std::slice::from_ref(&entry))
            .await?;
        Ok(AgentEvent::StepFinished {
            session_id: scope.session_id.clone(),
            step_index: entry.step_index,
            duration_ms: entry.duration_ms,
            first_token_ms: entry.first_token_ms,
            model_duration_ms: entry.model_duration_ms,
            usage: entry.usage,
            stop_reason: entry.stop_reason,
            model: entry.model,
        })
    }

    /// 已入步的取消（`error == None`）或报错路径：构造部分 Trace 并单次尽力写入。
    /// 原始取消/错误优先，写入失败被忽略，绝不重入写入或覆盖原始 `CoreError`。
    async fn record_aborted_step(
        &self,
        scope: &TraceScope,
        step: &StepTrace,
        error: Option<&CoreError>,
    ) {
        let (status, message) = match error {
            Some(err) => (TraceStepStatus::Failed, Some(err.to_string())),
            None => (TraceStepStatus::Cancelled, None),
        };
        let entry = step.to_entry(scope, status, message);
        let _ = self
            .storage
            .append_traces(&scope.session_id, std::slice::from_ref(&entry))
            .await;
    }

    /// 当某步前序工具已成功执行、但后续工具遇到非取消宿主错误时，尽力将配对完整的
    /// `[Assistant(ToolUse×N), Tool(ToolResult×N)]` 原子写入存储，避免丢失已执行记录或留下孤立 `ToolUse`。
    async fn persist_partial_on_error(
        &self,
        session_id: &str,
        next_seq: &mut u64,
        assistant_message: &Message,
        tool_uses: &[ToolUseSpec],
        tool_result_blocks: &mut Vec<ContentBlock>,
        err: &CoreError,
    ) {
        if tool_result_blocks.is_empty() {
            return;
        }
        for remaining in &tool_uses[tool_result_blocks.len()..] {
            tool_result_blocks.push(ContentBlock::ToolResult {
                tool_use_id: remaining.id.clone(),
                content: vec![ToolResultContent::Text(err.to_string())],
                is_error: true,
            });
        }
        let tool_message = Message {
            role: Role::Tool,
            content: std::mem::take(tool_result_blocks),
        };
        let step_pair = [assistant_message.clone(), tool_message];
        let batch = make_stored_batch(session_id, next_seq, &step_pair);
        // 原始业务错误优先级更高，此处尽力保存配对历史，不覆盖原始错误返回。
        let _ = self.storage.append_messages(session_id, &batch).await;
    }
}

struct ToolUseSpec {
    id: String,
    name: String,
    input: Value,
}

const TOOL_CANCELLED_TEXT: &str = "工具调用因取消而中止";

/// 进程级单调计数，保证同一进程内缺省 `run_id` 在空入参重试等场景下不发生 Trace 主键冲突。
static RUN_ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// 进程首次生成缺省 `run_id` 时固定的前缀。计数每次进程启动都从 0 开始，
/// 只靠计数会与上一个进程为同一会话、同一 `turn_seq` 写下的 `traces.id` 全局主键冲突。
static RUN_ID_NONCE: OnceLock<String> = OnceLock::new();

fn run_id_nonce() -> &'static str {
    RUN_ID_NONCE.get_or_init(|| process_nonce(now_unix_ms(), std::process::id()))
}

/// 启动毫秒时间戳与进程号的十六进制拼接；同一毫秒内复用同一 pid 的两次启动才可能重复。
fn process_nonce(start_ms: i64, pid: u32) -> String {
    format!("{start_ms:x}{pid:08x}")
}

fn default_run_id(session_id: &str, turn_seq: u64, nonce: &str, seq: u64) -> String {
    format!("{session_id}:run:{turn_seq}:{nonce}-{seq}")
}

/// 同一轮内所有 Trace 共享的关联键。
struct TraceScope {
    session_id: String,
    run_id: String,
    turn_seq: u64,
}

/// 单步的计时与观测累积器；耗时扣除人工审批挂起时间。
struct StepTrace {
    step_index: u32,
    started: Instant,
    excluded_wait: Duration,
    model_started: Option<Instant>,
    first_token_ms: Option<u64>,
    model_duration_ms: Option<u64>,
    model: Option<String>,
    stop_reason: Option<StopReason>,
    usage: TokenUsage,
    tool_calls: Vec<TraceToolRecord>,
}

impl StepTrace {
    fn new(step_index: u32, model: String) -> Self {
        Self {
            step_index,
            started: Instant::now(),
            excluded_wait: Duration::ZERO,
            model_started: None,
            first_token_ms: None,
            model_duration_ms: None,
            model: Some(model),
            stop_reason: None,
            usage: TokenUsage::default(),
            tool_calls: Vec::new(),
        }
    }

    fn boundary(step_index: u32) -> Self {
        Self {
            model: None,
            ..Self::new(step_index, String::new())
        }
    }

    fn observe_model(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.model = Some(model.to_owned());
        }
    }

    fn begin_model_call(&mut self) {
        self.model_started = Some(Instant::now());
    }

    /// 消费已通过 `ResponseAccumulator::push` 校验的流式事件：同步刷新上游实际模型并记录首个内容块 TTFT。
    fn observe_stream_event(&mut self, event: &ModelStreamEvent) {
        if let ModelStreamEvent::MessageStart {
            model: Some(model), ..
        } = event
        {
            self.observe_model(model);
        }
        if self.first_token_ms.is_none()
            && is_first_token_event(event)
            && let Some(started) = self.model_started
        {
            self.first_token_ms = Some(duration_to_ms(started.elapsed()));
        }
    }

    /// 冻结模型阶段耗时（正常完成或模型阶段取消/报错），并保证 `model_duration_ms >= first_token_ms`。
    fn finish_model_call(&mut self) -> u64 {
        if let Some(existing) = self.model_duration_ms {
            return existing;
        }
        let Some(started) = self.model_started.take() else {
            return 0;
        };
        let elapsed = duration_to_ms(started.elapsed()).max(self.first_token_ms.unwrap_or(0));
        self.model_duration_ms = Some(elapsed);
        elapsed
    }

    fn observe_response(&mut self, response: &ModelResponse) {
        if let Some(model) = &response.model {
            self.observe_model(model);
        }
        self.stop_reason = Some(response.stop_reason.clone());
        self.usage = response.usage;
    }

    fn exclude_wait(&mut self, wait: Duration) {
        self.excluded_wait = self.excluded_wait.saturating_add(wait);
    }

    fn record_tool(&mut self, call: &ToolCallContext, output: ToolOutput, duration_ms: u64) {
        let status = if output.is_error {
            TraceToolStatus::Error
        } else {
            TraceToolStatus::Completed
        };
        self.push_tool(call, output, duration_ms, status);
    }

    /// 被用户停止打断的工具：状态固定 `Cancelled`，与出参 `is_error` 无关（ADR-0011 第 1 节）。
    fn record_cancelled_tool(
        &mut self,
        call: &ToolCallContext,
        output: ToolOutput,
        duration_ms: u64,
    ) {
        self.push_tool(call, output, duration_ms, TraceToolStatus::Cancelled);
    }

    fn push_tool(
        &mut self,
        call: &ToolCallContext,
        output: ToolOutput,
        duration_ms: u64,
        status: TraceToolStatus,
    ) {
        self.tool_calls.push(TraceToolRecord {
            tool_use_id: call.tool_use_id.clone(),
            tool_name: call.tool_name.clone(),
            arguments: call.arguments.clone(),
            output,
            duration_ms,
            status,
        });
    }

    fn to_entry(
        &self,
        scope: &TraceScope,
        status: TraceStepStatus,
        error: Option<String>,
    ) -> TraceEntry {
        let duration_ms = duration_to_ms(self.started.elapsed().saturating_sub(self.excluded_wait))
            .max(self.model_duration_ms.unwrap_or(0));
        TraceEntry {
            id: format!("{}:step:{}", scope.run_id, self.step_index),
            session_id: scope.session_id.clone(),
            run_id: scope.run_id.clone(),
            turn_seq: scope.turn_seq,
            step_index: self.step_index,
            status,
            error,
            model: self.model.clone(),
            duration_ms,
            first_token_ms: self.first_token_ms,
            model_duration_ms: self.model_duration_ms,
            stop_reason: self.stop_reason.clone(),
            usage: self.usage,
            tool_calls: self.tool_calls.clone(),
            created_at_ms: now_unix_ms(),
        }
    }
}

/// 判定某条流式事件是否构成“首个实际模型输出内容”（ADR-0018 第 1 节）：
/// 仅非空 `Text`/`Thinking`/`ToolInputJson` 增量，或 `ToolUse`/`RedactedThinking` 块开启触发 TTFT；
/// `MessageStart`、空 `BlockStart(Text | Thinking)`、空增量与 `ThinkingOpaque` 不触发。
fn is_first_token_event(event: &ModelStreamEvent) -> bool {
    match event {
        ModelStreamEvent::BlockDelta {
            delta:
                StreamBlockDelta::Text(text)
                | StreamBlockDelta::Thinking(text)
                | StreamBlockDelta::ToolInputJson(text),
            ..
        } => !text.is_empty(),
        ModelStreamEvent::BlockStart {
            kind: StreamBlockKind::ToolUse { .. } | StreamBlockKind::RedactedThinking { .. },
            ..
        } => true,
        _ => false,
    }
}

/// 毫秒耗时饱和钳位到 `i64::MAX`，与 SQLite `INTEGER` 列取值范围一致。
fn duration_to_ms(duration: Duration) -> u64 {
    let max = u128::from(i64::MAX.unsigned_abs());
    u64::try_from(duration.as_millis().min(max)).unwrap_or(u64::MAX)
}

fn last_user_seq(messages: &[StoredMessage]) -> Option<u64> {
    messages
        .iter()
        .rev()
        .find(|stored| stored.message.role == Role::User)
        .map(|stored| stored.seq)
}

fn resolve_run_id(requested: Option<&str>, session_id: &str, turn_seq: u64) -> String {
    match requested.map(str::trim) {
        Some(run_id) if !run_id.is_empty() => run_id.to_owned(),
        _ => {
            let seq = RUN_ID_SEQ.fetch_add(1, Ordering::Relaxed);
            default_run_id(session_id, turn_seq, run_id_nonce(), seq)
        }
    }
}

fn cancelled_tool_output() -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(TOOL_CANCELLED_TEXT.into())],
        is_error: true,
    }
}

fn error_tool_output(err: &CoreError) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(err.to_string())],
        is_error: true,
    }
}

fn extract_tool_uses(blocks: &[ContentBlock]) -> Vec<ToolUseSpec> {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => Some(ToolUseSpec {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn tool_result_block(tool_use_id: String, output: ToolOutput) -> ContentBlock {
    ContentBlock::ToolResult {
        tool_use_id,
        content: output.content,
        is_error: output.is_error,
    }
}

fn validate_turn_request(request: &TurnRequest) -> Result<(), CoreError> {
    if request.session_id.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "session_id 不能为空".into(),
        });
    }
    if request.model.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "model 不能为空".into(),
        });
    }
    Ok(())
}

/// 汇聚多 Hook 的 `before_tool` 裁决，严格遵守 `Deny > RequireApproval（取高风险） > Allow`。
async fn evaluate_before_tool(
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

async fn emit_event<F>(hooks: &[Arc<dyn Hook>], event_sink: &mut F, event: AgentEvent)
where
    F: FnMut(&AgentEvent),
{
    for hook in hooks {
        hook.on_event(&event).await;
    }
    event_sink(&event);
}

async fn finish_cancelled<F>(
    hooks: &[Arc<dyn Hook>],
    event_sink: &mut F,
    session_id: String,
    messages: Vec<Message>,
    steps_completed: u32,
    usage: TokenUsage,
) -> Result<RunResult, CoreError>
where
    F: FnMut(&AgentEvent),
{
    emit_event(
        hooks,
        event_sink,
        AgentEvent::RunFinished {
            session_id: session_id.clone(),
            outcome: RunOutcome::Cancelled,
            usage,
        },
    )
    .await;
    Ok(RunResult {
        session_id,
        outcome: RunOutcome::Cancelled,
        messages,
        steps_completed,
        usage,
    })
}

async fn finish_failed<F>(
    hooks: &[Arc<dyn Hook>],
    event_sink: &mut F,
    session_id: &str,
    usage: TokenUsage,
    err: CoreError,
) -> Result<RunResult, CoreError>
where
    F: FnMut(&AgentEvent),
{
    emit_event(
        hooks,
        event_sink,
        AgentEvent::RunFinished {
            session_id: session_id.to_owned(),
            outcome: RunOutcome::Failed {
                error: err.to_string(),
            },
            usage,
        },
    )
    .await;
    Err(err)
}

fn add_token_usage(lhs: TokenUsage, rhs: TokenUsage) -> TokenUsage {
    TokenUsage {
        input_tokens: lhs.input_tokens.saturating_add(rhs.input_tokens),
        output_tokens: lhs.output_tokens.saturating_add(rhs.output_tokens),
        cache_read_tokens: add_opt_u64(lhs.cache_read_tokens, rhs.cache_read_tokens),
        cache_creation_tokens: add_opt_u64(lhs.cache_creation_tokens, rhs.cache_creation_tokens),
        reasoning_tokens: add_opt_u64(lhs.reasoning_tokens, rhs.reasoning_tokens),
        total_tokens: add_opt_u64(lhs.total_tokens, rhs.total_tokens),
    }
}

fn add_opt_u64(lhs: Option<u64>, rhs: Option<u64>) -> Option<u64> {
    match (lhs, rhs) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn make_stored_batch(
    session_id: &str,
    next_seq: &mut u64,
    messages: &[Message],
) -> Vec<StoredMessage> {
    let created_at_ms = now_unix_ms();
    messages
        .iter()
        .map(|message| {
            let seq = *next_seq;
            *next_seq = next_seq.saturating_add(1);
            StoredMessage {
                id: format!("{session_id}:msg:{seq}"),
                session_id: session_id.to_owned(),
                seq,
                message: message.clone(),
                created_at_ms,
            }
        })
        .collect()
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// 在零 `unsafe` 前提下将任意 `Unpin` 异步操作与 `CancelToken` 竞速，
/// 防止未自行轮询取消信号的流、工具或审批回调阻塞循环退出。
fn race_cancel<F, T>(cancel: &CancelToken, inner: F) -> RaceCancel<F>
where
    F: Future<Output = Result<T, CoreError>> + Unpin,
{
    RaceCancel {
        cancel: cancel.cancelled(),
        inner,
    }
}

struct RaceCancel<F> {
    cancel: CancelFuture,
    inner: F,
}

impl<F, T> Future for RaceCancel<F>
where
    F: Future<Output = Result<T, CoreError>> + Unpin,
{
    type Output = Result<T, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if Pin::new(&mut this.cancel).poll(cx).is_ready() {
            return Poll::Ready(Err(CoreError::Cancelled));
        }
        Pin::new(&mut this.inner).poll(cx)
    }
}

/// 驱动组合子单次推进的结果。
enum DriveStep {
    /// 队列中取出的一批增量，由外层逐条发出后再继续推进。
    Deltas(Vec<ToolOutputDelta>),
    /// 工具已返回且队列已排空。
    Finished(Result<ToolOutput, CoreError>),
    /// 推进时发现取消。
    Cancelled,
}

/// 一次工具调用的最终走向。
enum DriveOutcome {
    Finished(Result<ToolOutput, CoreError>),
    /// 被取消；`Some` 表示工具已返回、在排空阶段被取消时保存的结果。
    Cancelled(Option<Result<ToolOutput, CoreError>>),
}

/// 把工具 Future 与进度队列放在同一个手写 `poll` 里推进（ADR-0015 第 2 节）。
///
/// 工具 Future 在组合子内部持有、不随每轮重建；返回后结果保存在 `result` 里，此后只排空队列。
struct ToolDrive<F> {
    cancel: CancelFuture,
    queue: Arc<Mutex<ProgressQueue>>,
    tool: Option<F>,
    result: Option<Result<ToolOutput, CoreError>>,
    returned_at: Option<Instant>,
}

impl<F> ToolDrive<F>
where
    F: Future<Output = Result<ToolOutput, CoreError>> + Unpin,
{
    fn new(cancel: &CancelToken, queue: Arc<Mutex<ProgressQueue>>, tool: F) -> Self {
        Self {
            cancel: cancel.cancelled(),
            queue,
            tool: Some(tool),
            result: None,
            returned_at: None,
        }
    }

    fn poll_step(&mut self, cx: &mut TaskContext<'_>) -> Poll<DriveStep> {
        if Pin::new(&mut self.cancel).poll(cx).is_ready() {
            return Poll::Ready(DriveStep::Cancelled);
        }
        if let Some(tool) = self.tool.as_mut()
            && let Poll::Ready(result) = Pin::new(tool).poll(cx)
        {
            self.tool = None;
            self.result = Some(result);
            self.returned_at = Some(Instant::now());
            lock_queue(&self.queue).close();
        }
        let batch = lock_queue(&self.queue).take_or_register(cx.waker());
        if !batch.is_empty() {
            return Poll::Ready(DriveStep::Deltas(batch));
        }
        match self.result.take() {
            Some(result) => Poll::Ready(DriveStep::Finished(result)),
            None => Poll::Pending,
        }
    }

    /// 取消：丢弃工具 Future（保留其 `Drop` 清理语义）与未发出的增量，返回已保存的结果。
    fn abort(&mut self) -> DriveOutcome {
        self.tool = None;
        lock_queue(&self.queue).close_and_clear();
        DriveOutcome::Cancelled(self.result.take())
    }

    /// 工具执行耗时：已返回时截止到返回时刻，不含排空阶段的 Hook 耗时。
    fn exec_elapsed(&self, started: Instant) -> Duration {
        self.returned_at.map_or_else(
            || started.elapsed(),
            |at| at.saturating_duration_since(started),
        )
    }
}

impl<F> Drop for ToolDrive<F> {
    fn drop(&mut self) {
        // 句柄可能被工具保存到返回之后，关闭队列使后续 `emit` 成为空操作。
        lock_queue(&self.queue).close_and_clear();
    }
}

struct NextStreamEvent<'a> {
    stream: &'a mut ModelStream,
}

impl Future for NextStreamEvent<'_> {
    type Output = Result<Option<ModelStreamEvent>, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        match this.stream.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => Poll::Ready(Ok(Some(event))),
            Poll::Ready(Some(Err(err))) => Poll::Ready(Err(err)),
            Poll::Ready(None) => Poll::Ready(Ok(None)),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{default_run_id, process_nonce, resolve_run_id, run_id_nonce};

    // 进程内计数在每次启动都归零：两次启动的首个缺省 run_id 必须因进程前缀不同而不同。
    #[test]
    fn default_run_ids_differ_across_process_starts_even_when_counter_resets() {
        let first_start = default_run_id("s", 5, &process_nonce(1_733_200_000_000, 4242), 0);
        let restarted_same_pid = default_run_id("s", 5, &process_nonce(1_733_200_000_001, 4242), 0);
        let restarted_same_ms = default_run_id("s", 5, &process_nonce(1_733_200_000_000, 4243), 0);
        assert_ne!(first_start, restarted_same_pid);
        assert_ne!(first_start, restarted_same_ms);
        assert!(first_start.starts_with("s:run:5:"));
    }

    #[test]
    fn resolved_default_run_id_carries_process_nonce_and_explicit_ids_win() {
        let resolved = resolve_run_id(None, "s", 7);
        assert!(
            resolved.starts_with(&format!("s:run:7:{}-", run_id_nonce())),
            "{resolved}"
        );
        assert_ne!(resolved, resolve_run_id(Some("  "), "s", 7));
        assert_eq!(resolve_run_id(Some(" host-run "), "s", 7), "host-run");
    }
}
