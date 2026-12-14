//! 提示词编译、共享工具集收窄、角色预设切换与生效预览查询（ADR-0032 第 2、3、5 节）。

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    ActiveSkillReinjection, ApprovalMode, CompactionRecord, ProtocolKind, StoredMessage, Tool,
    ToolDefinition, compute_context_fingerprint, estimate_text_tokens, validate_optional_preset_id,
};
use approval_policy::{ApprovalPolicyEngine, NoopTrustLookup, TrustLookup};
use prompt_kit::{
    AssetSource, CompilePromptInput, CompiledPrompt, DiagnosticSeverity, EffectivePromptBreakdown,
    LoadedPromptSource, PresetSpec, PromptCompiler, PromptDiagnostic, PromptLayer,
    SkillCompileOptions, SkillRuntimeBundle, discover_presets,
};
use terminal_pty::ResolvedShell;

use crate::approval::{WorkspaceRuntimeServices, build_tools_and_engine_with_runtime_services};
use crate::dto::{
    EffectivePromptPreviewDto, GetEffectivePromptPreviewInput, IpcError, ListPresetsResultDto,
    PresetSummaryDto, PromptAssetScopeDto, PromptDiagnosticDto, PromptDiagnosticSeverityDto,
    PromptLayerDto, PromptSegmentKindDto, PromptSegmentPreviewDto, PromptSourceDto,
    ReasoningEffortDto, SessionSummaryDto, SetSessionPresetInput, SystemPromptBreakdownDto,
    TerminalShellPreferenceDto, redact_sensitive_text, to_ipc_error,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;
use super::context_support::resolve_active_profile_and_model_from_store;
use super::skill_state::{
    collect_authorized_skill_contents, derive_authorized_active_skill_ids,
    skill_spec_to_summary_dto,
};

pub(super) struct CompiledToolsetBundle {
    pub(super) compiled: CompiledPrompt,
    pub(super) workspace_trusted: bool,
    pub(super) tools: Vec<Arc<dyn Tool>>,
    pub(super) engine: Arc<ApprovalPolicyEngine>,
    pub(super) skill_bundle: Option<SkillRuntimeBundle>,
    pub(super) initial_active_skill_ids: Vec<String>,
    pub(super) authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
}

#[derive(Default)]
pub(super) struct ActiveSkillSessionSource<'a> {
    pub(super) explicit_skills: &'a [String],
    pub(super) latest_compaction: Option<&'a CompactionRecord>,
    pub(super) history: &'a [StoredMessage],
    pub(super) preload_all_authorized_contents: bool,
}

pub(super) struct SessionPromptToolSnapshot {
    pub(super) compiled: CompiledPrompt,
    pub(super) workspace_trusted: bool,
    pub(super) external_instructions_enabled: bool,
    pub(super) canonical_workspace: Option<String>,
    pub(super) tools: Vec<ToolDefinition>,
}

struct PreviewTargetContext {
    requested_preset_id: Option<String>,
    canonical_workspace: Option<String>,
    approval_mode: ApprovalMode,
}

pub(super) fn normalize_optional_preset_id(raw: Option<&str>) -> Result<Option<String>, IpcError> {
    validate_optional_preset_id(raw).map_err(|err| to_ipc_error(&err))?;
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.contains('/') || trimmed.contains('\\') {
                return Err(IpcError::invalid_input("presetId 不能包含路径分隔符"));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

/// 按预设 `allowed_tools` 对当前已装配工具集做严格交集收窄（保留随技能快照装配的受控技能工具）。
pub(super) fn filter_tools_by_preset(
    tools: &mut Vec<Arc<dyn Tool>>,
    compiled: &CompiledPrompt,
    skill_tool_names: &HashSet<String>,
) {
    let Some(whitelist) = compiled
        .effective_preset
        .as_ref()
        .and_then(|preset| preset.allowed_tools.as_ref())
    else {
        return;
    };
    tools.retain(|tool| {
        let name = tool.definition().name;
        skill_tool_names.contains(&name) || whitelist.iter().any(|allowed| allowed == &name)
    });
}

impl ChatRuntime {
    /// 列出全部已启用的角色预设及当前全局默认预设 ID。
    #[must_use]
    pub fn list_presets(&self) -> ListPresetsResultDto {
        let settings = self.config.settings_snapshot();
        let report = discover_presets(Some(self.config.config_dir()));
        let presets = report
            .presets
            .into_iter()
            .filter(|preset| preset.enabled)
            .map(preset_spec_to_dto)
            .collect();
        ListPresetsResultDto {
            default_preset_id: settings.default_preset_id,
            presets,
        }
    }

    /// 切换空/闲置会话的角色预设（传入 `None` 清空回通用 L0）；运行中会话拒绝变更。
    pub async fn set_session_preset(
        &self,
        input: SetSessionPresetInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let normalized = normalize_optional_preset_id(input.preset_id.as_deref())?;
        let _guard = self
            .sessions
            .runs()
            .try_acquire_preset_update(&input.session_id)?;
        if let Some(ref target_id) = normalized {
            let report = discover_presets(Some(self.config.config_dir()));
            if !report
                .presets
                .iter()
                .any(|preset| preset.enabled && preset.id == *target_id)
            {
                return Err(IpcError::invalid_input(format!(
                    "角色预设 `{target_id}` 不存在或未启用"
                )));
            }
        }
        let Some(updated) = self
            .sessions
            .storage()
            .update_session_preset(&input.session_id, normalized.as_deref())
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let cost = self
            .sessions
            .storage()
            .load_session_cost_micro_usd(&updated.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(SessionSummaryDto::from_record_with_cost(
            updated, false, cost,
        ))
    }

    /// 只读计算会话或草稿上下文的生效提示词分段、来源清单、按层估算 Token、收窄后工具集与全部诊断。
    pub async fn get_effective_prompt_preview(
        &self,
        input: GetEffectivePromptPreviewInput,
    ) -> Result<EffectivePromptPreviewDto, IpcError> {
        let policy = self.config.policy_snapshot();
        let settings = self.config.settings_snapshot();
        let providers = self.config.providers_snapshot();

        let target = self.resolve_preview_target(input, &policy).await?;
        let snapshot = self
            .compile_read_only_prompt_and_tools(
                target.requested_preset_id.as_deref(),
                target.canonical_workspace.as_deref(),
                target.approval_mode,
                &policy,
                settings.external_instructions_enabled,
                settings.terminal_shell,
            )
            .await;

        let context_fingerprint = resolve_active_profile_and_model_from_store(&providers)
            .ok()
            .map(|active| {
                let protocol: ProtocolKind = active.active_connection.protocol.into();
                compute_context_fingerprint(
                    protocol,
                    Some(&snapshot.compiled.system),
                    &snapshot.tools,
                )
            });

        Ok(build_effective_prompt_preview_dto(
            snapshot,
            target.approval_mode,
            context_fingerprint,
        ))
    }

    async fn resolve_preview_target(
        &self,
        input: GetEffectivePromptPreviewInput,
        policy: &PersistentPolicyConfig,
    ) -> Result<PreviewTargetContext, IpcError> {
        if let Some(session_id) = input.session_id {
            if session_id.trim().is_empty() {
                return Err(IpcError::invalid_input("sessionId 不能为空白"));
            }
            if input.preset_id.is_some()
                || input.workspace_root.is_some()
                || input.approval_mode.is_some()
            {
                return Err(IpcError::invalid_input(
                    "传入 sessionId 预览已有会话时不能同时传入 presetId/workspaceRoot/approvalMode",
                ));
            }
            let Some(session) = self
                .sessions
                .storage()
                .get_session(&session_id)
                .await
                .map_err(|err| to_ipc_error(&err))?
            else {
                return Err(IpcError::invalid_input(format!(
                    "会话 `{session_id}` 不存在"
                )));
            };
            let canonical_workspace = session
                .workspace_root
                .as_deref()
                .and_then(|raw| validate_and_canonicalize_workspace_root(raw).ok());
            return Ok(PreviewTargetContext {
                requested_preset_id: session.preset_id,
                canonical_workspace,
                approval_mode: session.approval_mode,
            });
        }

        let requested_preset_id = normalize_optional_preset_id(input.preset_id.as_deref())?;
        let canonical_workspace = input
            .workspace_root
            .as_deref()
            .map(validate_and_canonicalize_workspace_root)
            .transpose()?;
        Ok(PreviewTargetContext {
            requested_preset_id,
            canonical_workspace,
            approval_mode: input.approval_mode.unwrap_or(policy.default_mode),
        })
    }

    /// `turn_runner/prep`、`context_support`、`compact_ops` 与预览共用的提示词编译 + 技能/工具集装配入口。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile_prompt_and_bundle(
        &self,
        preset_id: Option<&str>,
        canonical_workspace: Option<&str>,
        approval_mode: ApprovalMode,
        policy: &PersistentPolicyConfig,
        external_instructions_enabled: bool,
        shell: Option<&ResolvedShell>,
        trust: Arc<dyn TrustLookup>,
        services: WorkspaceRuntimeServices,
        skill_source: ActiveSkillSessionSource<'_>,
    ) -> Result<CompiledToolsetBundle, IpcError> {
        let workspace_trusted =
            canonical_workspace.is_some_and(|ws| policy.is_workspace_content_trusted(ws));
        let (mut base_tools, base_engine) = build_tools_and_engine_with_runtime_services(
            canonical_workspace,
            approval_mode,
            policy,
            Arc::clone(&trust),
            self.orchestrator.tools(),
            shell,
            services.clone(),
        )?;
        let available_tools: Vec<String> = base_tools
            .iter()
            .map(|tool| tool.definition().name)
            .collect();
        let compiled = PromptCompiler::compile_with_skills(
            &CompilePromptInput {
                app_config_dir: Some(self.config.config_dir().to_path_buf()),
                preset_id: preset_id.map(str::to_owned),
                workspace_root: canonical_workspace.map(PathBuf::from),
                workspace_trusted,
                external_instructions_enabled,
                approval_mode,
                local_date: None,
            },
            &SkillCompileOptions {
                available_tools,
                explicit_skills: skill_source.explicit_skills.to_vec(),
            },
        );
        if compiled.skills.is_empty() {
            filter_tools_by_preset(&mut base_tools, &compiled, &HashSet::new());
            return Ok(CompiledToolsetBundle {
                compiled,
                workspace_trusted,
                tools: base_tools,
                engine: base_engine,
                skill_bundle: None,
                initial_active_skill_ids: Vec::new(),
                authorized_skill_contents: BTreeMap::new(),
            });
        }

        let initial_active_skill_ids = derive_authorized_active_skill_ids(
            &compiled.skills,
            skill_source.latest_compaction,
            skill_source.history,
        );
        let authorized_skill_contents = if skill_source.preload_all_authorized_contents {
            collect_authorized_skill_contents(&compiled.skills, None)
        } else {
            BTreeMap::new()
        };
        let skill_bundle = SkillRuntimeBundle::new(
            compiled.skills.clone(),
            initial_active_skill_ids.clone(),
            skill_source.explicit_skills.to_vec(),
        );
        let skill_tools = skill_bundle.tools();
        let skill_tool_names: HashSet<String> =
            skill_tools.iter().map(|t| t.definition().name).collect();
        let mut combined_extra: Vec<Arc<dyn Tool>> =
            Vec::with_capacity(self.orchestrator.tools().len() + skill_tools.len());
        combined_extra.extend(self.orchestrator.tools().iter().cloned());
        combined_extra.extend(skill_tools);
        let (mut tools, engine) = build_tools_and_engine_with_runtime_services(
            canonical_workspace,
            approval_mode,
            policy,
            trust,
            &combined_extra,
            shell,
            services,
        )?;
        filter_tools_by_preset(&mut tools, &compiled, &skill_tool_names);
        Ok(CompiledToolsetBundle {
            compiled,
            workspace_trusted,
            tools,
            engine,
            skill_bundle: Some(skill_bundle),
            initial_active_skill_ids,
            authorized_skill_contents,
        })
    }

    /// 只读编译会话提示词并解析收窄后的 `ToolDefinition` 清单，供上下文预算、压缩与生效预览共用。
    pub(super) async fn compile_read_only_prompt_and_tools(
        &self,
        preset_id: Option<&str>,
        canonical_workspace: Option<&str>,
        approval_mode: ApprovalMode,
        policy: &PersistentPolicyConfig,
        external_instructions_enabled: bool,
        terminal_shell: Option<TerminalShellPreferenceDto>,
    ) -> SessionPromptToolSnapshot {
        let shell = self
            .terminals
            .resolve_turn_shell_snapshot(terminal_shell)
            .await
            .ok()
            .flatten();
        let services = WorkspaceRuntimeServices {
            pty_manager: Some(Arc::clone(self.terminals.pty())),
            ..WorkspaceRuntimeServices::default()
        };
        if let Ok(bundle) = self.compile_prompt_and_bundle(
            preset_id,
            canonical_workspace,
            approval_mode,
            policy,
            external_instructions_enabled,
            shell.as_ref(),
            Arc::new(NoopTrustLookup),
            services,
            ActiveSkillSessionSource::default(),
        ) {
            let tools = bundle
                .tools
                .into_iter()
                .map(|tool| tool.definition())
                .collect();
            return SessionPromptToolSnapshot {
                compiled: bundle.compiled,
                workspace_trusted: bundle.workspace_trusted,
                external_instructions_enabled,
                canonical_workspace: canonical_workspace.map(str::to_owned),
                tools,
            };
        }
        // 工作区路径极端失效时按无工作区只读降级，确保 `workspace_trusted == false` 且不暴露文件/终端工具。
        let fallback_bundle = self
            .compile_prompt_and_bundle(
                preset_id,
                None,
                approval_mode,
                policy,
                external_instructions_enabled,
                None,
                Arc::new(NoopTrustLookup),
                WorkspaceRuntimeServices {
                    pty_manager: Some(Arc::clone(self.terminals.pty())),
                    ..WorkspaceRuntimeServices::default()
                },
                ActiveSkillSessionSource::default(),
            )
            .expect("无工作区只读提示词与工具装配不应失败");
        let tools = fallback_bundle
            .tools
            .into_iter()
            .map(|tool| tool.definition())
            .collect();
        SessionPromptToolSnapshot {
            compiled: fallback_bundle.compiled,
            workspace_trusted: false,
            external_instructions_enabled,
            canonical_workspace: None,
            tools,
        }
    }
}

pub(super) fn asset_source_to_scope(source: AssetSource) -> PromptAssetScopeDto {
    match source {
        AssetSource::Builtin => PromptAssetScopeDto::Builtin,
        AssetSource::UserGlobal => PromptAssetScopeDto::Global,
        AssetSource::Workspace => PromptAssetScopeDto::Workspace,
        AssetSource::CapabilityPack { .. } => PromptAssetScopeDto::CapabilityPack,
    }
}

fn preset_spec_to_dto(spec: PresetSpec) -> PresetSummaryDto {
    PresetSummaryDto {
        id: spec.id,
        name: spec.name,
        description: spec.description,
        scope: asset_source_to_scope(spec.source),
        readonly: spec.readonly,
        default_model: spec.default_model,
        default_reasoning_effort: spec.default_reasoning_effort.map(ReasoningEffortDto::from),
        default_approval_mode: spec.default_approval_mode,
        allowed_tools: spec.allowed_tools,
        allowed_skills: spec.allowed_skills,
    }
}

fn prompt_layer_to_dto(layer: PromptLayer) -> PromptLayerDto {
    match layer {
        PromptLayer::CoreL0 => PromptLayerDto::CoreL0,
        PromptLayer::PresetL1 => PromptLayerDto::PresetL1,
        PromptLayer::ProfileL1 => PromptLayerDto::ProfileL1,
        PromptLayer::GlobalRulesL1 => PromptLayerDto::GlobalRulesL1,
        PromptLayer::WorkspaceRulesL2 => PromptLayerDto::WorkspaceRulesL2,
        PromptLayer::SkillIndexL1 => PromptLayerDto::SkillIndexL1,
        PromptLayer::DynamicL3 => PromptLayerDto::DynamicL3,
    }
}

fn source_to_dto(source: LoadedPromptSource) -> PromptSourceDto {
    PromptSourceDto {
        layer: prompt_layer_to_dto(source.layer),
        scope: asset_source_to_scope(source.source),
        source_path: source.source_path,
        original_bytes: source.original_bytes,
        kept_bytes: source.kept_bytes,
        truncated: source.truncated,
    }
}

fn diagnostic_to_dto(diag: PromptDiagnostic) -> PromptDiagnosticDto {
    let severity = match diag.severity {
        DiagnosticSeverity::Info => PromptDiagnosticSeverityDto::Info,
        DiagnosticSeverity::Warning => PromptDiagnosticSeverityDto::Warning,
        DiagnosticSeverity::Error => PromptDiagnosticSeverityDto::Error,
    };
    PromptDiagnosticDto {
        code: diag.code,
        severity,
        message: redact_sensitive_text(&diag.message),
        source_path: diag.source_path,
        original_bytes: diag.original_bytes,
        kept_bytes: diag.kept_bytes,
    }
}

fn breakdown_to_dto(breakdown: EffectivePromptBreakdown) -> SystemPromptBreakdownDto {
    SystemPromptBreakdownDto {
        l0_core_tokens: breakdown.l0_core_tokens,
        preset_tokens: breakdown.preset_tokens,
        profile_tokens: breakdown.profile_tokens,
        global_rules_tokens: breakdown.global_rules_tokens,
        workspace_rules_tokens: breakdown.workspace_rules_tokens,
        skill_index_tokens: breakdown.skill_index_tokens,
        dynamic_tail_tokens: breakdown.dynamic_tail_tokens,
        total_tokens: breakdown.total_tokens(),
    }
}

fn build_segment_preview(
    kind: PromptSegmentKindDto,
    text: Option<String>,
    blocks: &[String],
) -> PromptSegmentPreviewDto {
    let text = text.unwrap_or_default();
    let estimated_tokens = if text.is_empty() {
        0
    } else {
        estimate_text_tokens(&text)
    };
    let block_count = u32::try_from(
        blocks
            .iter()
            .filter(|block| !block.trim().is_empty())
            .count(),
    )
    .unwrap_or(u32::MAX);
    PromptSegmentPreviewDto {
        kind,
        text,
        estimated_tokens,
        block_count,
    }
}

fn build_effective_prompt_preview_dto(
    snapshot: SessionPromptToolSnapshot,
    approval_mode: ApprovalMode,
    context_fingerprint: Option<String>,
) -> EffectivePromptPreviewDto {
    let compiled = snapshot.compiled;
    let segments = vec![
        build_segment_preview(
            PromptSegmentKindDto::Static,
            compiled.system.static_text(),
            &compiled.system.static_blocks,
        ),
        build_segment_preview(
            PromptSegmentKindDto::Session,
            compiled.system.session_text(),
            &compiled.system.session_blocks,
        ),
        build_segment_preview(
            PromptSegmentKindDto::Dynamic,
            compiled.system.dynamic_text(),
            &compiled.system.dynamic_tail,
        ),
    ];
    let effective_tools = snapshot.tools.into_iter().map(|def| def.name).collect();
    let skill_index = compiled
        .skills
        .iter()
        .map(skill_spec_to_summary_dto)
        .collect();
    EffectivePromptPreviewDto {
        cache_key: compiled.cache_key.into(),
        requested_preset_id: compiled.requested_preset_id,
        effective_preset: compiled.effective_preset.map(preset_spec_to_dto),
        workspace_root: compiled
            .normalized_workspace_root
            .or(snapshot.canonical_workspace),
        workspace_trusted: snapshot.workspace_trusted,
        external_instructions_enabled: snapshot.external_instructions_enabled,
        approval_mode,
        local_date: compiled.local_date,
        effective_tools,
        skill_index,
        context_fingerprint,
        segments,
        breakdown: breakdown_to_dto(compiled.breakdown),
        sources: compiled.sources.into_iter().map(source_to_dto).collect(),
        diagnostics: compiled
            .diagnostics
            .into_iter()
            .map(diagnostic_to_dto)
            .collect(),
    }
}
