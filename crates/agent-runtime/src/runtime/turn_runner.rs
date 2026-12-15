//! 单轮对话发起、运行前校验与工作区工具装配、后台 ReAct 执行循环及取消。

mod background;
mod image_preflight;
#[cfg(test)]
pub(super) mod prep;
#[cfg(not(test))]
mod prep;

use std::sync::{Arc, Mutex};

use agent_core::{AgentRuntime, Storage, UserAttachmentInput, lock_unpoisoned, now_unix_ms};

use crate::dto::{
    CancelRunAck, CancelRunInput, IpcError, SendMessageInput, SessionAttachmentDto, StartRunAck,
    to_ipc_error,
};

use super::cost_support::RuntimeCostCalculator;
use super::image_hydration::PreloadedStep0Images;
use super::image_prepare::ProviderImageBudget;
use super::registry::{RunTerminalGuard, SlotAcquireGuard, StreamEmitter};
use super::snapshot_hook::TurnFileSnapshotHook;
use super::{ChatRuntime, StreamSink};

pub(super) use background::spawn_background_turn;
#[cfg(not(test))]
use image_preflight::{PreflightTurnInput, preflight_turn_image_budget};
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
        let run_id = self.sessions.next_id("run");

        let (cancel_source, approval_broker) =
            self.sessions.runs().try_acquire(&session_id, &run_id)?;
        let mut acquire_guard = SlotAcquireGuard::new(self.sessions.runs(), &session_id, &run_id);
        let policy_snapshot = self.config.policy_snapshot();
        // 每轮开始按本轮偏好快照解析一次 shell（ADR-0022 第 5 节）：同一快照注入终端工具、策略语法、审批钩子与审批上下文，
        // 运行中切换偏好或外部安装/卸载只影响下一轮。
        let shell_snapshot = self
            .terminals
            .resolve_turn_shell_snapshot(prep.terminal_shell)
            .await?;

        let preflight_ctx = self
            .prepare_turn_images(&session_id, is_new_session, &prep)
            .await?;
        let image_budget = preflight_ctx.budget;
        let preflight_images = preflight_ctx.prepared;
        let preloaded_step0: PreloadedStep0Images = Arc::new(Mutex::new(None));

        let snapshot_hook = Arc::new(TurnFileSnapshotHook::new(
            session_id.clone(),
            run_id.clone(),
            Arc::clone(self.sessions.storage()),
        ));
        let (
            prep::ResolvedTurnContext {
                workspace_root: resolved_workspace,
                approval_mode: resolved_approval_mode,
                preset_id: resolved_preset,
                compiled,
                bundle: bound_bundle,
                skill_bundle,
                initial_active_skill_ids,
                authorized_skill_contents,
                turn_runtime_context_delta,
            },
            initial_last_usage,
        ) = self
            .resolve_turn_context_and_usage(
                &session_id,
                is_new_session,
                &input.content,
                &prep,
                &policy_snapshot,
                shell_snapshot.as_ref(),
                Arc::clone(&snapshot_hook),
            )
            .await?;

        let assembled = self.assemble_run_tools_and_hooks(
            &session_id,
            &run_id,
            resolved_workspace.as_deref(),
            bound_bundle,
            skill_bundle,
            &policy_snapshot,
            shell_snapshot.as_ref().map(|shell| shell.kind),
            snapshot_hook,
            HydrationHookConfig {
                supports_vision: prep.model.active.supports_vision,
                budget: image_budget,
                step0_preloaded: Arc::clone(&preloaded_step0),
            },
        );

        let agent_runtime = self
            .build_turn_agent_runtime(
                is_new_session,
                &session_id,
                &prep.model.active.active_profile,
                &prep.model.active.active_connection,
                prep.credentials,
                assembled.tools,
                assembled.hooks,
                approval_broker,
            )
            .await?;

        let used_profile_id = prep.model.active.active_profile.id.clone();
        let used_model = prep.model.active.active_model.clone();
        let (ack_attachments, pre_persisted_user_seq) = self
            .persist_turn_attachments_with_rollback(
                is_new_session,
                &session_id,
                &input.content,
                prep.new_attachments,
                turn_runtime_context_delta.clone(),
            )
            .await?;

        populate_step0_preloaded(
            &preloaded_step0,
            prep.model.active.supports_vision,
            preflight_images,
            &ack_attachments,
        );

        let turn_request = build_turn_request(
            &session_id,
            &run_id,
            prep.model,
            Some(compiled.system),
            initial_last_usage,
            input.content,
            turn_runtime_context_delta,
            pre_persisted_user_seq,
            initial_active_skill_ids,
            authorized_skill_contents,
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
                approval_mode: resolved_approval_mode,
                preset_id: resolved_preset,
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
        content: &str,
        prep: &prep::ValidatedRunPrep,
        policy_snapshot: &crate::policy_config::PersistentPolicyConfig,
        shell_snapshot: Option<&terminal_pty::ResolvedShell>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
    ) -> Result<(prep::ResolvedTurnContext, Option<agent_core::LastStepUsage>), IpcError> {
        let session_target = if is_new_session {
            RunSessionTarget::New {
                content,
                has_attachments: !prep.new_attachments.is_empty(),
                active_model: &prep.model.active.active_model,
                workspace: prep.new_session_workspace.clone(),
                approval_mode: prep.new_session_approval_mode,
                preset_id: prep.new_session_preset_id.clone(),
            }
        } else {
            RunSessionTarget::Existing {
                requested_preset_id: prep.requested_preset_id.as_deref(),
            }
        };
        let resolved = self
            .resolve_run_workspace_and_session(
                session_id,
                session_target,
                &prep.explicit_skills,
                policy_snapshot,
                prep.external_instructions_enabled,
                shell_snapshot,
                snapshot_hook,
            )
            .await?;
        let initial_last_usage = if is_new_session {
            None
        } else {
            self.load_session_initial_usage(
                session_id,
                Some(&resolved.compiled.system),
                &resolved.bundle.0,
                &prep.model.active.active_model,
                prep.model.active.active_connection.protocol.into(),
            )
            .await?
        };
        Ok((resolved, initial_last_usage))
    }

    async fn prepare_turn_images(
        &self,
        session_id: &str,
        is_new_session: bool,
        prep: &prep::ValidatedRunPrep,
    ) -> Result<TurnImagePreflight, IpcError> {
        let budget = ProviderImageBudget::for_connection(
            prep.model.active.active_profile.preset,
            prep.model.active.active_connection.protocol.into(),
            &prep.model.active.active_model,
        );
        let prepared = preflight_turn_image_budget(PreflightTurnInput {
            storage: self.sessions.storage().as_ref(),
            session_id,
            is_new_session,
            supports_vision: prep.model.active.supports_vision,
            budget,
            new_attachments: &prep.new_attachments,
        })
        .await?;
        Ok(TurnImagePreflight { budget, prepared })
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

    async fn load_session_initial_usage(
        &self,
        session_id: &str,
        system: Option<&agent_core::SystemPrompt>,
        tools: &[Arc<dyn agent_core::Tool>],
        active_model: &str,
        protocol: agent_core::ProtocolKind,
    ) -> Result<Option<agent_core::LastStepUsage>, IpcError> {
        let tool_definitions: Vec<agent_core::ToolDefinition> =
            tools.iter().map(|tool| tool.definition()).collect();
        let expected_fingerprint =
            agent_core::compute_context_fingerprint(protocol, system, &tool_definitions);
        load_initial_last_usage(
            self.sessions.storage().as_ref(),
            session_id,
            active_model,
            &expected_fingerprint,
        )
        .await
    }

    async fn persist_turn_attachments_with_rollback(
        &self,
        is_new_session: bool,
        session_id: &str,
        content: &str,
        new_attachments: Vec<UserAttachmentInput>,
        turn_runtime_context: Option<String>,
    ) -> Result<(Vec<SessionAttachmentDto>, Option<u64>), IpcError> {
        match persist_turn_attachments_if_needed(
            self.sessions.storage().as_ref(),
            session_id,
            content,
            new_attachments,
            turn_runtime_context,
        )
        .await
        {
            Ok(res) => Ok(res),
            Err(err) => {
                cleanup_new_session_on_err(
                    self.sessions.storage().as_ref(),
                    is_new_session,
                    session_id,
                )
                .await;
                Err(err)
            }
        }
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

struct TurnImagePreflight {
    budget: ProviderImageBudget,
    prepared: image_preflight::PreflightPreparedImages,
}

fn populate_step0_preloaded(
    preloaded_step0: &PreloadedStep0Images,
    supports_vision: Option<bool>,
    preflight: image_preflight::PreflightPreparedImages,
    ack_attachments: &[SessionAttachmentDto],
) {
    if supports_vision == Some(false) {
        return;
    }
    let mut map = preflight.by_sha256;
    for (dto, prepared) in ack_attachments.iter().zip(preflight.new_attachments) {
        map.insert(dto.sha256.clone(), prepared);
    }
    if !map.is_empty() {
        *lock_unpoisoned(preloaded_step0) = Some(map);
    }
}
