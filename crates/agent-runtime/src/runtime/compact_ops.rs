//! 手动触发会话上下文压缩（`compact_session`）的无头运行时编排（ADR-0025 第 2、4、5 节）。

use agent_core::{
    CompactionExecutionOutcome, CompactionRequest, CompactionRunEnv, CompactionTriggerKind,
    CoreError, PromptCachePolicy, ReasoningConfig, ReasoningEffort, run_compaction,
};

use crate::dto::{
    CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto, IpcError,
    SessionCompactionDto, to_ipc_error,
};
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;
use super::context_support::{
    resolve_active_profile_and_model_from_store, resolve_window_and_anthropic_output,
};
use super::cost_support::RuntimeCostCalculator;
use super::skill_state::{collect_authorized_skill_contents, derive_authorized_active_skill_ids};

/// `compact_session` 可选 `focus` 指引允许的最大字符数。
pub const MAX_COMPACT_FOCUS_CHARS: usize = 1_000;

const COMPACT_CONFLICT_MESSAGE: &str = "连接配置在发起压缩期间已变更，请重试";

fn validate_compact_focus(focus: Option<String>) -> Result<Option<String>, IpcError> {
    let Some(raw) = focus else {
        return Ok(None);
    };
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("focus 不能包含控制字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_COMPACT_FOCUS_CHARS {
        return Err(IpcError::invalid_input(format!(
            "focus 不能超过 {MAX_COMPACT_FOCUS_CHARS} 个字符"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

impl ChatRuntime {
    /// 手动触发指定会话的非破坏性摘要压缩；与运行、删除、回退、切换工作区及并发压缩互斥，
    /// 支持经 `cancel_run` 取消并返回最新 `SessionDetailDto`。
    pub async fn compact_session(
        &self,
        input: CompactSessionInput,
    ) -> Result<CompactSessionResultDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let focus_prompt = validate_compact_focus(input.focus)?;

        let providers = self.config.providers_snapshot();
        let settings = self.config.settings_snapshot();
        let policy = self.config.policy_snapshot();
        let active = resolve_active_profile_and_model_from_store(&providers)?;
        let credentials = self
            .load_verified_profile_credentials(
                &active.active_profile.id,
                &active.active_profile.name,
                &active.active_profile.credential_key(),
                &active.active_connection,
                COMPACT_CONFLICT_MESSAGE,
            )
            .await?;

        let compaction_id = self.sessions.next_id("cmp");
        let slot_guard = self
            .sessions
            .runs()
            .acquire_compacting(&input.session_id, &compaction_id)?;
        let cancel_token = slot_guard.cancel_token();

        let storage = self.sessions.storage();
        let Some(session) = storage
            .get_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };

        let messages = storage
            .load_messages(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let compactions = storage
            .load_compactions(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;

        let canonical_workspace = session
            .workspace_root
            .as_deref()
            .and_then(|ws| validate_and_canonicalize_workspace_root(ws).ok());
        let snapshot = self
            .compile_read_only_prompt_and_tools(
                session.preset_id.as_deref(),
                canonical_workspace.as_deref(),
                session.approval_mode,
                &policy,
                settings.external_instructions_enabled,
                settings.terminal_shell,
            )
            .await;
        let reasoning_effort = self
            .config
            .runtime_reasoning_effort()
            .map(ReasoningEffort::from);
        let resolved_window = resolve_window_and_anthropic_output(
            &active.active_profile,
            &active.active_connection,
            &active.active_model,
            reasoning_effort,
        );
        let provider = self.orchestrator.build_provider_for_connection(
            &active.active_profile.id,
            active.active_profile.credential_key(),
            &active.active_connection,
            credentials,
        )?;
        let cost_calculator = RuntimeCostCalculator::from_profile(&active.active_profile);

        let latest_compaction = compactions.last().cloned();
        let active_skill_ids = derive_authorized_active_skill_ids(
            &snapshot.compiled.skills,
            latest_compaction.as_ref(),
            &messages,
        );
        let authorized_skill_contents =
            collect_authorized_skill_contents(&snapshot.compiled.skills, Some(&active_skill_ids));
        let request = CompactionRequest {
            session_id: input.session_id.clone(),
            protocol: active.active_connection.protocol.into(),
            model: active.active_model,
            system: Some(snapshot.compiled.system),
            history: messages,
            tools: snapshot.tools,
            latest_compaction,
            max_context_tokens: Some(resolved_window.max_context_tokens),
            max_output_tokens: resolved_window.anthropic_max_output,
            trigger_kind: CompactionTriggerKind::Manual,
            focus_prompt,
            extra_instructions: None,
            active_skill_ids,
            authorized_skill_contents,
            reasoning: reasoning_effort.map(|effort| ReasoningConfig { effort }),
            cache_policy: PromptCachePolicy::from_extended_ttl(settings.extended_prompt_cache_ttl),
        };

        let outcome = run_compaction(
            CompactionRunEnv {
                context: self.orchestrator.context().as_ref(),
                provider: provider.as_ref(),
                storage: storage.as_ref(),
                hooks: self.orchestrator.hooks(),
                cost_calculator: Some(&cost_calculator),
            },
            request,
            &cancel_token,
            &mut |_| {},
        )
        .await;

        let (status, compaction) = match outcome {
            Ok(CompactionExecutionOutcome::Compacted(record)) => (
                CompactSessionOutcomeDto::Compacted,
                Some(SessionCompactionDto::from_record(&record)),
            ),
            Ok(CompactionExecutionOutcome::NoChange) => (CompactSessionOutcomeDto::Skipped, None),
            Err(CoreError::Cancelled) => (CompactSessionOutcomeDto::Cancelled, None),
            Err(err) => return Err(to_ipc_error(&err)),
        };

        // 在 `Compacting` 槽位保护下完成最新详情与上下文水位投影，防止 `delete_session` / `send_message` / `rewind_session` 在此期间并发插队。
        // `SessionExecutionState::is_active` 仅对 `Running` 为真，故投影得到的 `detail.is_active` 仍为 `false`。
        let detail = self
            .load_and_project_idle_session_detail(&input.session_id)
            .await?;
        drop(slot_guard);
        Ok(CompactSessionResultDto {
            status,
            detail,
            compaction,
        })
    }
}
