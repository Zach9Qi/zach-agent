//! 三段式确定性提示词编译器（`L0 -> L1 -> L2 -> L3`）。

use std::path::Path;

use agent_core::{ApprovalMode, SystemPrompt, estimate_text_tokens};

use crate::budget::{BudgetedRule, apply_profile_budget, apply_rule_layer_budget};
use crate::builtin::BUILTIN_CORE_KERNEL;
use crate::cache_key::{build_prompt_cache_key, normalize_workspace_identity, resolve_safe_date};
use crate::discovery::{
    discover_global_rules, discover_presets, discover_profile, discover_workspace_rules,
};
pub use crate::types::CompilePromptInput;
use crate::types::{
    AssetSource, CompiledPrompt, EffectivePromptBreakdown, GLOBAL_RULES_BUDGET_BYTES,
    LoadedPromptSource, PresetSpec, PromptDiagnostic, PromptDiagnosticKind, PromptLayer,
    RuleDocument, SINGLE_RULE_BUDGET_BYTES, WORKSPACE_RULES_BUDGET_BYTES,
};

/// 三段式系统提示词与前缀缓存键编译器。
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptCompiler;

impl PromptCompiler {
    /// 同步执行 L0/L1/L2/L3 四层发现、预算裁决与三段 `SystemPrompt` 装配。
    #[must_use]
    pub fn compile(input: &CompilePromptInput) -> CompiledPrompt {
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
            "Global Rule",
            "全局规则",
            GLOBAL_RULES_BUDGET_BYTES,
            &mut session_blocks,
            &mut sources,
            &mut breakdown.global_rules_tokens,
            &mut diagnostics,
        );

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
                "Workspace Rule",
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
        let dynamic_block = build_dynamic_tail_block(
            &local_date,
            input.approval_mode,
            normalized_workspace_root.as_deref(),
            input.workspace_trusted,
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
    let effective = raw_preset_id.and_then(|raw| {
        let trimmed = raw.trim();
        let found = (!trimmed.is_empty())
            .then(|| {
                preset_report
                    .presets
                    .into_iter()
                    .find(|p| p.enabled && p.id == trimmed)
            })
            .flatten();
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
            "## Preset: {} ({})\n\n{}",
            preset.name, preset.id, preset.body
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
    let block = format!("## User Profile\n\n{}", item.kept_body);
    breakdown.profile_tokens = estimate_text_tokens(&block);
    push_budgeted_source(PromptLayer::ProfileL1, item, block, session_blocks, sources);
}

#[allow(clippy::too_many_arguments)]
fn append_rule_blocks(
    rules: Vec<RuleDocument>,
    layer: PromptLayer,
    heading_prefix: &str,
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
            "## {heading_prefix} ({})\n\n{}",
            item.rule.source_path, item.kept_body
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

fn build_dynamic_tail_block(
    local_date: &str,
    approval_mode: ApprovalMode,
    normalized_workspace_root: Option<&str>,
    workspace_trusted: bool,
) -> String {
    let workspace_line = match normalized_workspace_root {
        Some(root) if workspace_trusted => format!("{root} (trusted)"),
        Some(root) => format!("{root} (untrusted)"),
        None => "none".to_owned(),
    };
    format!(
        "Runtime Context:\n- Date: {local_date}\n- Approval Mode: {}\n- Workspace: {workspace_line}",
        approval_mode.as_str()
    )
}
