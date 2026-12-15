//! 回合前提示词编译、共享工具集收窄与生效预览 DTO 构造（ADR-0032 第 2、4 节）。

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    ActiveSkillReinjection, ApprovalMode, CompactionRecord, StoredMessage, Tool, ToolDefinition,
    estimate_text_tokens,
};
use approval_policy::{ApprovalPolicyEngine, NoopTrustLookup, TrustLookup};
use prompt_kit::{
    CompilePromptInput, CompiledPrompt, EffectivePromptBreakdown, LoadedPromptSource,
    PromptCompiler, PromptLayer, SkillCompileOptions, SkillRuntimeBundle,
    render_turn_runtime_context_full,
};
use terminal_pty::ResolvedShell;

use crate::approval::{WorkspaceRuntimeServices, build_tools_and_engine_with_runtime_services};
use crate::dto::{
    EffectivePromptPreviewDto, IpcError, PromptLayerDto, PromptSegmentKindDto,
    PromptSegmentPreviewDto, PromptSourceDto, SystemPromptBreakdownDto, TerminalShellPreferenceDto,
};
use crate::policy_config::PersistentPolicyConfig;

use super::super::ChatRuntime;
use super::super::skill_state::{
    collect_authorized_skill_contents, derive_authorized_active_skill_ids,
    skill_spec_to_summary_dto,
};
use super::{asset_source_to_scope, diagnostic_to_dto, preset_spec_to_dto};

pub(in crate::runtime) struct CompiledToolsetBundle {
    pub(in crate::runtime) compiled: CompiledPrompt,
    pub(in crate::runtime) workspace_trusted: bool,
    pub(in crate::runtime) tools: Vec<Arc<dyn Tool>>,
    pub(in crate::runtime) engine: Arc<ApprovalPolicyEngine>,
    pub(in crate::runtime) skill_bundle: Option<SkillRuntimeBundle>,
    pub(in crate::runtime) initial_active_skill_ids: Vec<String>,
    pub(in crate::runtime) authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
}

#[derive(Default)]
pub(in crate::runtime) struct ActiveSkillSessionSource<'a> {
    pub(in crate::runtime) explicit_skills: &'a [String],
    pub(in crate::runtime) latest_compaction: Option<&'a CompactionRecord>,
    pub(in crate::runtime) history: &'a [StoredMessage],
    pub(in crate::runtime) preload_all_authorized_contents: bool,
}

pub(in crate::runtime) struct SessionPromptToolSnapshot {
    pub(in crate::runtime) compiled: CompiledPrompt,
    pub(in crate::runtime) workspace_trusted: bool,
    pub(in crate::runtime) external_instructions_enabled: bool,
    pub(in crate::runtime) canonical_workspace: Option<String>,
    pub(in crate::runtime) tools: Vec<ToolDefinition>,
}

/// 返回宿主机当前本地时区日期（`YYYY-MM-DD`），避免回退 UTC 导致东八区白昼跨日击穿缓存（ADR-0033 第 1 节）。
pub(in crate::runtime) fn current_local_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 按预设 `allowed_tools` 对当前已装配工具集做严格交集收窄（保留随技能快照装配的受控技能工具）。
fn filter_tools_by_preset(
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
    /// `turn_runner/prep`、`context_support`、`compact_ops` 与预览共用的提示词编译 + 技能/工具集装配入口。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) fn compile_prompt_and_bundle(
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
                local_date: Some(current_local_date()),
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
            compiled.turn_context.explicit_skills.clone(),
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
    pub(in crate::runtime) async fn compile_read_only_prompt_and_tools(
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

fn prompt_layer_to_dto(layer: PromptLayer) -> PromptLayerDto {
    match layer {
        PromptLayer::CoreL0 => PromptLayerDto::CoreL0,
        PromptLayer::PresetL1 => PromptLayerDto::PresetL1,
        PromptLayer::ProfileL1 => PromptLayerDto::ProfileL1,
        PromptLayer::GlobalRulesL1 => PromptLayerDto::GlobalRulesL1,
        PromptLayer::WorkspaceRulesL2 => PromptLayerDto::WorkspaceRulesL2,
        PromptLayer::SkillIndexL1 => PromptLayerDto::SkillIndexL1,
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

fn breakdown_to_dto(breakdown: EffectivePromptBreakdown) -> SystemPromptBreakdownDto {
    SystemPromptBreakdownDto {
        l0_core_tokens: breakdown.l0_core_tokens,
        preset_tokens: breakdown.preset_tokens,
        profile_tokens: breakdown.profile_tokens,
        global_rules_tokens: breakdown.global_rules_tokens,
        workspace_rules_tokens: breakdown.workspace_rules_tokens,
        skill_index_tokens: breakdown.skill_index_tokens,
        workspace_context_tokens: breakdown.workspace_context_tokens,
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

pub(super) fn build_effective_prompt_preview_dto(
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
    ];
    let turn_context_preview = render_turn_runtime_context_full(&compiled.turn_context);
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
        turn_context_preview,
        breakdown: breakdown_to_dto(compiled.breakdown),
        sources: compiled.sources.into_iter().map(source_to_dto).collect(),
        diagnostics: compiled
            .diagnostics
            .into_iter()
            .map(diagnostic_to_dto)
            .collect(),
    }
}
