//! 三段式确定性提示词编译器（`L0 -> L1 -> L2 -> L3`）。

use std::path::Path;

use agent_core::{ApprovalMode, SystemPrompt, estimate_text_tokens};

use crate::budget::{BudgetedRule, apply_profile_budget, apply_rule_layer_budget};
use crate::builtin::BUILTIN_CORE_KERNEL;
use crate::cache_key::{build_prompt_cache_key, normalize_workspace_identity, resolve_safe_date};
use crate::discovery::{
    discover_global_rules, discover_presets, discover_profile, discover_workspace_rules,
};
use crate::skills::{
    discover_skills, filter_authorized_skills, format_skill_index_block, format_skill_summary_line,
};
pub use crate::types::CompilePromptInput;
use crate::types::{
    AssetSource, CompiledPrompt, EffectivePromptBreakdown, GLOBAL_RULES_BUDGET_BYTES,
    LoadedPromptSource, PresetSpec, PromptDiagnostic, PromptDiagnosticKind, PromptLayer,
    RuleDocument, SINGLE_RULE_BUDGET_BYTES, SkillCompileOptions, SkillMissingToolsInfo, SkillSpec,
    WORKSPACE_RULES_BUDGET_BYTES,
};

/// 三段式系统提示词与前缀缓存键编译器。
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptCompiler;

impl PromptCompiler {
    /// 同步执行 L0/L1/L2/L3 四层发现、预算裁决与三段 `SystemPrompt` 装配（兼容 P1 无技能上下文调用）。
    #[must_use]
    pub fn compile(input: &CompilePromptInput) -> CompiledPrompt {
        Self::compile_internal(input, None)
    }

    /// 同步执行包含 Skill 发现、`requiredTools` / `allowedSkills` 过滤、L1 索引与 L3 显式点名提示的完整编译。
    #[must_use]
    pub fn compile_with_skills(
        input: &CompilePromptInput,
        skill_opts: &SkillCompileOptions,
    ) -> CompiledPrompt {
        Self::compile_internal(input, Some(skill_opts))
    }

    fn compile_internal(
        input: &CompilePromptInput,
        skill_opts: Option<&SkillCompileOptions>,
    ) -> CompiledPrompt {
        let mut diagnostics = Vec::new();
        let mut sources = Vec::new();
        let mut session_blocks = Vec::new();
        let mut breakdown = EffectivePromptBreakdown::default();

        // L0：内置通用平台内核（跨会话静态前缀）
        let static_blocks = vec![BUILTIN_CORE_KERNEL.to_owned()];
        breakdown.l0_core_tokens = estimate_text_tokens(BUILTIN_CORE_KERNEL);
        let l0_bytes = u64::try_from(BUILTIN_CORE_KERNEL.len()).unwrap_or(u64::MAX);
        sources.push(LoadedPromptSource {
            layer: PromptLayer::CoreL0,
            source: AssetSource::Builtin,
            source_path: "builtin:core-kernel".to_owned(),
            original_bytes: l0_bytes,
            kept_bytes: l0_bytes,
            truncated: false,
        });

        let app_dir = input.app_config_dir.as_deref();
        let (requested_preset_id, effective_preset) = resolve_active_preset(
            app_dir,
            input.preset_id.as_deref(),
            &mut session_blocks,
            &mut sources,
            &mut breakdown,
            &mut diagnostics,
        );
        append_profile_block(
            app_dir,
            &mut session_blocks,
            &mut sources,
            &mut breakdown,
            &mut diagnostics,
        );

        let global_report = discover_global_rules(app_dir);
        diagnostics.extend(global_report.diagnostics);
        append_rule_blocks(
            global_report.rules,
            PromptLayer::GlobalRulesL1,
            "global_rule",
            "全局规则",
            GLOBAL_RULES_BUDGET_BYTES,
            &mut session_blocks,
            &mut sources,
            &mut breakdown.global_rules_tokens,
            &mut diagnostics,
        );

        let (skills, hidden_skills) = if let Some(opts) = skill_opts {
            let effective_tools: Vec<String> = match effective_preset
                .as_ref()
                .and_then(|preset| preset.allowed_tools.as_deref())
            {
                Some(allowed) => opts
                    .available_tools
                    .iter()
                    .filter(|tool| allowed.iter().any(|a| a == *tool))
                    .cloned()
                    .collect(),
                None => opts.available_tools.clone(),
            };
            append_skill_index_block(
                app_dir,
                input.workspace_root.as_deref(),
                input.workspace_trusted,
                effective_preset
                    .as_ref()
                    .and_then(|preset| preset.allowed_skills.as_deref()),
                &effective_tools,
                &mut session_blocks,
                &mut sources,
                &mut breakdown,
                &mut diagnostics,
            )
        } else {
            (Vec::new(), Vec::new())
        };

        if input.workspace_trusted && input.workspace_root.is_some() {
            let ws_report = discover_workspace_rules(
                input.workspace_root.as_deref(),
                true,
                input.external_instructions_enabled,
            );
            diagnostics.extend(ws_report.diagnostics);
            append_rule_blocks(
                ws_report.rules,
                PromptLayer::WorkspaceRulesL2,
                "workspace_rule",
                "工作区规则",
                WORKSPACE_RULES_BUDGET_BYTES,
                &mut session_blocks,
                &mut sources,
                &mut breakdown.workspace_rules_tokens,
                &mut diagnostics,
            );
        }

        let (normalized_workspace_root, workspace_cache_key) =
            normalize_workspace_identity(input.workspace_root.as_deref(), input.workspace_trusted);
        let local_date = resolve_safe_date(input.local_date.as_deref());
        let authorized_explicit = collect_authorized_explicit_skills(skill_opts, &skills);
        let dynamic_block = build_dynamic_tail_block(
            &local_date,
            input.approval_mode,
            normalized_workspace_root.as_deref(),
            input.workspace_trusted,
            &authorized_explicit,
        );
        breakdown.dynamic_tail_tokens = estimate_text_tokens(&dynamic_block);

        let cache_key = build_prompt_cache_key(
            effective_preset.as_ref().map(|p| p.id.as_str()),
            workspace_cache_key.as_deref(),
        );
        let system = SystemPrompt {
            static_blocks,
            session_blocks,
            dynamic_tail: vec![dynamic_block],
            cache_key: Some(cache_key.as_str().to_owned()),
        };

        CompiledPrompt {
            system,
            cache_key,
            requested_preset_id,
            effective_preset,
            normalized_workspace_root,
            local_date,
            sources,
            breakdown,
            diagnostics,
            skills,
            hidden_skills,
        }
    }
}

fn resolve_active_preset(
    app_dir: Option<&Path>,
    raw_preset_id: Option<&str>,
    session_blocks: &mut Vec<String>,
    sources: &mut Vec<LoadedPromptSource>,
    breakdown: &mut EffectivePromptBreakdown,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> (Option<String>, Option<PresetSpec>) {
    let preset_report = discover_presets(app_dir);
    diagnostics.extend(preset_report.diagnostics);

    let requested = raw_preset_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let effective = requested.as_deref().and_then(|trimmed| {
        let found = preset_report
            .presets
            .into_iter()
            .find(|p| p.enabled && p.id == trimmed);
        if found.is_none() {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::PresetMissing,
                format!("请求的预设 `{trimmed}` 不存在或未启用，已降级为 L0 通用模式"),
                None,
            ));
        }
        found
    });

    if let Some(preset) = effective.as_ref()
        && !preset.body.trim().is_empty()
    {
        let block = format!(
            "<preset id=\"{}\">\n{}\n</preset>",
            escape_xml_attr(&preset.id),
            preset.body.trim_end_matches(['\r', '\n'])
        );
        breakdown.preset_tokens = estimate_text_tokens(&block);
        let body_bytes = u64::try_from(preset.body.len()).unwrap_or(u64::MAX);
        sources.push(LoadedPromptSource {
            layer: PromptLayer::PresetL1,
            source: preset.source.clone(),
            source_path: preset
                .source_path
                .clone()
                .unwrap_or_else(|| format!("builtin:preset:{}", preset.id)),
            original_bytes: body_bytes,
            kept_bytes: body_bytes,
            truncated: false,
        });
        session_blocks.push(block);
    }

    (requested, effective)
}

fn append_profile_block(
    app_dir: Option<&Path>,
    session_blocks: &mut Vec<String>,
    sources: &mut Vec<LoadedPromptSource>,
    breakdown: &mut EffectivePromptBreakdown,
    diagnostics: &mut Vec<PromptDiagnostic>,
) {
    let profile_report = discover_profile(app_dir);
    diagnostics.extend(profile_report.diagnostics);
    let Some(profile) = profile_report.profile else {
        return;
    };
    let (kept, diags) = apply_profile_budget(profile, SINGLE_RULE_BUDGET_BYTES);
    diagnostics.extend(diags);
    let Some(item) = kept else { return };
    let block = format!(
        "<user_profile>\n{}\n</user_profile>",
        item.kept_body.trim_end_matches(['\r', '\n'])
    );
    breakdown.profile_tokens = estimate_text_tokens(&block);
    push_budgeted_source(PromptLayer::ProfileL1, item, block, session_blocks, sources);
}

#[allow(clippy::too_many_arguments)]
fn append_rule_blocks(
    rules: Vec<RuleDocument>,
    layer: PromptLayer,
    tag_name: &str,
    layer_label: &str,
    layer_cap: usize,
    session_blocks: &mut Vec<String>,
    sources: &mut Vec<LoadedPromptSource>,
    token_acc: &mut u64,
    diagnostics: &mut Vec<PromptDiagnostic>,
) {
    let (kept_items, diags) =
        apply_rule_layer_budget(rules, SINGLE_RULE_BUDGET_BYTES, layer_cap, layer_label);
    diagnostics.extend(diags);
    for item in kept_items {
        let block = format!(
            "<{tag_name} path=\"{}\">\n{}\n</{tag_name}>",
            escape_xml_attr(&item.rule.source_path),
            item.kept_body.trim_end_matches(['\r', '\n'])
        );
        *token_acc = token_acc.saturating_add(estimate_text_tokens(&block));
        push_budgeted_source(layer, item, block, session_blocks, sources);
    }
}

fn push_budgeted_source(
    layer: PromptLayer,
    item: BudgetedRule,
    block: String,
    session_blocks: &mut Vec<String>,
    sources: &mut Vec<LoadedPromptSource>,
) {
    sources.push(LoadedPromptSource {
        layer,
        source: item.rule.source,
        source_path: item.rule.source_path,
        original_bytes: item.original_bytes,
        kept_bytes: item.kept_bytes,
        truncated: item.truncated,
    });
    session_blocks.push(block);
}

#[allow(clippy::too_many_arguments)]
fn append_skill_index_block(
    app_dir: Option<&Path>,
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
    allowed_skills: Option<&[String]>,
    available_tools: &[String],
    session_blocks: &mut Vec<String>,
    sources: &mut Vec<LoadedPromptSource>,
    breakdown: &mut EffectivePromptBreakdown,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> (Vec<SkillSpec>, Vec<SkillMissingToolsInfo>) {
    let report = discover_skills(app_dir, workspace_root, workspace_trusted);
    diagnostics.extend(report.diagnostics);
    let filtered = filter_authorized_skills(report.skills, allowed_skills, available_tools);
    diagnostics.extend(filtered.diagnostics);

    if let Some(block) = format_skill_index_block(&filtered.available) {
        breakdown.skill_index_tokens = estimate_text_tokens(&block);
        for skill in &filtered.available {
            let line_bytes =
                u64::try_from(format_skill_summary_line(skill).len()).unwrap_or(u64::MAX);
            sources.push(LoadedPromptSource {
                layer: PromptLayer::SkillIndexL1,
                source: skill.source.clone(),
                source_path: skill.source_path.clone(),
                original_bytes: line_bytes,
                kept_bytes: line_bytes,
                truncated: false,
            });
        }
        session_blocks.push(block);
    }

    (filtered.available, filtered.hidden_missing_tools)
}

fn collect_authorized_explicit_skills(
    skill_opts: Option<&SkillCompileOptions>,
    authorized: &[SkillSpec],
) -> Vec<String> {
    let Some(opts) = skill_opts else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw in &opts.explicit_skills {
        let trimmed = raw.trim();
        if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
            continue;
        }
        if authorized.iter().any(|skill| skill.id == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn build_dynamic_tail_block(
    local_date: &str,
    approval_mode: ApprovalMode,
    normalized_workspace_root: Option<&str>,
    workspace_trusted: bool,
    explicit_skills: &[String],
) -> String {
    let workspace_line = match normalized_workspace_root {
        Some(root) if workspace_trusted => format!("{root} (trusted)"),
        Some(root) => format!("{root} (untrusted)"),
        None => "none".to_owned(),
    };
    let mut tail = format!(
        "<runtime_context>\nDate: {local_date}\nApproval Mode: {}\nWorkspace: {workspace_line}",
        approval_mode.as_str()
    );
    if !explicit_skills.is_empty() {
        tail.push_str("\nExplicit Skills Requested: ");
        tail.push_str(&explicit_skills.join(", "));
    }
    tail.push_str("\n</runtime_context>");
    tail
}

/// 转义 XML 属性值中的特殊字符，防止外部路径或元数据破坏容器标签边界。
#[must_use]
pub(crate) fn escape_xml_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 转义单行 XML 文本节点中的特殊字符，防止元数据注入伪造闭合标签。
#[must_use]
pub(crate) fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}
