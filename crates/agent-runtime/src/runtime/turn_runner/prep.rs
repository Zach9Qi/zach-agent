//! 单轮对话发起前的输入校验、配置解析、工作区工具装配与 `TurnRequest` 构造。

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use agent_core::{
    ActiveSkillReinjection, ApprovalMode, ContentBlock, CredentialStore, FileSnapshotRecorder,
    Hook, LastStepUsage, MAX_IMAGES_PER_MESSAGE, Message, PromptCachePolicy, ReasoningConfig,
    ReasoningEffort, Role, SessionAttachmentRecord, SessionRecord, ShellKind, Storage,
    StoredMessage, SystemPrompt, Tool, TurnRequest, UserAttachmentInput, is_valid_sha256_hex,
    now_unix_ms, validate_user_attachment_inputs,
};
use approval_policy::ApprovalPolicyEngine;
use prompt_kit::{CompiledPrompt, SkillRuntimeBundle, render_turn_runtime_context_delta};
use terminal_pty::ResolvedShell;

use crate::approval::{RuntimeTrustView, WorkspaceRuntimeServices};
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
use super::super::image_export::decode_and_validate_inline_attachment;
use super::super::image_hydration::{ImageHydrationHook, PreloadedStep0Images};
use super::super::image_prepare::ProviderImageBudget;
use super::super::progress::LiveModelProgressTracker;
use super::super::prompt_ops::{
    ActiveSkillSessionSource, CompiledToolsetBundle, normalize_optional_preset_id,
};
use super::super::registry::RunApprovalContext;
use super::super::session_ops::derive_session_title;
use super::super::skill_state::validate_and_normalize_explicit_skills;
use super::super::snapshot_hook::TurnFileSnapshotHook;

pub(super) struct TurnModelSnapshot {
    pub(super) active: ActiveModelSnapshot,
    pub(super) reasoning_effort: Option<ReasoningEffort>,
    pub(super) max_steps: Option<NonZeroU32>,
    pub(super) auto_compact_enabled: bool,
    pub(super) auto_compact_threshold_percent: u8,
    pub(super) extended_prompt_cache_ttl: bool,
}

const SEND_CONFLICT_MESSAGE: &str = "连接配置在发起对话期间已变更，请重试";

pub(super) struct ActiveTurnConfig {
    pub(super) external_instructions_enabled: bool,
    pub(super) terminal_shell: Option<TerminalShellPreferenceDto>,
    pub(super) credentials: Arc<dyn CredentialStore>,
    pub(super) model: TurnModelSnapshot,
    pub(super) default_preset_id: Option<String>,
}

pub(super) struct ValidatedRunPrep {
    pub(super) existing_session_id: Option<String>,
    pub(super) new_session_workspace: Option<String>,
    pub(super) new_session_approval_mode: Option<ApprovalMode>,
    pub(super) requested_preset_id: Option<String>,
    pub(super) new_session_preset_id: Option<String>,
    pub(super) config: ActiveTurnConfig,
    pub(super) new_attachments: Vec<UserAttachmentInput>,
    pub(super) explicit_skills: Vec<String>,
}

pub(super) type WorkspaceBundle = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

pub(super) struct ResolvedTurnContext {
    pub(super) workspace_root: Option<String>,
    pub(super) approval_mode: ApprovalMode,
    pub(super) preset_id: Option<String>,
    pub(super) compiled: CompiledPrompt,
    pub(super) bundle: WorkspaceBundle,
    pub(super) skill_bundle: Option<SkillRuntimeBundle>,
    pub(super) initial_active_skill_ids: Vec<String>,
    pub(super) authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
    pub(super) turn_runtime_context_delta: Option<String>,
}

pub(super) enum RunSessionTarget<'a> {
    New {
        content: &'a str,
        has_attachments: bool,
        active_model: &'a str,
        workspace: Option<String>,
        approval_mode: Option<ApprovalMode>,
        preset_id: Option<String>,
    },
    Existing {
        requested_preset_id: Option<String>,
    },
}

pub(super) struct HydrationHookConfig {
    pub(super) supports_vision: Option<bool>,
    pub(super) budget: ProviderImageBudget,
    pub(super) step0_preloaded: PreloadedStep0Images,
}

pub(super) struct AssembledRunHooks {
    pub(super) tools: Vec<Arc<dyn Tool>>,
    pub(super) hooks: Vec<Arc<dyn Hook>>,
    pub(super) progress_tracker: LiveModelProgressTracker,
    pub(super) snapshot_hook: Option<Arc<TurnFileSnapshotHook>>,
}

impl ChatRuntime {
    /// 统一读取当前服务商/偏好快照并验证凭据一致（`send_message` 与 `resume_session` 共用）。
    pub(super) async fn load_active_turn_config(
        &self,
        has_new_attachments: bool,
    ) -> Result<ActiveTurnConfig, IpcError> {
        let providers_snapshot = self.config.providers_snapshot();
        let settings_snapshot = self.config.settings_snapshot();
        let active = resolve_active_profile_and_model_from_store(&providers_snapshot)?;
        if active.supports_vision == Some(false) && has_new_attachments {
            return Err(IpcError::invalid_input(format!(
                "当前模型 `{}` 不支持视觉输入，请切换至支持视觉的模型后再发送图片",
                active.active_model
            )));
        }
        let credentials = self
            .load_verified_profile_credentials(
                &active.active_profile.id,
                &active.active_profile.name,
                &active.active_profile.credential_key(),
                &active.active_connection,
                SEND_CONFLICT_MESSAGE,
            )
            .await?;
        let reasoning_effort = self
            .config
            .runtime_reasoning_effort()
            .map(ReasoningEffort::from);
        let max_steps = settings_snapshot.max_steps.and_then(NonZeroU32::new);
        Ok(ActiveTurnConfig {
            external_instructions_enabled: settings_snapshot.external_instructions_enabled,
            terminal_shell: settings_snapshot.terminal_shell,
            credentials,
            default_preset_id: settings_snapshot.default_preset_id,
            model: TurnModelSnapshot {
                active,
                reasoning_effort,
                max_steps,
                auto_compact_enabled: settings_snapshot.auto_compact_enabled,
                auto_compact_threshold_percent: settings_snapshot.auto_compact_threshold_percent,
                extended_prompt_cache_ttl: settings_snapshot.extended_prompt_cache_ttl,
            },
        })
    }

    pub(super) async fn validate_send_inputs_and_profile(
        &self,
        input: &SendMessageInput,
    ) -> Result<ValidatedRunPrep, IpcError> {
        if input.content.trim().is_empty() && input.attachments.is_empty() {
            return Err(IpcError::invalid_input("消息内容和图片附件不能同时为空"));
        }
        let new_attachments = parse_and_validate_new_attachments(&input.attachments)?;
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

        let requested_preset_id = normalize_optional_preset_id(input.preset_id.as_deref())?;
        let explicit_skills = validate_and_normalize_explicit_skills(&input.explicit_skills)?;

        let existing_session_id = match input.session_id.as_ref() {
            Some(raw) => {
                if raw.trim().is_empty() {
                    return Err(IpcError::invalid_input("sessionId 不能为空白"));
                }
                let Some(found) = self
                    .sessions
                    .storage()
                    .get_session(raw)
                    .await
                    .map_err(|err| to_ipc_error(&err))?
                else {
                    return Err(IpcError::invalid_input(format!("会话 `{raw}` 不存在")));
                };
                if let Some(ref req_preset) = requested_preset_id
                    && found.preset_id.as_deref() != Some(req_preset.as_str())
                {
                    return Err(IpcError::invalid_input(
                        "已有会话不能在 send_message 中传入不同的 presetId，请调用 set_session_preset",
                    ));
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

        let config = self
            .load_active_turn_config(!new_attachments.is_empty())
            .await?;
        let new_session_preset_id = requested_preset_id
            .clone()
            .or_else(|| config.default_preset_id.clone());
        Ok(ValidatedRunPrep {
            existing_session_id,
            new_session_workspace,
            new_session_approval_mode: input.approval_mode,
            requested_preset_id,
            new_session_preset_id,
            config,
            new_attachments,
            explicit_skills,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_turn_toolset_bundle(
        &self,
        session_id: &str,
        resolved_ws: Option<&str>,
        mode: ApprovalMode,
        preset_id: Option<&str>,
        policy_snapshot: &PersistentPolicyConfig,
        external_instructions_enabled: bool,
        shell_snapshot: Option<&ResolvedShell>,
        services: WorkspaceRuntimeServices,
        skill_source: ActiveSkillSessionSource<'_>,
    ) -> Result<CompiledToolsetBundle, IpcError> {
        let effective_shell_kind = resolved_ws.and_then(|_| shell_snapshot.map(|shell| shell.kind));
        let trust = Arc::new(RuntimeTrustView::new(
            session_id.to_owned(),
            resolved_ws.map(str::to_owned),
            effective_shell_kind,
            Arc::clone(self.approvals.session_trust()),
            self.config.policy_handle(),
        ));
        self.compile_prompt_and_bundle(
            preset_id,
            resolved_ws,
            mode,
            policy_snapshot,
            external_instructions_enabled,
            shell_snapshot,
            trust,
            services,
            skill_source,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn resolve_run_workspace_and_session(
        &self,
        session_id: &str,
        target: RunSessionTarget<'_>,
        explicit_skills: &[String],
        policy_snapshot: &PersistentPolicyConfig,
        external_instructions_enabled: bool,
        shell_snapshot: Option<&ResolvedShell>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
    ) -> Result<ResolvedTurnContext, IpcError> {
        let services = WorkspaceRuntimeServices {
            snapshot_recorder: Some(snapshot_hook as Arc<dyn FileSnapshotRecorder>),
            pty_manager: Some(Arc::clone(self.terminals.pty())),
            exec_log_dir: Some(self.config.session_exec_log_dir(session_id)),
        };

        let (workspace_root, approval_mode, preset_id, compiled_bundle, turn_runtime_context_delta) =
            match target {
                RunSessionTarget::New {
                    content,
                    has_attachments,
                    active_model,
                    workspace: new_session_workspace,
                    approval_mode,
                    preset_id,
                } => {
                    let resolved_mode = approval_mode.unwrap_or(policy_snapshot.default_mode);
                    let compiled_bundle = self.build_turn_toolset_bundle(
                        session_id,
                        new_session_workspace.as_deref(),
                        resolved_mode,
                        preset_id.as_deref(),
                        policy_snapshot,
                        external_instructions_enabled,
                        shell_snapshot,
                        services,
                        ActiveSkillSessionSource {
                            explicit_skills,
                            latest_compaction: None,
                            history: &[],
                            preload_all_authorized_contents: true,
                        },
                    )?;
                    let delta = render_turn_runtime_context_delta(
                        &compiled_bundle.compiled.turn_context,
                        &[],
                    );
                    let now = now_unix_ms();
                    let record = SessionRecord {
                        id: session_id.to_owned(),
                        title: derive_session_title(content, has_attachments),
                        model: Some(active_model.to_owned()),
                        workspace_root: new_session_workspace.clone(),
                        approval_mode: resolved_mode,
                        preset_id: preset_id.clone(),
                        created_at_ms: now,
                        updated_at_ms: now,
                    };
                    self.sessions
                        .storage()
                        .create_session(record)
                        .await
                        .map_err(|err| to_ipc_error(&err))?;
                    (
                        new_session_workspace,
                        resolved_mode,
                        preset_id,
                        compiled_bundle,
                        delta,
                    )
                }
                RunSessionTarget::Existing {
                    requested_preset_id,
                } => {
                    // 抢占 Running 槽位后二次读库确认会话存在及最终 workspace_root/approval_mode/preset_id，消除与并发修改的 TOCTOU。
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
                    if let Some(ref req_preset) = requested_preset_id
                        && session.preset_id.as_deref() != Some(req_preset.as_str())
                    {
                        return Err(IpcError::invalid_input(
                            "已有会话不能在 send_message 中传入不同的 presetId，请调用 set_session_preset",
                        ));
                    }
                    let messages = self
                        .sessions
                        .storage()
                        .load_messages(session_id)
                        .await
                        .map_err(|err| to_ipc_error(&err))?;
                    let compactions = self
                        .sessions
                        .storage()
                        .load_compactions(session_id)
                        .await
                        .map_err(|err| to_ipc_error(&err))?;
                    let resolved_ws = session
                        .workspace_root
                        .as_deref()
                        .map(validate_and_canonicalize_workspace_root)
                        .transpose()?;
                    let compiled_bundle = self.build_turn_toolset_bundle(
                        session_id,
                        resolved_ws.as_deref(),
                        session.approval_mode,
                        session.preset_id.as_deref(),
                        policy_snapshot,
                        external_instructions_enabled,
                        shell_snapshot,
                        services,
                        ActiveSkillSessionSource {
                            explicit_skills,
                            latest_compaction: compactions.last(),
                            history: &messages,
                            preload_all_authorized_contents: true,
                        },
                    )?;
                    let active_messages =
                        extract_active_history_messages(&messages, compactions.last());
                    let delta = render_turn_runtime_context_delta(
                        &compiled_bundle.compiled.turn_context,
                        &active_messages,
                    );
                    (
                        resolved_ws,
                        session.approval_mode,
                        session.preset_id,
                        compiled_bundle,
                        delta,
                    )
                }
            };

        Ok(ResolvedTurnContext {
            workspace_root,
            approval_mode,
            preset_id,
            compiled: compiled_bundle.compiled,
            bundle: (compiled_bundle.tools, compiled_bundle.engine),
            skill_bundle: compiled_bundle.skill_bundle,
            initial_active_skill_ids: compiled_bundle.initial_active_skill_ids,
            authorized_skill_contents: compiled_bundle.authorized_skill_contents,
            turn_runtime_context_delta,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_run_tools_and_hooks(
        &self,
        session_id: &str,
        run_id: &str,
        resolved_workspace: Option<&str>,
        bundle: WorkspaceBundle,
        skill_bundle: Option<SkillRuntimeBundle>,
        policy_snapshot: &PersistentPolicyConfig,
        shell_kind: Option<ShellKind>,
        snapshot_hook: Arc<TurnFileSnapshotHook>,
        hydration: HydrationHookConfig,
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
        if let Some(bundle) = skill_bundle {
            // 与 ApprovalPolicyEngine 并存，依赖 AgentRuntime 的 `Deny > RequireApproval > Allow` 收紧工具边界。
            run_hooks.push(bundle.hook());
        }
        if let Some(ref hook) = active_snapshot_hook {
            run_hooks.push(Arc::clone(hook) as Arc<dyn Hook>);
        }
        self.sessions.runs().set_running_approval_context(
            session_id,
            run_id,
            RunApprovalContext {
                canonical_workspace_root,
                shell_kind: effective_shell_kind,
                protected_paths: policy_snapshot.protected_paths.clone(),
            },
        );

        run_hooks.extend(self.orchestrator.hooks().iter().cloned());
        run_hooks.push(Arc::new(ImageHydrationHook::with_preloaded(
            Arc::clone(self.sessions.storage()),
            hydration.supports_vision,
            hydration.budget,
            hydration.step0_preloaded,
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

fn extract_active_history_messages(
    messages: &[StoredMessage],
    latest_compaction: Option<&agent_core::CompactionRecord>,
) -> Vec<Message> {
    let min_kept_seq = latest_compaction.map_or(0, |cp| cp.first_kept_seq);
    let mut kept: Vec<&StoredMessage> = messages.iter().filter(|m| m.seq >= min_kept_seq).collect();
    kept.sort_by_key(|m| m.seq);
    kept.into_iter().map(|m| m.message.clone()).collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_turn_request(
    session_id: &str,
    run_id: &str,
    snapshot: TurnModelSnapshot,
    system: Option<SystemPrompt>,
    initial_last_usage: Option<LastStepUsage>,
    content: String,
    turn_runtime_context: Option<String>,
    pre_persisted_user_seq: Option<u64>,
    initial_active_skill_ids: Vec<String>,
    authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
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
        let mut blocks = vec![ContentBlock::Text { text: content }];
        if let Some(rt_text) = turn_runtime_context {
            blocks.push(ContentBlock::RuntimeContext { text: rt_text });
        }
        vec![Message {
            role: Role::User,
            content: blocks,
        }]
    };
    let mut turn_request = TurnRequest::new(
        session_id.to_owned(),
        snapshot.active.active_model,
        initial_messages,
    );
    turn_request.system = system;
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
    turn_request.initial_active_skill_ids = initial_active_skill_ids;
    turn_request.authorized_skill_contents = authorized_skill_contents;
    turn_request.cache_policy =
        PromptCachePolicy::from_extended_ttl(snapshot.extended_prompt_cache_ttl);
    // Trace 以宿主 run_id 为前缀，流事件信封与落盘 Trace 共用同一运行标识。
    turn_request.run_id = Some(run_id.to_owned());
    turn_request
}

pub(super) fn parse_and_validate_new_attachments(
    inputs: &[ImageAttachmentInput],
) -> Result<Vec<UserAttachmentInput>, IpcError> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    if inputs.len() > MAX_IMAGES_PER_MESSAGE {
        return Err(IpcError::invalid_input(format!(
            "单条消息最多附带 {MAX_IMAGES_PER_MESSAGE} 张图片"
        )));
    }
    let mut parsed = Vec::with_capacity(inputs.len());
    for item in inputs {
        match item {
            ImageAttachmentInput::BlobRef { sha256 } => {
                if !is_valid_sha256_hex(sha256) {
                    return Err(IpcError::invalid_input("图片附件引用 SHA-256 格式无效"));
                }
                parsed.push(UserAttachmentInput::BlobRef {
                    sha256: sha256.clone(),
                });
            }
            ImageAttachmentInput::Inline {
                media_type,
                base64_data,
            } => {
                let (att, _validated) =
                    decode_and_validate_inline_attachment(media_type, base64_data)?;
                parsed.push(UserAttachmentInput::Inline(att));
            }
        }
    }
    validate_user_attachment_inputs(&parsed).map_err(|err| to_ipc_error(&err))?;
    Ok(parsed)
}

pub(super) fn build_user_attachment_message(
    content: String,
    new_records: &[SessionAttachmentRecord],
    turn_runtime_context: Option<String>,
) -> Message {
    let mut blocks = Vec::with_capacity(new_records.len() + 2);
    for rec in new_records {
        blocks.push(ContentBlock::ImageRef {
            sha256: rec.sha256.clone(),
            media_type: rec.media_type.clone(),
            byte_size: rec.byte_size,
            width: rec.width,
            height: rec.height,
        });
    }
    if !content.trim().is_empty() {
        blocks.push(ContentBlock::Text { text: content });
    }
    if let Some(rt_text) = turn_runtime_context {
        blocks.push(ContentBlock::RuntimeContext { text: rt_text });
    }
    Message {
        role: Role::User,
        content: blocks,
    }
}
