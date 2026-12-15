//! 单轮对话发起、运行前校验与工作区工具装配、后台 ReAct 执行循环及取消。

mod background;
mod image_preflight;
#[cfg(test)]
pub(super) mod prep;
#[cfg(not(test))]
mod prep;

use std::sync::{Arc, Mutex};

use agent_core::{AgentRuntime, Storage, UserAttachmentInput, now_unix_ms};

use crate::dto::{
    CancelRunAck, CancelRunInput, IpcError, SendMessageInput, SessionAttachmentDto, StartRunAck,
    to_ipc_error,
};
use crate::session_projection::resolve_resumable_turn_checkpoint;

use super::cost_support::RuntimeCostCalculator;
use super::image_hydration::PreloadedStep0Images;
use super::image_prepare::ProviderImageBudget;
use super::registry::{RunTerminalGuard, SlotAcquireGuard, StreamEmitter};
use super::snapshot_hook::TurnFileSnapshotHook;
use super::{ChatRuntime, StreamSink};

pub(super) use background::spawn_background_turn;
#[cfg(test)]
use image_preflight::populate_step0_preloaded;
#[cfg(not(test))]
use image_preflight::{PreflightTurnInput, populate_step0_preloaded, preflight_turn_image_budget};
#[cfg(test)]
pub(in crate::runtime) use image_preflight::{
    PreflightTurnInput, preflight_turn_image_budget, select_step0_active_history,
};
use prep::{
    HydrationHookConfig, RunSessionTarget, build_turn_request, build_user_attachment_message,
    load_initial_last_usage,
};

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
            Some(ref id) => (id.clone(), false),
            None => (self.sessions.next_id("sess"), true),
        };
        let session_meta = if is_new_session {
            LaunchSessionMeta::New {
                workspace: prep.new_session_workspace,
                approval_mode: prep.new_session_approval_mode,
                preset_id: prep.new_session_preset_id,
            }
        } else {
            LaunchSessionMeta::Existing {
                requested_preset_id: prep.requested_preset_id,
            }
        };
        self.launch_turn_run(
            session_id,
            prep.config,
            session_meta,
            &prep.explicit_skills,
            LaunchPayload::NewUser {
                content: input.content,
                attachments: prep.new_attachments,
            },
            sink,
        )
        .await
    }

    /// 从 SQLite/存储最新已落盘历史恢复未竟回合（不追加新 `Role::User` 消息，按当前最新配置重建 provider）。
    pub async fn resume_session(
        &self,
        session_id: &str,
        sink: Arc<dyn StreamSink>,
    ) -> Result<StartRunAck, IpcError> {
        let (ack, _handle) = self.spawn_resume_run(session_id, sink).await?;
        Ok(ack)
    }

    /// 同 [`Self::resume_session`]，同时返回后台任务的 `JoinHandle` 以便测试等待或中止观测。
    pub async fn spawn_resume_run(
        &self,
        session_id: &str,
        sink: Arc<dyn StreamSink>,
    ) -> Result<(StartRunAck, tokio::task::JoinHandle<()>), IpcError> {
        if session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let exists = self
            .sessions
            .storage()
            .get_session(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
            .is_some();
        if !exists {
            return Err(IpcError::invalid_input(format!(
                "会话 `{session_id}` 不存在"
            )));
        }
        let config = self.load_active_turn_config(false).await?;
        self.launch_turn_run(
            session_id.to_owned(),
            config,
            LaunchSessionMeta::Existing {
                requested_preset_id: None,
            },
            &[],
            LaunchPayload::Resume,
            sink,
        )
        .await
    }

    async fn verify_resume_checkpoint_under_slot(
        &self,
        session_id: &str,
    ) -> Result<
        (
            crate::session_projection::ResumableTurnCheckpoint,
            Vec<String>,
        ),
        IpcError,
    > {
        let storage = self.sessions.storage();
        if storage
            .get_session(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
            .is_none()
        {
            return Err(IpcError::invalid_input(format!(
                "会话 `{session_id}` 不存在"
            )));
        }
        let messages = storage
            .load_messages(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let traces = storage
            .load_traces(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let outcomes = storage
            .load_turn_outcomes(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let cp = resolve_resumable_turn_checkpoint(&messages, &traces, &outcomes, false)
            .ok_or_else(|| {
                IpcError::conflict(format!("会话 `{session_id}` 当前不满足检查点续跑条件"))
            })?;
        // 从锚定用户消息的 RuntimeContext 块还原该轮显式点名技能（已删/禁用项由后续编译优雅过滤）。
        let resumed_skills = messages
            .iter()
            .find(|m| m.seq == cp.last_user_seq)
            .map(|m| prompt_kit::extract_explicit_skills_from_user_message(&m.message))
            .unwrap_or_default();
        Ok((cp, resumed_skills))
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_turn_request(
        &self,
        is_new_session: bool,
        session_id: &str,
        run_id: &str,
        payload: LaunchPayload,
        resume_checkpoint: Option<crate::session_projection::ResumableTurnCheckpoint>,
        model: prep::TurnModelSnapshot,
        compiled: prompt_kit::CompiledPrompt,
        initial_last_usage: Option<agent_core::LastStepUsage>,
        initial_active_skill_ids: Vec<String>,
        authorized_skill_contents: std::collections::BTreeMap<
            String,
            agent_core::ActiveSkillReinjection,
        >,
        turn_runtime_context_delta: Option<String>,
        preloaded_step0: &PreloadedStep0Images,
        preflight_images: image_preflight::PreflightPreparedImages,
    ) -> Result<(Vec<SessionAttachmentDto>, agent_core::TurnRequest), IpcError> {
        let supports_vision = model.active.supports_vision;
        let (ack_attachments, content, pre_seq, resume_turn, initial_step_index) =
            match (payload, resume_checkpoint) {
                (
                    LaunchPayload::NewUser {
                        content,
                        attachments,
                    },
                    None,
                ) => {
                    let (ack_atts, pre_seq) = match persist_turn_attachments_if_needed(
                        self.sessions.storage().as_ref(),
                        session_id,
                        &content,
                        attachments,
                        turn_runtime_context_delta.clone(),
                    )
                    .await
                    {
                        Ok(res) => res,
                        Err(err) => {
                            cleanup_new_session_on_err(
                                self.sessions.storage().as_ref(),
                                is_new_session,
                                session_id,
                            )
                            .await;
                            return Err(err);
                        }
                    };
                    (ack_atts, content, pre_seq, false, 0)
                }
                (LaunchPayload::Resume, Some(cp)) => (
                    Vec::new(),
                    String::new(),
                    Some(cp.last_user_seq),
                    true,
                    cp.next_step_index,
                ),
                _ => return Err(IpcError::internal_error("运行启动状态与检查点状态不一致")),
            };

        populate_step0_preloaded(
            preloaded_step0,
            supports_vision,
            preflight_images,
            &ack_attachments,
        );
        let mut turn_request = build_turn_request(
            session_id,
            run_id,
            model,
            Some(compiled.system),
            initial_last_usage,
            content,
            turn_runtime_context_delta,
            pre_seq,
            initial_active_skill_ids,
            authorized_skill_contents,
        );
        turn_request.resume_turn = resume_turn;
        turn_request.initial_step_index = initial_step_index;
        Ok((ack_attachments, turn_request))
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_turn_run(
        &self,
        session_id: String,
        config: prep::ActiveTurnConfig,
        session_meta: LaunchSessionMeta,
        explicit_skills: &[String],
        payload: LaunchPayload,
        sink: Arc<dyn StreamSink>,
    ) -> Result<(StartRunAck, tokio::task::JoinHandle<()>), IpcError> {
        let is_new_session = matches!(session_meta, LaunchSessionMeta::New { .. });
        let run_id = self.sessions.next_id("run");
        let (run_control, approval_broker) =
            self.sessions.runs().try_acquire(&session_id, &run_id)?;
        let mut acquire_guard = SlotAcquireGuard::new(self.sessions.runs(), &session_id, &run_id);

        // 续跑模式在抢占 Running 槽位后原子复检会话存在、可续跑条件与步号起点，消除与并发改动的 TOCTOU。
        let (resume_checkpoint, resumed_explicit_skills) =
            if matches!(payload, LaunchPayload::Resume) {
                let (cp, skills) = self
                    .verify_resume_checkpoint_under_slot(&session_id)
                    .await?;
                (Some(cp), Some(skills))
            } else {
                (None, None)
            };
        let effective_explicit_skills = resumed_explicit_skills
            .as_deref()
            .unwrap_or(explicit_skills);

        let policy_snapshot = self.config.policy_snapshot();
        // 每轮开始按本轮偏好快照解析一次 shell（ADR-0022 第 5 节）：同一快照注入终端工具、策略语法、审批钩子与审批上下文，
        // 运行中切换偏好或外部安装/卸载只影响下一轮。
        let shell_snapshot = self
            .terminals
            .resolve_turn_shell_snapshot(config.terminal_shell)
            .await?;

        let new_attachments_slice = match &payload {
            LaunchPayload::NewUser { attachments, .. } => attachments.as_slice(),
            LaunchPayload::Resume => &[],
        };
        let (image_budget, preflight_images) = self
            .prepare_turn_images(
                &session_id,
                is_new_session,
                &config.model.active,
                new_attachments_slice,
            )
            .await?;
        let preloaded_step0: PreloadedStep0Images = Arc::new(Mutex::new(None));
        let snapshot_hook = Arc::new(TurnFileSnapshotHook::new(
            session_id.clone(),
            run_id.clone(),
            Arc::clone(self.sessions.storage()),
        ));
        let session_target =
            build_session_target(session_meta, &payload, &config.model.active.active_model);
        let (resolved, initial_last_usage) = self
            .resolve_turn_context_and_usage(
                &session_id,
                is_new_session,
                session_target,
                effective_explicit_skills,
                &config,
                &policy_snapshot,
                shell_snapshot.as_ref(),
                Arc::clone(&snapshot_hook),
            )
            .await?;
        let assembled = self.assemble_run_tools_and_hooks(
            &session_id,
            &run_id,
            resolved.workspace_root.as_deref(),
            resolved.bundle,
            resolved.skill_bundle,
            &policy_snapshot,
            shell_snapshot.as_ref().map(|shell| shell.kind),
            snapshot_hook,
            HydrationHookConfig {
                supports_vision: config.model.active.supports_vision,
                budget: image_budget,
                step0_preloaded: Arc::clone(&preloaded_step0),
            },
        );
        let agent_runtime = self
            .build_turn_agent_runtime(
                is_new_session,
                &session_id,
                &config.model.active.active_profile,
                &config.model.active.active_connection,
                config.credentials,
                assembled.tools,
                assembled.hooks,
                approval_broker,
            )
            .await?;

        let used_profile_id = config.model.active.active_profile.id.clone();
        let used_model = config.model.active.active_model.clone();
        let (ack_attachments, turn_request) = self
            .finalize_turn_request(
                is_new_session,
                &session_id,
                &run_id,
                payload,
                resume_checkpoint,
                config.model,
                resolved.compiled,
                initial_last_usage,
                resolved.initial_active_skill_ids,
                resolved.authorized_skill_contents,
                resolved.turn_runtime_context_delta,
                &preloaded_step0,
                preflight_images,
            )
            .await?;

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
            run_control,
            assembled.progress_tracker,
            assembled.snapshot_hook,
            emitter,
            guard,
        );

        Ok((
            StartRunAck {
                session_id,
                run_id,
                workspace_root: resolved.workspace_root,
                approval_mode: resolved.approval_mode,
                preset_id: resolved.preset_id,
                attachments: ack_attachments,
            },
            join_handle,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn build_turn_agent_runtime(
        &self,
        is_new_session: bool,
        session_id: &str,
        profile: &crate::provider_config::ProviderProfileConfig,
        connection: &crate::provider_presets::ResolvedConnection,
        credentials: Arc<dyn agent_core::CredentialStore>,
        tools: Vec<Arc<dyn agent_core::Tool>>,
        hooks: Vec<Arc<dyn agent_core::Hook>>,
        approval_broker: Arc<dyn agent_core::ApprovalHandler>,
    ) -> Result<AgentRuntime, IpcError> {
        let provider = match self.orchestrator.build_provider_for_connection(
            &profile.id,
            profile.credential_key(),
            connection,
            credentials,
        ) {
            Ok(provider) => provider,
            Err(err) => {
                cleanup_new_session_on_err(
                    self.sessions.storage().as_ref(),
                    is_new_session,
                    session_id,
                )
                .await;
                return Err(err);
            }
        };
        Ok(AgentRuntime::new(provider)
            .with_storage(Arc::clone(self.sessions.storage()))
            .with_context(Arc::clone(self.orchestrator.context()))
            .with_tools(tools)
            .with_hooks(hooks)
            .with_approval_handler(approval_broker)
            .with_cost_calculator(Arc::new(RuntimeCostCalculator::from_profile(profile)))
            .with_retry_sleeper(Arc::clone(self.orchestrator.retry_sleeper())))
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_turn_context_and_usage(
        &self,
        session_id: &str,
        is_new_session: bool,
        session_target: RunSessionTarget<'_>,
        explicit_skills: &[String],
        config: &prep::ActiveTurnConfig,
        policy_snapshot: &crate::policy_config::PersistentPolicyConfig,
        shell_snapshot: Option<&terminal_pty::ResolvedShell>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
    ) -> Result<(prep::ResolvedTurnContext, Option<agent_core::LastStepUsage>), IpcError> {
        let resolved = self
            .resolve_run_workspace_and_session(
                session_id,
                session_target,
                explicit_skills,
                policy_snapshot,
                config.external_instructions_enabled,
                shell_snapshot,
                snapshot_hook,
            )
            .await?;
        let initial_last_usage = if is_new_session {
            None
        } else {
            let tool_definitions: Vec<agent_core::ToolDefinition> = resolved
                .bundle
                .0
                .iter()
                .map(|tool| tool.definition())
                .collect();
            let expected_fingerprint = agent_core::compute_context_fingerprint(
                config.model.active.active_connection.protocol.into(),
                Some(&resolved.compiled.system),
                &tool_definitions,
            );
            load_initial_last_usage(
                self.sessions.storage().as_ref(),
                session_id,
                &config.model.active.active_model,
                &expected_fingerprint,
            )
            .await?
        };
        Ok((resolved, initial_last_usage))
    }

    async fn prepare_turn_images(
        &self,
        session_id: &str,
        is_new_session: bool,
        active: &super::context_support::ActiveModelSnapshot,
        new_attachments: &[UserAttachmentInput],
    ) -> Result<
        (
            ProviderImageBudget,
            image_preflight::PreflightPreparedImages,
        ),
        IpcError,
    > {
        let budget = ProviderImageBudget::for_connection(
            active.active_profile.preset,
            active.active_connection.protocol.into(),
            &active.active_model,
        );
        let prepared = preflight_turn_image_budget(PreflightTurnInput {
            storage: self.sessions.storage().as_ref(),
            session_id,
            is_new_session,
            supports_vision: active.supports_vision,
            budget,
            new_attachments,
        })
        .await?;
        Ok((budget, prepared))
    }

    /// 跳过指定会话活跃运行当前代的重试退避等待（无头入口，供 T-168 命令层薄委托）。
    pub fn skip_retry_wait(
        &self,
        session_id: &str,
        run_id: Option<&str>,
    ) -> Result<bool, IpcError> {
        if session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if let Some(id) = run_id
            && id.trim().is_empty()
        {
            return Err(IpcError::invalid_input("runId 不能为空白"));
        }
        Ok(self.sessions.runs().skip_retry_wait(session_id, run_id))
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
}

async fn cleanup_new_session_on_err(storage: &dyn Storage, is_new_session: bool, session_id: &str) {
    if is_new_session && storage.delete_session(session_id).await.is_err() {
        // 清理失败不得覆盖触发回滚的原始业务错误。
    }
}

async fn persist_turn_attachments_if_needed(
    storage: &dyn Storage,
    session_id: &str,
    content: &str,
    new_attachments: Vec<UserAttachmentInput>,
    turn_runtime_context: Option<String>,
) -> Result<(Vec<SessionAttachmentDto>, Option<u64>), IpcError> {
    if new_attachments.is_empty() {
        return Ok((Vec::new(), None));
    }
    let msg_content = content.to_owned();
    let (stored_user, persisted_records) = storage
        .persist_user_message_with_attachments(
            session_id,
            new_attachments,
            now_unix_ms(),
            Box::new(move |new_recs| {
                build_user_attachment_message(msg_content, new_recs, turn_runtime_context)
            }),
        )
        .await
        .map_err(|err| to_ipc_error(&err))?;
    let dto_atts = persisted_records
        .iter()
        .map(SessionAttachmentDto::from)
        .collect();
    Ok((dto_atts, Some(stored_user.seq)))
}

enum LaunchSessionMeta {
    New {
        workspace: Option<String>,
        approval_mode: Option<agent_core::ApprovalMode>,
        preset_id: Option<String>,
    },
    Existing {
        requested_preset_id: Option<String>,
    },
}

fn build_session_target<'a>(
    meta: LaunchSessionMeta,
    payload: &'a LaunchPayload,
    active_model: &'a str,
) -> RunSessionTarget<'a> {
    let (content, has_attachments) = match payload {
        LaunchPayload::NewUser {
            content,
            attachments,
        } => (content.as_str(), !attachments.is_empty()),
        LaunchPayload::Resume => ("", false),
    };
    match meta {
        LaunchSessionMeta::New {
            workspace,
            approval_mode,
            preset_id,
        } => RunSessionTarget::New {
            content,
            has_attachments,
            active_model,
            workspace,
            approval_mode,
            preset_id,
        },
        LaunchSessionMeta::Existing {
            requested_preset_id,
        } => RunSessionTarget::Existing {
            requested_preset_id,
        },
    }
}

enum LaunchPayload {
    NewUser {
        content: String,
        attachments: Vec<UserAttachmentInput>,
    },
    Resume,
}
