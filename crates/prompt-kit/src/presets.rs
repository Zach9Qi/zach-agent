//! 内置预设与用户全局 `presets/*.md` 安全发现与 ID 冲突裁决。

use std::collections::HashSet;
use std::path::Path;

use agent_core::validate_optional_preset_id;
use workspace_sandbox::snapshot_path_key;

use crate::builtin::builtin_presets;
use crate::frontmatter::{
    AssetFrontmatter, clean_optional_string_list, clean_optional_text, parse_markdown_frontmatter,
};
use crate::fs_guard::{init_validator, read_bounded_utf8, scan_markdown_entries};
use crate::types::{AssetSource, PresetSpec, PromptDiagnostic, PromptDiagnosticKind};

/// 预设发现结果（含内置只读与用户全局自定义预设）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetDiscoveryReport {
    pub presets: Vec<PresetSpec>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

/// 发现全部可用角色预设（内置只读 `code-assistant` 置顶，随后为有序用户全局 `presets/*.md`）。
#[must_use]
pub fn discover_presets(app_config_dir: Option<&Path>) -> PresetDiscoveryReport {
    let mut presets = builtin_presets();
    let mut diagnostics = Vec::new();
    let Some(config_dir) = app_config_dir else {
        return PresetDiscoveryReport {
            presets,
            diagnostics,
        };
    };
    let Some(validator) = init_validator(config_dir, "应用配置", &mut diagnostics) else {
        return PresetDiscoveryReport {
            presets,
            diagnostics,
        };
    };

    let mut seen_ids: HashSet<String> = presets.iter().map(|p| p.id.clone()).collect();
    let mut seen_paths = HashSet::new();
    let mut user_presets = Vec::new();

    for (rel_path, resolved_path) in scan_markdown_entries(&validator, "presets", &mut diagnostics)
    {
        if !seen_paths.insert(snapshot_path_key(&resolved_path)) {
            continue;
        }
        if let Some(preset) =
            parse_user_preset_file(rel_path, &resolved_path, &mut seen_ids, &mut diagnostics)
        {
            user_presets.push(preset);
        }
    }

    user_presets.sort_by(|a, b| a.id.cmp(&b.id));
    presets.extend(user_presets);
    PresetDiscoveryReport {
        presets,
        diagnostics,
    }
}

fn parse_user_preset_file(
    rel_path: String,
    resolved_path: &Path,
    seen_ids: &mut HashSet<String>,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<PresetSpec> {
    let raw = read_bounded_utf8(resolved_path, &rel_path, diagnostics)?;
    let parsed = match parse_markdown_frontmatter::<AssetFrontmatter>(&raw) {
        Ok(p) => p,
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::FrontmatterParseError,
                format!("解析预设 `{rel_path}` 的 YAML frontmatter 失败：{err}"),
                Some(rel_path),
            ));
            return None;
        }
    };

    let fm = parsed.frontmatter;
    let stem = Path::new(&rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&rel_path);
    let id = clean_optional_text(fm.id).unwrap_or_else(|| stem.to_owned());
    if validate_optional_preset_id(Some(&id)).is_err() || id.contains(['/', '\\']) {
        diagnostics.push(PromptDiagnostic::warning(
            PromptDiagnosticKind::FrontmatterParseError,
            format!("预设 `{rel_path}` 的 ID `{id}` 格式非法，已忽略"),
            Some(rel_path),
        ));
        return None;
    }
    if !seen_ids.insert(id.clone()) {
        diagnostics.push(PromptDiagnostic::warning(
            PromptDiagnosticKind::PresetIdConflict,
            format!("自定义预设 `{rel_path}` 声明的 ID `{id}` 与内置或既有预设冲突，已忽略"),
            Some(rel_path),
        ));
        return None;
    }

    let name = clean_optional_text(fm.name)
        .or_else(|| clean_optional_text(fm.title))
        .unwrap_or_else(|| id.clone());
    Some(PresetSpec {
        id,
        name,
        description: clean_optional_text(fm.description).unwrap_or_default(),
        source: AssetSource::UserGlobal,
        readonly: false,
        enabled: fm.enabled.unwrap_or(true),
        body: parsed.body,
        source_path: Some(rel_path),
        default_model: clean_optional_text(fm.default_model),
        default_reasoning_effort: fm.default_reasoning_effort,
        default_approval_mode: fm.default_approval_mode,
        allowed_tools: clean_optional_string_list(fm.allowed_tools),
        allowed_skills: clean_optional_string_list(fm.allowed_skills),
    })
}
