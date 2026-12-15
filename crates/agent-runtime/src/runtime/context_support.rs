//! 无头运行时上下文预算、激活模型凭据校验、跨轮用量恢复与会话详情聚合共享辅助。

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use agent_core::{
    BoxFuture, CompactionRecord, ContextBudgetConfig, ContextInput, CoreError, CredentialStore,
    LastStepUsage, ProtocolKind, ReasoningEffort, SecretString, SessionRecord, StoredMessage,
    TraceEntry, TraceStepStatus, compute_context_fingerprint, effective_output_tokens,
};

use crate::dto::{ContextStatusDto, IpcError, ProtocolKindDto, SessionDetailDto, to_ipc_error};
use crate::model_catalog::{has_known_context_window, resolve_model_meta};
use crate::provider_config::{ProviderProfileConfig, ProviderStoreConfig};
use crate::provider_presets::ResolvedConnection;
use crate::session_projection::project_session_detail_with_slot_state;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;
use super::skill_state::{collect_authorized_skill_contents, derive_authorized_active_skill_ids};

/// 当前激活配置、连接参数与有效模型名的只读快照。
pub(super) struct ActiveModelSnapshot {
    pub active_profile: ProviderProfileConfig,
    pub active_connection: ResolvedConnection,
    pub active_model: String,
    pub supports_vision: Option<bool>,
}

/// 从 `providers.json` 快照解析唯一激活配置、解析连接与非空白模型名。
pub(super) fn resolve_active_profile_and_model_from_store(
    providers: &ProviderStoreConfig,
) -> Result<ActiveModelSnapshot, IpcError> {
    let Some(active_profile_id) = providers.active_profile_id.as_deref() else {
        return Err(IpcError::invalid_input(
            "尚未配置激活的模型连接，请先在设置中新增或选择连接配置",
        ));
    };
    let Some(active_profile) = providers.find_profile(active_profile_id).cloned() else {
        return Err(IpcError::invalid_input(format!(
            "当前激活连接配置 `{active_profile_id}` 不存在，请重新选择"
        )));
    };
    let Some(active_model) = providers
        .active_model
        .clone()
        .filter(|m| !m.trim().is_empty())
    else {
        return Err(IpcError::invalid_input(format!(
            "连接配置 `{}` 尚未选择可用模型，请先同步或手动添加模型",
            active_profile.name
        )));
    };
    let active_connection = active_profile.resolve()?;
    let supports_vision = resolve_model_meta(
        &active_model,
        active_profile.model_overrides.get(&active_model),
    )
    .supports_vision;
    Ok(ActiveModelSnapshot {
        active_profile,
        active_connection,
        active_model,
        supports_vision,
    })
}

/// 解析后的模型上下文窗口、窗口是否明确对齐以及 Anthropic 输出上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ResolvedContextWindow {
    pub max_context_tokens: u64,
    pub window_tokens_known: bool,
    pub anthropic_max_output: Option<u64>,
}

/// 解析模型上下文窗口上限（优先取 `providers.json` 的 `model_overrides`，否则按模型名精确查表，未命中默认 200k），
/// 标记窗口是否来自明确对齐值，并返回对应 Anthropic `max_tokens`（非 Anthropic 返回 `None`）。
#[must_use]
pub(super) fn resolve_window_and_anthropic_output(
    profile: &ProviderProfileConfig,
    connection: &ResolvedConnection,
    model: &str,
    reasoning_effort: Option<ReasoningEffort>,
) -> ResolvedContextWindow {
    let model_override = profile.model_overrides.get(model);
    let resolved = resolve_model_meta(model, model_override);
    let window_tokens_known = has_known_context_window(model, model_override);
    let max_context_tokens = resolved.context_window;
    let max_output_tokens = if connection.protocol == ProtocolKindDto::AnthropicMessages {
        let desired = model_override
            .and_then(|ov| ov.max_output_tokens)
            .or_else(|| profile.max_output_tokens.map(u64::from))
            .unwrap_or_else(|| u64::from(provider_anthropic::default_max_tokens(reasoning_effort)));
        let budget_cfg = ContextBudgetConfig {
            output_reserve_tokens: desired,
            ..ContextBudgetConfig::default()
        };
        let effective = effective_output_tokens(max_context_tokens, &budget_cfg);
        let clamped = u32::try_from(effective).unwrap_or(u32::MAX);
        Some(u64::from(clamped))
    } else {
        None
    };
    ResolvedContextWindow {
        max_context_tokens,
        window_tokens_known,
        anthropic_max_output: max_output_tokens,
    }
}

fn compare_trace_chronology(a: &TraceEntry, b: &TraceEntry) -> Ordering {
    a.turn_seq
        .cmp(&b.turn_seq)
        .then_with(|| a.step_index.cmp(&b.step_index))
        .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
        .then_with(|| a.id.cmp(&b.id))
}

/// 按 ADR-0025 第 2 节与 T-119 严格筛选跨轮有效 `LastStepUsage`：
/// 取最新一条 `Completed` Trace，且须同时满足：同请求模型（优先 `request_model`，缺省回退 `model`）、
/// 同上下文配置指纹（协议/系统指令/工具定义未变）、`!context_hard_truncated`、`input_tokens > 0`、
/// `context_through_seq.is_some()` 且 `context_compaction_id == latest_compaction.map(|c| c.id)`。
/// 任一条件不满足立即返回 `None`（绝不越过最新已完成步向更早历史退回）。
pub(crate) fn resolve_initial_last_usage(
    traces: &[TraceEntry],
    effective_model: &str,
    expected_context_fingerprint: &str,
    latest_compaction: Option<&CompactionRecord>,
) -> Option<LastStepUsage> {
    let latest_completed = traces
        .iter()
        .filter(|trace| trace.status == TraceStepStatus::Completed)
        .max_by(|a, b| compare_trace_chronology(a, b))?;
    let expected_compaction_id = latest_compaction.map(|record| record.id.as_str());
    let recorded_model = latest_completed
        .request_model
        .as_deref()
        .or(latest_completed.model.as_deref());
    let matches = recorded_model == Some(effective_model)
        && latest_completed.context_fingerprint.as_deref() == Some(expected_context_fingerprint)
        && !latest_completed.context_hard_truncated
        && latest_completed.usage.input_tokens > 0
        && latest_completed.context_compaction_id.as_deref() == expected_compaction_id;
    if !matches {
        return None;
    }
    let through_seq = latest_completed.context_through_seq?;
    Some(LastStepUsage {
        through_seq,
        input_tokens: latest_completed.usage.input_tokens,
        output_tokens: latest_completed.usage.output_tokens,
        reasoning_tokens: latest_completed.usage.reasoning_tokens.unwrap_or(0),
    })
}

/// 仅在单次请求、模型同步、连通探测、对话回合或压缩周期存活的内存只读凭据存储，绝不写入钥匙串或磁盘。
pub(super) struct SingleSecretCredentialStore {
    expected_key: String,
    secret: SecretString,
}

impl SingleSecretCredentialStore {
    pub(super) fn new(expected_key: String, secret: SecretString) -> Self {
        Self {
            expected_key,
            secret,
        }
    }
}

impl fmt::Debug for SingleSecretCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleSecretCredentialStore")
            .field("expected_key", &self.expected_key)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl CredentialStore for SingleSecretCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let matched = key == self.expected_key;
        let cloned = matched.then(|| self.secret.clone());
        Box::pin(async move { Ok(cloned) })
    }

    fn set_secret<'a>(
        &'a self,
        _key: &'a str,
        _secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async {
            Err(CoreError::Credential {
                message: "临时凭据存储不支持写入".into(),
            })
        })
    }

    fn delete_secret<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async {
            Err(CoreError::Credential {
                message: "临时凭据存储不支持删除".into(),
            })
        })
    }
}

impl ChatRuntime {
    /// 读取指定配置的钥匙串密钥并经 `providers_write_lock` 屏障复检完整连接参数未变更，
    /// 随后立即释放写锁并将密钥冻结为仅本次调用存活的内存只读 [`SingleSecretCredentialStore`]。
    ///
    /// - 阻断并发 `save_provider_profile`（先写新密钥后落盘刷新快照）或 `delete_provider_profile`
    ///   引发的跨源 TOCTOU 竞态（把新主机密钥发往旧地址）；
    /// - 在返回 `MISSING_API_KEY` 前捕获并发删除或 `authMode` 等连接参数变更；
    /// - 锁在复检后立即释放，绝不在后续网络请求与重试期间持有 `providers_write_lock`。
    pub(super) async fn load_verified_profile_credentials(
        &self,
        profile_id: &str,
        profile_name: &str,
        credential_key: &str,
        expected_connection: &ResolvedConnection,
        conflict_message: &str,
    ) -> Result<Arc<dyn CredentialStore>, IpcError> {
        let secret_result = self
            .orchestrator
            .credentials()
            .get_secret(credential_key)
            .await;

        {
            let _sync_barrier = self.config.lock_providers_write().await;
            let unchanged = self
                .config
                .providers_snapshot()
                .find_profile(profile_id)
                .and_then(|current| current.resolve().ok())
                .is_some_and(|current| current == *expected_connection);
            if !unchanged {
                return Err(IpcError::invalid_input(conflict_message));
            }
        }

        let secret = match secret_result {
            Ok(Some(secret)) if !secret.expose().trim().is_empty() => secret,
            Ok(Some(_) | None) => {
                return Err(IpcError::missing_api_key(format!(
                    "连接配置 `{profile_name}` 尚未配置 API 密钥"
                )));
            }
            Err(err) => return Err(to_ipc_error(&err)),
        };

        Ok(Arc::new(SingleSecretCredentialStore::new(
            credential_key.to_owned(),
            secret,
        )))
    }

    async fn compute_context_status_for_session(
        &self,
        session: &SessionRecord,
        messages: &[StoredMessage],
        traces: &[TraceEntry],
        compactions: &[CompactionRecord],
    ) -> Result<Option<ContextStatusDto>, IpcError> {
        let providers = self.config.providers_snapshot();
        let Ok(active) = resolve_active_profile_and_model_from_store(&providers) else {
            return Ok(None);
        };
        let settings = self.config.settings_snapshot();
        let policy = self.config.policy_snapshot();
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
        let protocol: ProtocolKind = active.active_connection.protocol.into();
        let expected_fingerprint =
            compute_context_fingerprint(protocol, Some(&snapshot.compiled.system), &snapshot.tools);
        let latest_compaction = compactions.last().cloned();
        let active_skill_ids = derive_authorized_active_skill_ids(
            &snapshot.compiled.skills,
            latest_compaction.as_ref(),
            messages,
        );
        let authorized_skill_contents =
            collect_authorized_skill_contents(&snapshot.compiled.skills, Some(&active_skill_ids));
        let last_usage = resolve_initial_last_usage(
            traces,
            &active.active_model,
            &expected_fingerprint,
            latest_compaction.as_ref(),
        );
        let prepared = self
            .orchestrator
            .context()
            .prepare(ContextInput {
                session_id: session.id.clone(),
                protocol,
                model: active.active_model,
                system: Some(snapshot.compiled.system),
                history: messages.to_vec(),
                tools: snapshot.tools,
                latest_compaction,
                last_usage,
                max_context_tokens: Some(resolved_window.max_context_tokens),
                window_tokens_known: Some(resolved_window.window_tokens_known),
                max_output_tokens: resolved_window.anthropic_max_output,
                auto_compact_enabled: Some(settings.auto_compact_enabled),
                auto_compact_threshold_percent: Some(settings.auto_compact_threshold_percent),
                active_skill_ids,
                authorized_skill_contents,
            })
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(Some(ContextStatusDto::from(prepared.telemetry)))
    }

    /// 根据已读取或刚更新的 `SessionRecord` 加载消息、Trace、回合终态与压缩检查点并组装 `SessionDetailDto`。
    pub(super) async fn build_session_detail_from_session(
        &self,
        session: SessionRecord,
        is_active: bool,
    ) -> Result<SessionDetailDto, IpcError> {
        self.build_session_detail_with_slot(session, is_active, is_active)
            .await
    }

    async fn build_session_detail_with_slot(
        &self,
        session: SessionRecord,
        is_active: bool,
        has_exclusive_slot: bool,
    ) -> Result<SessionDetailDto, IpcError> {
        let storage = self.sessions.storage();
        let messages = storage
            .load_messages(&session.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let traces = storage
            .load_traces(&session.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let turn_outcomes = storage
            .load_turn_outcomes(&session.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let compactions = storage
            .load_compactions(&session.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let context_status = self
            .compute_context_status_for_session(&session, &messages, &traces, &compactions)
            .await?;
        Ok(project_session_detail_with_slot_state(
            session,
            &messages,
            &traces,
            &turn_outcomes,
            &compactions,
            context_status,
            is_active,
            has_exclusive_slot,
        ))
    }

    /// 读取指定会话并构建完整 `SessionDetailDto`；会话不存在时返回 `INVALID_INPUT`。
    pub(super) async fn load_and_project_session_detail(
        &self,
        session_id: &str,
    ) -> Result<SessionDetailDto, IpcError> {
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
        let is_active = self.sessions.is_active(&session.id);
        let has_exclusive_slot = self.sessions.runs().has_active_slot(&session.id);
        self.build_session_detail_with_slot(session, is_active, has_exclusive_slot)
            .await
    }

    /// 在持有 `Compacting` 槽位即将释放前投影空闲态 `SessionDetailDto`（`is_active = false`、`has_exclusive_slot = false`）。
    pub(super) async fn load_and_project_idle_session_detail(
        &self,
        session_id: &str,
    ) -> Result<SessionDetailDto, IpcError> {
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
        self.build_session_detail_with_slot(session, false, false)
            .await
    }
}
