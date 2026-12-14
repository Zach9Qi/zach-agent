//! 个人画像与作用域规则安全发现、工作区信任隔离与规范路径去重。

use std::collections::HashSet;
use std::path::Path;

use workspace_sandbox::snapshot_path_key;

use crate::frontmatter::{AssetFrontmatter, clean_optional_text, parse_markdown_frontmatter};
use crate::fs_guard::{
    init_validator, read_bounded_utf8, scan_markdown_entries, validate_existing_file,
};
use crate::types::{
    AssetSource, PROFILE_FILENAME, PromptDiagnostic, PromptDiagnosticKind, RuleDocument,
};

pub use crate::presets::{PresetDiscoveryReport, discover_presets};

/// 个人画像发现结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileDiscoveryReport {
    pub profile: Option<RuleDocument>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

/// 规则发现结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleDiscoveryReport {
    pub rules: Vec<RuleDocument>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

pub(crate) fn build_rule_from_parsed(
    rel_path: String,
    source: AssetSource,
    fm: AssetFrontmatter,
    body: String,
) -> RuleDocument {
    let stem = Path::new(&rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&rel_path);
    let id = clean_optional_text(fm.id).unwrap_or_else(|| stem.to_owned());
    let title = clean_optional_text(fm.name)
        .or_else(|| clean_optional_text(fm.title))
        .unwrap_or_else(|| id.clone());
    let description = clean_optional_text(fm.description).unwrap_or_default();
    let enabled = fm.enabled.unwrap_or(true);
    let paths = fm
        .paths
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    RuleDocument {
        id,
        title,
        description,
        enabled,
        source,
        source_path: rel_path,
        body,
        paths,
    }
}

pub(crate) fn load_rule_file(
    rel_path: String,
    resolved_path: &Path,
    source: AssetSource,
    seen_keys: &mut HashSet<String>,
    allow_plain_fallback: bool,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<RuleDocument> {
    let key = snapshot_path_key(resolved_path);
    if !seen_keys.insert(key) {
        return None;
    }
    let raw = read_bounded_utf8(resolved_path, &rel_path, diagnostics)?;
    match parse_markdown_frontmatter::<AssetFrontmatter>(&raw) {
        Ok(parsed) => Some(build_rule_from_parsed(
            rel_path,
            source,
            parsed.frontmatter,
            parsed.body,
        )),
        Err(_) if allow_plain_fallback => {
            let body = raw
                .strip_prefix('\u{feff}')
                .unwrap_or(&raw)
                .replace("\r\n", "\n")
                .trim_matches(['\r', '\n'])
                .to_owned();
            Some(build_rule_from_parsed(
                rel_path,
                source,
                AssetFrontmatter::default(),
                body,
            ))
        }
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::FrontmatterParseError,
                format!("解析 `{rel_path}` 的 YAML frontmatter 失败：{err}"),
                Some(rel_path),
            ));
            None
        }
    }
}

/// 发现用户全局个人画像 `<app_config_dir>/profile.md`。
#[must_use]
pub fn discover_profile(app_config_dir: Option<&Path>) -> ProfileDiscoveryReport {
    let mut diagnostics = Vec::new();
    let Some(config_dir) = app_config_dir else {
        return ProfileDiscoveryReport {
            profile: None,
            diagnostics,
        };
    };
    let Some(validator) = init_validator(config_dir, "应用配置", &mut diagnostics) else {
        return ProfileDiscoveryReport {
            profile: None,
            diagnostics,
        };
    };
    let Some(resolved) = validate_existing_file(&validator, PROFILE_FILENAME, &mut diagnostics)
    else {
        return ProfileDiscoveryReport {
            profile: None,
            diagnostics,
        };
    };
    let mut seen = HashSet::new();
    let profile = load_rule_file(
        PROFILE_FILENAME.to_owned(),
        &resolved,
        AssetSource::UserGlobal,
        &mut seen,
        false,
        &mut diagnostics,
    );
    ProfileDiscoveryReport {
        profile,
        diagnostics,
    }
}

/// 发现用户全局规则 `<app_config_dir>/rules/*.md`（严格按相对路径字典序）。
#[must_use]
pub fn discover_global_rules(app_config_dir: Option<&Path>) -> RuleDiscoveryReport {
    let mut diagnostics = Vec::new();
    let Some(config_dir) = app_config_dir else {
        return RuleDiscoveryReport {
            rules: Vec::new(),
            diagnostics,
        };
    };
    let Some(validator) = init_validator(config_dir, "应用配置", &mut diagnostics) else {
        return RuleDiscoveryReport {
            rules: Vec::new(),
            diagnostics,
        };
    };

    let mut seen = HashSet::new();
    let mut rules = Vec::new();
    for (rel_path, resolved) in scan_markdown_entries(&validator, "rules", &mut diagnostics) {
        if let Some(rule) = load_rule_file(
            rel_path,
            &resolved,
            AssetSource::UserGlobal,
            &mut seen,
            false,
            &mut diagnostics,
        ) {
            rules.push(rule);
        }
    }
    RuleDiscoveryReport { rules, diagnostics }
}

/// 发现已信任工作区规则（`.zach/rules/*.md` 及受控兼容的 `AGENTS.md`/`CLAUDE.md`）。
///
/// 安全红线：当 `workspace_trusted == false` 或 `workspace_root == None` 时直接返回空，绝不访问任何工作区文件。
#[must_use]
pub fn discover_workspace_rules(
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
    external_instructions_enabled: bool,
) -> RuleDiscoveryReport {
    if !workspace_trusted {
        return RuleDiscoveryReport::default();
    }
    let Some(root) = workspace_root else {
        return RuleDiscoveryReport::default();
    };

    let mut diagnostics = Vec::new();
    let Some(validator) = init_validator(root, "工作区", &mut diagnostics) else {
        return RuleDiscoveryReport {
            rules: Vec::new(),
            diagnostics,
        };
    };

    let mut seen = HashSet::new();
    let mut rules = Vec::new();
    for (rel_path, resolved) in scan_markdown_entries(&validator, ".zach/rules", &mut diagnostics) {
        if let Some(rule) = load_rule_file(
            rel_path,
            &resolved,
            AssetSource::Workspace,
            &mut seen,
            false,
            &mut diagnostics,
        ) {
            rules.push(rule);
        }
    }

    if external_instructions_enabled {
        for rel_path in ["AGENTS.md", "CLAUDE.md"] {
            let Some(resolved) = validate_existing_file(&validator, rel_path, &mut diagnostics)
            else {
                continue;
            };
            if let Some(rule) = load_rule_file(
                rel_path.to_owned(),
                &resolved,
                AssetSource::Workspace,
                &mut seen,
                true,
                &mut diagnostics,
            ) {
                rules.push(rule);
            }
        }
    }

    RuleDiscoveryReport { rules, diagnostics }
}
