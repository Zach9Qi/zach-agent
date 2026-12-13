//! 单轮对话发起前的输入校验、配置解析、工作区工具装配与 `TurnRequest` 构造。

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::Arc;

use agent_core::{
    ApprovalMode, AttachmentContent, AttachmentOrigin, ContentBlock, CredentialStore,
    FileSnapshotRecorder, Hook, LastStepUsage, LocalImageSnapshotRecorder, MAX_IMAGE_FILE_BYTES,
    MAX_IMAGES_PER_MESSAGE, Message, NewAttachment, ReasoningConfig, ReasoningEffort, Role,
    SessionAttachmentRecord, SessionRecord, ShellKind, Storage, Tool, TurnRequest, now_unix_ms,
    validate_new_attachments,
};
use approval_policy::ApprovalPolicyEngine;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use terminal_pty::ResolvedShell;

use crate::approval::{
    RuntimeTrustView, WorkspaceRuntimeServices, build_tools_and_engine_with_runtime_services,
};
use crate::dto::{
    ImageAttachmentInput, IpcError, SendMessageInput, TerminalShellPreferenceDto, to_ipc_error,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::super::ChatRuntime;
use super::super::context_support::{
    ActiveModelSnapshot, resolve_active_profile_and_model_from_store, resolve_initial_last_usage,
    resolve_window_and_anthropic_output,
};
use super::super::image_cache::TurnLocalImageSnapshots;
use super::super::image_hydration::ImageHydrationHook;
use super::super::image_prepare::ProviderImageBudget;
use super::super::progress::LiveModelProgressTracker;
use super::super::registry::RunApprovalContext;
use super::super::session_ops::derive_session_title;
use super::super::snapshot_hook::TurnFileSnapshotHook;

pub(super) struct TurnModelSnapshot {
    pub(super) active: ActiveModelSnapshot,
    pub(super) reasoning_effort: Option<ReasoningEffort>,
    pub(super) max_steps: Option<NonZeroU32>,
    pub(super) auto_compact_enabled: bool,
    pub(super) auto_compact_threshold_percent: u8,
}

const SEND_CONFLICT_MESSAGE: &str = "连接配置在发起对话期间已变更，请重试";

pub(super) struct ValidatedRunPrep {
    pub(super) existing_session_id: Option<String>,
    pub(super) new_session_workspace: Option<String>,
    pub(super) new_session_approval_mode: Option<ApprovalMode>,
    pub(super) terminal_shell: Option<TerminalShellPreferenceDto>,
    pub(super) credentials: Arc<dyn CredentialStore>,
    pub(super) model: TurnModelSnapshot,
    pub(super) new_attachments: Vec<NewAttachment>,
    pub(super) first_attachment_name: Option<String>,
}

pub(super) type WorkspaceBundle = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

pub(super) enum RunSessionTarget<'a> {
    New {
        content: &'a str,
        first_attachment_name: Option<&'a str>,
        has_attachments: bool,
        active_model: &'a str,
        workspace: Option<String>,
        approval_mode: Option<ApprovalMode>,
    },
    Existing,
}

pub(super) struct AssembledRunHooks {
    pub(super) tools: Vec<Arc<dyn Tool>>,
    pub(super) hooks: Vec<Arc<dyn Hook>>,
    pub(super) progress_tracker: LiveModelProgressTracker,
    pub(super) snapshot_hook: Option<Arc<TurnFileSnapshotHook>>,
}

impl ChatRuntime {
    pub(super) async fn validate_send_inputs_and_profile(
        &self,
        input: &SendMessageInput,
    ) -> Result<ValidatedRunPrep, IpcError> {
        if input.content.trim().is_empty() && input.attachments.is_empty() {
            return Err(IpcError::invalid_input("消息内容和图片附件不能同时为空"));
        }
        let (new_attachments, first_attachment_name) =
            parse_and_validate_new_attachments(&input.attachments)?;
        if input.session_id.is_some() && input.workspace_root.is_some() {
            return Err(IpcError::invalid_input(
                "已有会话不能在 send_message 中传入 workspaceRoot，请调用 set_session_workspace",
            ));
        }
        if input.session_id.is_some() && input.approval_mode.is_some() {
            return Err(IpcError::invalid_input(
                "已有会话不能在 send_message 中传入 approvalMode，请调用 set_session_approval_mode",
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
        if active.supports_vision == Some(false) && !new_attachments.is_empty() {
            return Err(IpcError::invalid_input(format!(
                "当前模型 `{}` 不支持视觉输入，请切换至支持视觉的模型后再发送图片",
                active.active_model
            )));
        }

        // 同步读取凭据、经写锁屏障复检连接一致并冻结本轮快照；缺失、冲突或故障时绝不建空会话、不占锁、不发流事件。
        let credentials = self
            .load_verified_profile_credentials(
                &active.active_profile.id,
                &active.active_profile.name,
                &active.active_profile.credential_key(),
                &active.active_connection,
                SEND_CONFLICT_MESSAGE,
            )
            .await?;

        let reasoning_effort = settings_snapshot
            .reasoning_effort
            .map(ReasoningEffort::from);
        let max_steps = settings_snapshot.max_steps.and_then(NonZeroU32::new);
        let terminal_shell = settings_snapshot.terminal_shell;
        Ok(ValidatedRunPrep {
            existing_session_id,
            new_session_workspace,
            new_session_approval_mode: input.approval_mode,
            terminal_shell,
            credentials,
            model: TurnModelSnapshot {
                active,
                reasoning_effort,
                max_steps,
                auto_compact_enabled: settings_snapshot.auto_compact_enabled,
                auto_compact_threshold_percent: settings_snapshot.auto_compact_threshold_percent,
            },
            new_attachments,
            first_attachment_name,
        })
    }

    pub(super) async fn resolve_run_workspace_and_session(
        &self,
        session_id: &str,
        target: RunSessionTarget<'_>,
        policy_snapshot: &PersistentPolicyConfig,
        shell_snapshot: Option<&ResolvedShell>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
        local_image_snapshots: Arc<TurnLocalImageSnapshots>,
    ) -> Result<(Option<String>, ApprovalMode, WorkspaceBundle), IpcError> {
        let services = WorkspaceRuntimeServices {
            snapshot_recorder: Some(snapshot_hook as Arc<dyn FileSnapshotRecorder>),
            local_image_snapshot_recorder: Some(
                local_image_snapshots as Arc<dyn LocalImageSnapshotRecorder>,
            ),
            pty_manager: Some(Arc::clone(self.terminals.pty())),
            exec_log_dir: Some(self.config.session_exec_log_dir(session_id)),
        };
        let build_for = |resolved_ws: Option<&str>, mode: ApprovalMode| {
            let effective_shell_kind =
                resolved_ws.and_then(|_| shell_snapshot.map(|shell| shell.kind));
            let trust = Arc::new(RuntimeTrustView::new(
                session_id.to_owned(),
                resolved_ws.map(str::to_owned),
                effective_shell_kind,
                Arc::clone(self.approvals.session_trust()),
                self.config.policy_handle(),
            ));
            build_tools_and_engine_with_runtime_services(
                resolved_ws,
                mode,
                policy_snapshot,
                trust,
                self.orchestrator.tools(),
                shell_snapshot,
                services,
            )
        };

        match target {
            RunSessionTarget::New {
                content,
                first_attachment_name,
                has_attachments,
                active_model,
                workspace: new_session_workspace,
                approval_mode,
            } => {
                let resolved_mode = approval_mode.unwrap_or(policy_snapshot.default_mode);
                let bundle = build_for(new_session_workspace.as_deref(), resolved_mode)?;
                let now = now_unix_ms();
                let record = SessionRecord {
                    id: session_id.to_owned(),
                    title: derive_session_title(content, first_attachment_name, has_attachments),
                    model: Some(active_model.to_owned()),
                    workspace_root: new_session_workspace.clone(),
                    approval_mode: resolved_mode,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                self.sessions
                    .storage()
                    .create_session(record)
                    .await
                    .map_err(|err| to_ipc_error(&err))?;
                Ok((new_session_workspace, resolved_mode, bundle))
            }
            RunSessionTarget::Existing => {
                // 抢占 Running 槽位后二次读库确认会话存在及最终 workspace_root/approval_mode，消除与并发修改的 TOCTOU。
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
                let resolved_ws = session
                    .workspace_root
                    .as_deref()
                    .map(validate_and_canonicalize_workspace_root)
                    .transpose()?;
                let bundle = build_for(resolved_ws.as_deref(), session.approval_mode)?;
                Ok((resolved_ws, session.approval_mode, bundle))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_run_tools_and_hooks(
        &self,
        session_id: &str,
        run_id: &str,
        resolved_workspace: Option<&str>,
        bundle: WorkspaceBundle,
        policy_snapshot: &PersistentPolicyConfig,
        shell_kind: Option<ShellKind>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
        local_image_snapshots: Arc<TurnLocalImageSnapshots>,
        active: &ActiveModelSnapshot,
    ) -> AssembledRunHooks {
        let (all_tools, policy_engine) = bundle;
        let (canonical_workspace_root, effective_shell_kind, active_snapshot_hook) =
            match resolved_workspace {
                Some(canonical_ws) => (
                    Some(canonical_ws.to_owned()),
                    shell_kind,
                    Some(snapshot_hook),
                ),
                None => (None, None, None),
            };

        let mut run_hooks: Vec<Arc<dyn Hook>> = vec![policy_engine];
        if let Some(ref hook) = active_snapshot_hook {
            run_hooks.push(Arc::clone(hook) as Arc<dyn Hook>);
        }
        let hydration_workspace_root = canonical_workspace_root
            .as_deref()
            .map(std::path::PathBuf::from);
        self.sessions.runs().set_running_approval_context(
            session_id,
            run_id,
            RunApprovalContext {
                canonical_workspace_root,
                shell_kind: effective_shell_kind,
                protected_paths: policy_snapshot.protected_paths.clone(),
            },
        );

        let image_budget = ProviderImageBudget::for_connection(
            active.active_profile.preset,
            active.active_connection.protocol.into(),
        );
        run_hooks.extend(self.orchestrator.hooks().iter().cloned());
        run_hooks.push(Arc::new(ImageHydrationHook::with_caches(
            session_id.to_owned(),
            Arc::clone(self.sessions.storage()),
            active.supports_vision,
            hydration_workspace_root,
            policy_snapshot.protected_paths.clone(),
            image_budget,
            Arc::clone(self.orchestrator.outbound_image_cache()),
            local_image_snapshots,
        )));

        let progress_tracker = LiveModelProgressTracker::new();
        // 固定追加在 run_hooks 末位，确保仅在 context.prepare 与前序 before_model 完成后才启表并捕获改模结果。
        run_hooks.push(progress_tracker.hook());
        AssembledRunHooks {
            tools: all_tools,
            hooks: run_hooks,
            progress_tracker,
            snapshot_hook: active_snapshot_hook,
        }
    }
}

pub(super) async fn load_initial_last_usage(
    storage: &dyn Storage,
    session_id: &str,
    active_model: &str,
    expected_context_fingerprint: &str,
) -> Result<Option<LastStepUsage>, IpcError> {
    let traces = storage
        .load_traces(session_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;
    let compactions = storage
        .load_compactions(session_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;
    Ok(resolve_initial_last_usage(
        &traces,
        active_model,
        expected_context_fingerprint,
        compactions.last(),
    ))
}

pub(super) fn build_turn_request(
    session_id: &str,
    run_id: &str,
    snapshot: TurnModelSnapshot,
    initial_last_usage: Option<LastStepUsage>,
    content: String,
    pre_persisted_user_seq: Option<u64>,
) -> TurnRequest {
    let resolved_window = resolve_window_and_anthropic_output(
        &snapshot.active.active_profile,
        &snapshot.active.active_connection,
        &snapshot.active.active_model,
        snapshot.reasoning_effort,
    );
    let initial_messages = if pre_persisted_user_seq.is_some() {
        Vec::new()
    } else {
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: content }],
        }]
    };
    let mut turn_request = TurnRequest::new(
        session_id.to_owned(),
        snapshot.active.active_model,
        initial_messages,
    );
    turn_request.max_context_tokens = Some(resolved_window.max_context_tokens);
    turn_request.window_tokens_known = Some(resolved_window.window_tokens_known);
    turn_request.reasoning = snapshot
        .reasoning_effort
        .map(|effort| ReasoningConfig { effort });
    turn_request.max_steps = snapshot.max_steps;
    turn_request.max_tokens = resolved_window
        .anthropic_max_output
        .map(|value| u32::try_from(value).unwrap_or(u32::MAX));
    turn_request.auto_compact_enabled = Some(snapshot.auto_compact_enabled);
    turn_request.auto_compact_threshold_percent = Some(snapshot.auto_compact_threshold_percent);
    turn_request.initial_last_usage = initial_last_usage;
    turn_request.pre_persisted_user_seq = pre_persisted_user_seq;
    // Trace 以宿主 run_id 为前缀，流事件信封与落盘 Trace 共用同一运行标识。
    turn_request.run_id = Some(run_id.to_owned());
    turn_request
}

pub(super) fn parse_and_validate_new_attachments(
    inputs: &[ImageAttachmentInput],
) -> Result<(Vec<NewAttachment>, Option<String>), IpcError> {
    if inputs.is_empty() {
        return Ok((Vec::new(), None));
    }
    if inputs.len() > MAX_IMAGES_PER_MESSAGE {
        return Err(IpcError::invalid_input(format!(
            "单条消息最多附带 {MAX_IMAGES_PER_MESSAGE} 张图片"
        )));
    }
    let mut decoded = Vec::with_capacity(inputs.len());
    for item in inputs {
        let trimmed = item.base64_data.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_IMAGE_FILE_BYTES.saturating_mul(2) {
            return Err(IpcError::invalid_input(
                "图片 Base64 数据为空或超出大小限制",
            ));
        }
        let bytes = STANDARD
            .decode(trimmed)
            .map_err(|_| IpcError::invalid_input("图片 Base64 编码格式无效"))?;
        decoded.push(NewAttachment {
            filename: item.filename.clone(),
            media_type: item.media_type.clone(),
            bytes,
        });
    }
    let validated = validate_new_attachments(&decoded).map_err(|err| to_ipc_error(&err))?;
    for (att, meta) in decoded.iter_mut().zip(&validated) {
        att.filename.clone_from(&meta.filename);
        att.media_type.clone_from(&meta.media_type);
    }
    let first_name = validated.first().map(|v| v.filename.clone());
    Ok((decoded, first_name))
}

pub(in crate::runtime) async fn resolve_reattached_attachments(
    storage: &dyn Storage,
    session_id: &str,
    referenced_ids: &[String],
    new_attachment_count: usize,
    supports_vision: Option<bool>,
    active_model: &str,
) -> Result<Vec<SessionAttachmentRecord>, IpcError> {
    if referenced_ids.is_empty() {
        return Ok(Vec::new());
    }
    let budget = MAX_IMAGES_PER_MESSAGE.saturating_sub(new_attachment_count);
    if budget == 0 {
        return Ok(Vec::new());
    }
    let history = storage
        .load_messages(session_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;
    let compactions = storage
        .load_compactions(session_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;
    let session_attachments = storage
        .list_session_attachments(session_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;

    let first_kept_seq = compactions.last().map_or(0, |c| c.first_kept_seq);
    let active_window_ids: HashSet<&str> = history
        .iter()
        .filter(|item| item.seq >= first_kept_seq && item.message.role == Role::User)
        .flat_map(|item| item.message.content.iter())
        .filter_map(|block| match block {
            ContentBlock::ImageRef { attachment_id, .. } => Some(attachment_id.as_str()),
            _ => None,
        })
        .collect();
    let att_by_id: HashMap<&str, &SessionAttachmentRecord> = session_attachments
        .iter()
        .filter(|att| att.origin == AttachmentOrigin::User && att.seq_no.is_some())
        .map(|att| (att.id.as_str(), att))
        .collect();

    let mut seen: HashSet<&str> = HashSet::new();
    let mut reattached = Vec::new();
    for raw_id in referenced_ids {
        let id = raw_id.as_str();
        if !seen.insert(id) || active_window_ids.contains(id) {
            continue;
        }
        if let Some(rec) = att_by_id.get(id) {
            reattached.push((*rec).clone());
            if reattached.len() >= budget {
                break;
            }
        }
    }
    if supports_vision == Some(false) && !reattached.is_empty() {
        for rec in &reattached {
            if matches!(
                storage
                    .load_attachment(session_id, &rec.id)
                    .await
                    .map_err(|err| to_ipc_error(&err))?,
                Some(AttachmentContent::Active { .. })
            ) {
                return Err(IpcError::invalid_input(format!(
                    "当前模型 `{active_model}` 不支持视觉输入，无法回注历史图片，请切换至支持视觉的模型"
                )));
            }
        }
    }
    Ok(reattached)
}

pub(super) fn build_user_attachment_message(
    content: String,
    reattached: &[SessionAttachmentRecord],
    new_records: &[SessionAttachmentRecord],
) -> Message {
    let mut blocks = Vec::with_capacity(reattached.len() + new_records.len() + 1);
    for (rec, is_reattached) in reattached
        .iter()
        .map(|r| (r, true))
        .chain(new_records.iter().map(|r| (r, false)))
    {
        blocks.push(ContentBlock::ImageRef {
            attachment_id: rec.id.clone(),
            seq_no: rec.seq_no.unwrap_or(0),
            filename: rec.filename.clone(),
            media_type: rec.media_type.clone(),
            byte_size: rec.byte_size,
            width: rec.width,
            height: rec.height,
            reattached: is_reattached,
        });
    }
    if !content.trim().is_empty() {
        blocks.push(ContentBlock::Text { text: content });
    }
    Message {
        role: Role::User,
        content: blocks,
    }
}
