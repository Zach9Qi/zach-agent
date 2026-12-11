//! 单轮对话发起、运行前校验与工作区工具装配、后台 ReAct 执行循环及取消。

use std::num::NonZeroU32;
use std::sync::Arc;

use agent_core::{
    AgentEvent, AgentRuntime, CancelSource, ContentBlock, FileSnapshotRecorder, Hook,
    LastStepUsage, Message, ReasoningConfig, ReasoningEffort, Role, RunOutcome, SessionRecord,
    TokenUsage, Tool, TurnRequest, now_unix_ms,
};
use approval_policy::ApprovalPolicyEngine;
use tool_terminal::{ApprovedOmittedCwdStore, ResolvedShell, ShellKind};

use crate::approval::{
    SessionApprovalHook, WorkspaceRuntimeServices,
    build_workspace_tools_and_engine_with_runtime_services,
};
use crate::dto::{
    CancelRunAck, CancelRunInput, ChatStreamEvent, IpcError, IpcErrorCode, RunFinishedOutcomeDto,
    SendMessageInput, StartRunAck, TerminalShellPreferenceDto, TokenUsageDto, ToolOutputChannelDto,
    redact_sensitive_text, to_ipc_error,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::context_support::{
    ActiveModelSnapshot, resolve_active_profile_and_model_from_store, resolve_initial_last_usage,
    resolve_window_and_anthropic_output,
};
use super::progress::LiveModelProgressTracker;
use super::registry::{RunApprovalContext, RunTerminalGuard, SlotAcquireGuard, StreamEmitter};
use super::session_ops::derive_session_title;
use super::snapshot_hook::TurnFileSnapshotHook;
use super::{ChatRuntime, StreamSink, finish_tool_output_redactor, new_tool_output_line_redactor};

struct TurnModelSnapshot {
    active: ActiveModelSnapshot,
    reasoning_effort: Option<ReasoningEffort>,
    max_steps: Option<NonZeroU32>,
    auto_compact_enabled: bool,
    auto_compact_threshold_percent: u8,
}

struct ValidatedRunPrep {
    existing_session_id: Option<String>,
    new_session_workspace: Option<String>,
    terminal_shell: Option<TerminalShellPreferenceDto>,
    model: TurnModelSnapshot,
}

type WorkspaceBundle = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

enum RunSessionTarget<'a> {
    New {
        content: &'a str,
        active_model: &'a str,
        workspace: Option<String>,
    },
    Existing,
}

struct AssembledRunHooks {
    tools: Vec<Arc<dyn Tool>>,
    hooks: Vec<Arc<dyn Hook>>,
    progress_tracker: LiveModelProgressTracker,
    snapshot_hook: Option<Arc<TurnFileSnapshotHook>>,
}

impl ChatRuntime {
    /// 同步校验输入、会话存在性与凭据并抢占会话锁，随后在后台启动单轮对话并立即返回确认。
    pub async fn send_message(
        &self,
        input: SendMessageInput,
        sink: Arc<dyn StreamSink>,
    ) -> Result<StartRunAck, IpcError> {
        let (ack, _handle) = self.spawn_message_run(input, sink).await?;
        Ok(ack)
    }

    /// 同 [`Self::send_message`]，同时返回后台任务的 `JoinHandle` 以便生命周期观测与 abort 测试。
    pub async fn spawn_message_run(
        &self,
        input: SendMessageInput,
        sink: Arc<dyn StreamSink>,
    ) -> Result<(StartRunAck, tokio::task::JoinHandle<()>), IpcError> {
        let prep = self.validate_send_inputs_and_profile(&input).await?;

        let (session_id, is_new_session) = match prep.existing_session_id {
            Some(id) => (id, false),
            None => (self.sessions.next_id("sess"), true),
        };
        let run_id = self.sessions.next_id("run");

        let (cancel_source, approval_broker) =
            self.sessions.runs().try_acquire(&session_id, &run_id)?;
        let mut acquire_guard = SlotAcquireGuard::new(self.sessions.runs(), &session_id, &run_id);
        let policy_snapshot = self.config.policy_snapshot();
        // 每轮开始按本轮偏好快照解析一次 shell（ADR-0022 第 5 节）：同一快照注入终端工具、策略语法、审批钩子与审批上下文，
        // 运行中切换偏好或外部安装/卸载只影响下一轮。
        let shell_snapshot = self
            .orchestrator
            .resolve_turn_shell_snapshot(prep.terminal_shell)
            .await?;

        // 在 `Running` 槽位保护下传递本轮模型名给 `resolve_run_workspace_and_session`。
        let session_target = if is_new_session {
            RunSessionTarget::New {
                content: &input.content,
                active_model: &prep.model.active.active_model,
                workspace: prep.new_session_workspace,
            }
        } else {
            RunSessionTarget::Existing
        };
        let snapshot_hook = Arc::new(TurnFileSnapshotHook::new(
            session_id.clone(),
            run_id.clone(),
            Arc::clone(self.sessions.storage()),
        ));
        let approved_omitted_cwds = Arc::new(ApprovedOmittedCwdStore::new());
        let (resolved_workspace, bound_bundle) = self
            .resolve_run_workspace_and_session(
                &session_id,
                session_target,
                &policy_snapshot,
                shell_snapshot.as_ref(),
                Arc::clone(&snapshot_hook),
                Arc::clone(&approved_omitted_cwds),
            )
            .await?;

        let initial_last_usage = if is_new_session {
            None
        } else {
            let storage = self.sessions.storage();
            let traces = storage
                .load_traces(&session_id)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            let compactions = storage
                .load_compactions(&session_id)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            resolve_initial_last_usage(&traces, &prep.model.active.active_model, compactions.last())
        };

        let assembled = self.assemble_run_tools_and_hooks(
            &session_id,
            &run_id,
            resolved_workspace.as_deref(),
            bound_bundle,
            shell_snapshot.as_ref().map(|shell| shell.kind),
            snapshot_hook,
            approved_omitted_cwds,
        );

        let provider = self.orchestrator.build_provider_for_connection(
            &prep.model.active.active_profile.id,
            prep.model.active.active_profile.credential_key(),
            &prep.model.active.active_connection,
            Arc::clone(self.orchestrator.credentials()),
        )?;
        let agent_runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(self.sessions.storage()))
            .with_context(Arc::clone(self.orchestrator.context()))
            .with_tools(assembled.tools)
            .with_hooks(assembled.hooks)
            .with_approval_handler(approval_broker);

        let used_profile_id = prep.model.active.active_profile.id.clone();
        let used_model = prep.model.active.active_model.clone();
        let turn_request = build_turn_request(
            &session_id,
            &run_id,
            prep.model,
            initial_last_usage,
            input.content,
        );

        // 仅在实际发起会话轮次并通过全部前置校验与工具/适配器装配后记录最近使用模型。
        self.record_used_model(&used_profile_id, &used_model).await;

        let emitter = Arc::new(StreamEmitter::new(session_id.clone(), run_id.clone(), sink));
        let guard = RunTerminalGuard::new(
            Arc::clone(self.sessions.runs()),
            session_id.clone(),
            run_id.clone(),
            Arc::clone(&emitter),
        );
        acquire_guard.disarm();
        let join_handle = spawn_background_turn(
            agent_runtime,
            turn_request,
            cancel_source,
            assembled.progress_tracker,
            assembled.snapshot_hook,
            emitter,
            guard,
        );

        Ok((
            StartRunAck {
                session_id,
                run_id,
                workspace_root: resolved_workspace,
            },
            join_handle,
        ))
    }

    /// 幂等取消指定会话的活跃运行。
    pub fn cancel_run(&self, input: CancelRunInput) -> Result<CancelRunAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if let Some(ref run_id) = input.run_id
            && run_id.trim().is_empty()
        {
            return Err(IpcError::invalid_input("runId 不能为空白"));
        }
        let accepted = self
            .sessions
            .runs()
            .cancel(&input.session_id, input.run_id.as_deref());
        Ok(CancelRunAck { accepted })
    }

    async fn validate_send_inputs_and_profile(
        &self,
        input: &SendMessageInput,
    ) -> Result<ValidatedRunPrep, IpcError> {
        if input.content.trim().is_empty() {
            return Err(IpcError::invalid_input("消息内容不能为空"));
        }
        if input.session_id.is_some() && input.workspace_root.is_some() {
            return Err(IpcError::invalid_input(
                "已有会话不能在 send_message 中传入 workspaceRoot，请调用 set_session_workspace",
            ));
        }

        let existing_session_id = match input.session_id.as_ref() {
            Some(raw) => {
                if raw.trim().is_empty() {
                    return Err(IpcError::invalid_input("sessionId 不能为空白"));
                }
                let found = self
                    .sessions
                    .storage()
                    .get_session(raw)
                    .await
                    .map_err(|err| to_ipc_error(&err))?;
                if found.is_none() {
                    return Err(IpcError::invalid_input(format!("会话 `{raw}` 不存在")));
                }
                Some(raw.clone())
            }
            None => None,
        };

        // 新会话附带 workspaceRoot 时，在凭据检查与建会话前即做路径校验，非法路径直接返回 INVALID_WORKSPACE。
        let new_session_workspace = match input.workspace_root.as_deref() {
            Some(raw) => Some(validate_and_canonicalize_workspace_root(raw)?),
            None => None,
        };

        // 仅各读取一次服务商配置与通用偏好快照并复用至凭据校验与运行构建，消除并发修改导致的错配。
        let providers_snapshot = self.config.providers_snapshot();
        let settings_snapshot = self.config.settings_snapshot();
        let active = resolve_active_profile_and_model_from_store(&providers_snapshot)?;

        // 同步查验凭据存在性与凭据存储可用性，缺失或故障时绝不建空会话、不占锁、不发流事件。
        self.ensure_active_credentials_configured(&active.active_profile)
            .await?;

        let reasoning_effort = settings_snapshot
            .reasoning_effort
            .map(ReasoningEffort::from);
        let max_steps = settings_snapshot.max_steps.and_then(NonZeroU32::new);
        let terminal_shell = settings_snapshot.terminal_shell;
        Ok(ValidatedRunPrep {
            existing_session_id,
            new_session_workspace,
            terminal_shell,
            model: TurnModelSnapshot {
                active,
                reasoning_effort,
                max_steps,
                auto_compact_enabled: settings_snapshot.auto_compact_enabled,
                auto_compact_threshold_percent: settings_snapshot.auto_compact_threshold_percent,
            },
        })
    }

    async fn resolve_run_workspace_and_session(
        &self,
        session_id: &str,
        target: RunSessionTarget<'_>,
        policy_snapshot: &PersistentPolicyConfig,
        shell_snapshot: Option<&ResolvedShell>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
        approved_omitted_cwds: Arc<ApprovedOmittedCwdStore>,
    ) -> Result<(Option<String>, Option<WorkspaceBundle>), IpcError> {
        let services = WorkspaceRuntimeServices {
            snapshot_recorder: Some(snapshot_hook as Arc<dyn FileSnapshotRecorder>),
            pty_manager: Some(Arc::clone(self.orchestrator.pty())),
            approved_omitted_cwds: Some(approved_omitted_cwds),
        };
        match target {
            RunSessionTarget::New {
                content,
                active_model,
                workspace: new_session_workspace,
            } => {
                let bundle = match &new_session_workspace {
                    Some(ws) => Some(build_workspace_tools_and_engine_with_runtime_services(
                        ws,
                        policy_snapshot,
                        self.approvals.extra_policy_rules(),
                        self.orchestrator.tools(),
                        shell_snapshot,
                        services,
                    )?),
                    None => None,
                };
                let now = now_unix_ms();
                let record = SessionRecord {
                    id: session_id.to_owned(),
                    title: derive_session_title(content),
                    model: Some(active_model.to_owned()),
                    workspace_root: new_session_workspace.clone(),
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                self.sessions
                    .storage()
                    .create_session(record)
                    .await
                    .map_err(|err| to_ipc_error(&err))?;
                Ok((new_session_workspace, bundle))
            }
            RunSessionTarget::Existing => {
                // 抢占 Running 槽位后二次读库确认会话存在及最终 workspace_root，消除与 delete/set_workspace 的 TOCTOU。
                let Some(session) = self
                    .sessions
                    .storage()
                    .get_session(session_id)
                    .await
                    .map_err(|err| to_ipc_error(&err))?
                else {
                    return Err(IpcError::invalid_input(format!(
                        "会话 `{session_id}` 不存在"
                    )));
                };
                match session.workspace_root {
                    Some(stored_ws) => {
                        let canonical = validate_and_canonicalize_workspace_root(&stored_ws)?;
                        let bundle = build_workspace_tools_and_engine_with_runtime_services(
                            &canonical,
                            policy_snapshot,
                            self.approvals.extra_policy_rules(),
                            self.orchestrator.tools(),
                            shell_snapshot,
                            services,
                        )?;
                        Ok((Some(canonical), Some(bundle)))
                    }
                    None => Ok((None, None)),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_run_tools_and_hooks(
        &self,
        session_id: &str,
        run_id: &str,
        resolved_workspace: Option<&str>,
        bound_bundle: Option<WorkspaceBundle>,
        shell_kind: Option<ShellKind>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
        approved_omitted_cwds: Arc<ApprovedOmittedCwdStore>,
    ) -> AssembledRunHooks {
        let mut run_tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut run_hooks: Vec<Arc<dyn Hook>> = Vec::new();
        let active_snapshot_hook = if let (Some(canonical_ws), Some((all_tools, base_engine))) =
            (resolved_workspace, bound_bundle)
        {
            run_tools.extend(all_tools);
            let approval_hook = Arc::new(
                SessionApprovalHook::new(
                    session_id.to_owned(),
                    canonical_ws.to_owned(),
                    Arc::clone(&base_engine),
                    Arc::clone(self.approvals.session_approvals()),
                    shell_kind,
                )
                .with_pty(Arc::clone(self.orchestrator.pty()))
                .with_approved_omitted_cwds(Arc::clone(&approved_omitted_cwds)),
            );
            run_hooks.push(approval_hook);
            run_hooks.push(Arc::clone(&snapshot_hook) as Arc<dyn Hook>);
            self.sessions.runs().set_running_approval_context(
                session_id,
                run_id,
                RunApprovalContext {
                    canonical_workspace_root: canonical_ws.to_owned(),
                    base_engine,
                    shell_kind,
                    pty: Some(Arc::clone(self.orchestrator.pty())),
                    approved_omitted_cwds: Some(approved_omitted_cwds),
                },
            );
            Some(snapshot_hook)
        } else {
            // 未绑定工作区的纯对话会话不装配内置 file_* / terminal_exec 工具，仅保留测试注入的附加工具。
            run_tools.extend(self.orchestrator.tools().iter().cloned());
            None
        };

        run_hooks.extend(self.orchestrator.hooks().iter().cloned());

        let progress_tracker = LiveModelProgressTracker::new();
        // 固定追加在 run_hooks 末位，确保仅在 context.prepare 与前序 before_model 完成后才启表并捕获改模结果。
        run_hooks.push(progress_tracker.hook());
        AssembledRunHooks {
            tools: run_tools,
            hooks: run_hooks,
            progress_tracker,
            snapshot_hook: active_snapshot_hook,
        }
    }
}

fn build_turn_request(
    session_id: &str,
    run_id: &str,
    snapshot: TurnModelSnapshot,
    initial_last_usage: Option<LastStepUsage>,
    content: String,
) -> TurnRequest {
    let (max_context_tokens, anthropic_max_output) = resolve_window_and_anthropic_output(
        &snapshot.active.active_profile,
        &snapshot.active.active_connection,
        &snapshot.active.active_model,
        snapshot.reasoning_effort,
    );
    let mut turn_request = TurnRequest::new(
        session_id.to_owned(),
        snapshot.active.active_model,
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: content }],
        }],
    );
    turn_request.max_context_tokens = Some(max_context_tokens);
    turn_request.reasoning = snapshot
        .reasoning_effort
        .map(|effort| ReasoningConfig { effort });
    turn_request.max_steps = snapshot.max_steps;
    turn_request.max_tokens =
        anthropic_max_output.map(|value| u32::try_from(value).unwrap_or(u32::MAX));
    turn_request.auto_compact_enabled = Some(snapshot.auto_compact_enabled);
    turn_request.auto_compact_threshold_percent = Some(snapshot.auto_compact_threshold_percent);
    turn_request.initial_last_usage = initial_last_usage;
    // Trace 以宿主 run_id 为前缀，流事件信封与落盘 Trace 共用同一运行标识。
    turn_request.run_id = Some(run_id.to_owned());
    turn_request
}

pub(super) fn spawn_background_turn(
    agent_runtime: AgentRuntime,
    turn_request: TurnRequest,
    cancel_source: CancelSource,
    progress_tracker: LiveModelProgressTracker,
    snapshot_hook: Option<Arc<TurnFileSnapshotHook>>,
    emitter: Arc<StreamEmitter>,
    guard: RunTerminalGuard,
) -> tokio::task::JoinHandle<()> {
    let cancel_token = cancel_source.token();
    tokio::task::spawn(async move {
        let _keep_cancel_alive = cancel_source;
        let emitter_for_sink = Arc::clone(&emitter);
        let mut captured_usage: Option<TokenUsage> = None;
        let mut captured_finished_at_ms: Option<i64> = None;
        let mut line_redactor = new_tool_output_line_redactor();

        let turn_result = agent_runtime
            .run_turn_with_sink(turn_request, cancel_token, |event| {
                match event {
                    AgentEvent::RunFinished {
                        usage,
                        finished_at_ms,
                        ..
                    } => {
                        // 过滤跳过内核 RunFinished，仅暂存已累计用量与同源终态时间；
                        // 唯一终态在强制刷盘并释放 RunRegistry 锁后统一发出，同时清空未结束的实时输出缓冲。
                        line_redactor.clear_all();
                        captured_usage = Some(*usage);
                        captured_finished_at_ms = Some(*finished_at_ms);
                        return;
                    }
                    AgentEvent::ToolOutputDelta {
                        step_index,
                        tool_use_id,
                        channel,
                        text,
                        ..
                    } => {
                        for clean_line in line_redactor.push((tool_use_id.clone(), *channel), text)
                        {
                            emitter_for_sink.emit(ChatStreamEvent::ToolOutputDelta {
                                step_index: *step_index,
                                tool_use_id: tool_use_id.clone(),
                                channel: ToolOutputChannelDto::from(*channel),
                                text: clean_line,
                            });
                        }
                        return;
                    }
                    AgentEvent::ToolCallFinished { tool_use_id, .. } => {
                        // 清空该调用行缓冲与抑制态，不补发残行，完整内容以最终输出为准。
                        finish_tool_output_redactor(&mut line_redactor, tool_use_id);
                    }
                    _ => {}
                }
                for projected in progress_tracker.project_event(event) {
                    emitter_for_sink.emit(projected);
                }
            })
            .await;
        line_redactor.clear_all();

        // 在释放 Running 槽位前强刷本轮剩余文件快照，刷盘失败必须显式透出错误（ADR-0023 第 3 节）。
        let flush_result = match snapshot_hook {
            Some(hook) => hook.flush().await,
            None => Ok(()),
        };
        let finished_at_ms = captured_finished_at_ms.unwrap_or_else(now_unix_ms);

        match (turn_result, flush_result) {
            (Ok(run_result), Ok(())) => {
                let usage = TokenUsageDto::from(run_result.usage);
                match run_result.outcome {
                    RunOutcome::Completed => {
                        guard.finish(
                            RunFinishedOutcomeDto::Completed,
                            usage,
                            finished_at_ms,
                            None,
                        );
                    }
                    RunOutcome::Cancelled => {
                        guard.finish(
                            RunFinishedOutcomeDto::Cancelled,
                            usage,
                            finished_at_ms,
                            None,
                        );
                    }
                    RunOutcome::MaxStepsExceeded => {
                        guard.finish(
                            RunFinishedOutcomeDto::MaxStepsExceeded,
                            usage,
                            finished_at_ms,
                            None,
                        );
                    }
                    RunOutcome::Failed { error } => {
                        guard.finish(
                            RunFinishedOutcomeDto::Failed,
                            usage,
                            finished_at_ms,
                            Some(IpcError {
                                code: IpcErrorCode::InternalError,
                                message: redact_sensitive_text(&error),
                                retryable: false,
                            }),
                        );
                    }
                }
            }
            (Ok(run_result), Err(flush_err)) => {
                let usage = TokenUsageDto::from(run_result.usage);
                guard.finish(
                    RunFinishedOutcomeDto::Failed,
                    usage,
                    finished_at_ms,
                    Some(to_ipc_error(&flush_err)),
                );
            }
            (Err(core_err), Ok(())) => {
                let usage = TokenUsageDto::from(captured_usage.unwrap_or_default());
                guard.finish(
                    RunFinishedOutcomeDto::Failed,
                    usage,
                    finished_at_ms,
                    Some(to_ipc_error(&core_err)),
                );
            }
            (Err(core_err), Err(flush_err)) => {
                let usage = TokenUsageDto::from(captured_usage.unwrap_or_default());
                let mut ipc_err = to_ipc_error(&core_err);
                ipc_err.message = redact_sensitive_text(&format!(
                    "{}（且文件快照落盘失败: {}）",
                    ipc_err.message, flush_err
                ));
                guard.finish(
                    RunFinishedOutcomeDto::Failed,
                    usage,
                    finished_at_ms,
                    Some(ipc_err),
                );
            }
        }
    })
}
