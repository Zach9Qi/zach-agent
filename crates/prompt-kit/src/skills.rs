//! 标准 `SKILL.md`（`agentskills.io`）与旁路 `zach.yaml` 发现、过滤与 L1 索引编译。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use workspace_sandbox::{
    PathCheckOutcome, WorkspacePathValidator, is_symlink_or_reparse_link, snapshot_path_key,
};

use crate::compiler::{escape_xml_attr, escape_xml_text};
use crate::frontmatter::{clean_optional_text, parse_markdown_frontmatter};
use crate::fs_guard::{init_validator, read_bounded_utf8};
use crate::skill_manifest::{
    SkillExtensionsYaml, SkillMdFrontmatter, load_optional_zach_yaml, parse_metadata_extensions,
    resolve_skill_identity, validate_subfile, warn,
};
use crate::types::{
    AssetSource, FilteredSkills, PromptDiagnostic, PromptDiagnosticKind, SkillContextMode,
    SkillDiscoveryReport, SkillInvocationMode, SkillMissingToolsInfo, SkillSpec,
};

const WORKSPACE_SKILL_DIRS: &[&str] = &[".agents/skills"];
const MAX_SKILL_ID_LEN: usize = 64;
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 判断名称是否命中 Windows 保留设备名（`CON`、`PRN`、`AUX`、`NUL`、`COM1..9`、`LPT1..9`）。
#[must_use]
pub fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.trim().to_ascii_uppercase();
    let stem = stem.split('.').next().unwrap_or("");
    WINDOWS_RESERVED_NAMES.contains(&stem)
}

/// 校验技能标识是否安全合法（允许 `[A-Za-z0-9][A-Za-z0-9_-]{0,63}` 且排除 Windows 保留设备名）。
pub fn validate_skill_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SKILL_ID_LEN {
        return Err(format!(
            "技能 ID `{trimmed}` 长度须在 1..={MAX_SKILL_ID_LEN} 之间"
        ));
    }
    if is_windows_reserved_name(trimmed) {
        return Err(format!("技能 ID `{trimmed}` 为系统保留设备名"));
    }
    let mut chars = trimmed.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(format!(
            "技能 ID `{trimmed}` 仅允许 ASCII 字母、数字开头及 `-`/`_`"
        ));
    }
    Ok(trimmed.to_owned())
}

/// 发现用户全局 `<app_config_dir>/skills/<id>/SKILL.md`。
#[must_use]
pub fn discover_global_skills(app_config_dir: Option<&Path>) -> SkillDiscoveryReport {
    discover_skills(app_config_dir, None, false)
}

/// 发现已信任工作区技能（`.agents/skills`）；未信任或未绑定直接返回空。
#[must_use]
pub fn discover_workspace_skills(
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
) -> SkillDiscoveryReport {
    if !workspace_trusted || workspace_root.is_none() {
        return SkillDiscoveryReport::default();
    }
    discover_skills(None, workspace_root, true)
}

/// 发现并合并全部作用域的可用技能（优先级：`已信任空间级 > 用户全局 > 内置`）。
#[must_use]
pub fn discover_skills(
    app_config_dir: Option<&Path>,
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
) -> SkillDiscoveryReport {
    let mut diagnostics = Vec::new();
    let mut by_id: BTreeMap<String, SkillSpec> = BTreeMap::new();
    let mut seen_dirs = HashSet::new();

    if workspace_trusted
        && let Some(ws) = workspace_root
        && let Some(v) = init_validator(ws, "工作区", &mut diagnostics)
    {
        for rel in WORKSPACE_SKILL_DIRS {
            scan_skill_root(
                &v,
                rel,
                AssetSource::Workspace,
                &mut seen_dirs,
                &mut by_id,
                &mut diagnostics,
            );
        }
    }
    if let Some(cfg) = app_config_dir
        && let Some(v) = init_validator(cfg, "应用配置", &mut diagnostics)
    {
        scan_skill_root(
            &v,
            "skills",
            AssetSource::UserGlobal,
            &mut seen_dirs,
            &mut by_id,
            &mut diagnostics,
        );
    }
    SkillDiscoveryReport {
        skills: by_id.into_values().collect(),
        diagnostics,
    }
}

fn scan_skill_root(
    root_val: &WorkspacePathValidator,
    skills_rel: &str,
    source: AssetSource,
    seen_dirs: &mut HashSet<String>,
    by_id: &mut BTreeMap<String, SkillSpec>,
    diags: &mut Vec<PromptDiagnostic>,
) {
    let skills_dir = match root_val.validate(skills_rel) {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            exists: true,
            ..
        } if resolved_path.is_dir() => resolved_path,
        PathCheckOutcome::InsideWorkspace { .. } => return,
        PathCheckOutcome::Violation(v) => {
            return warn(
                diags,
                PromptDiagnosticKind::PathEscapeBlocked,
                format!("已拦截越界技能根目录 `{skills_rel}`：{}", v.reason()),
                Some(skills_rel.to_owned()),
            );
        }
    };
    let Ok(rd) = fs::read_dir(&skills_dir) else {
        return warn(
            diags,
            PromptDiagnosticKind::AssetReadError,
            format!("枚举技能目录 `{skills_rel}` 失败"),
            Some(skills_rel.to_owned()),
        );
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(|s| (s.to_owned(), e.path())))
        .filter(|(n, p)| {
            !n.starts_with('.')
                && fs::symlink_metadata(p)
                    .is_ok_and(|m| m.is_dir() || is_symlink_or_reparse_link(p, &m))
        })
        .map(|(n, _)| n)
        .collect();
    names.sort();

    let mut tier_ids = HashSet::new();
    for dir_name in names {
        if let Some(skill) = parse_skill_dir(
            root_val,
            skills_rel,
            &dir_name,
            source.clone(),
            seen_dirs,
            &mut tier_ids,
            diags,
        ) {
            by_id.entry(skill.id.clone()).or_insert(skill);
        }
    }
}

fn parse_skill_dir(
    root_val: &WorkspacePathValidator,
    skills_rel: &str,
    dir_name: &str,
    source: AssetSource,
    seen_dirs: &mut HashSet<String>,
    tier_ids: &mut HashSet<String>,
    diags: &mut Vec<PromptDiagnostic>,
) -> Option<SkillSpec> {
    let sub_rel = format!("{skills_rel}/{dir_name}");
    let canon_dir = match root_val.validate(&sub_rel) {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            exists: true,
            ..
        } if resolved_path.is_dir() => resolved_path,
        PathCheckOutcome::InsideWorkspace { .. } => return None,
        PathCheckOutcome::Violation(v) => {
            warn(
                diags,
                PromptDiagnosticKind::PathEscapeBlocked,
                format!("已拦截越界技能目录 `{sub_rel}`：{}", v.reason()),
                Some(sub_rel),
            );
            return None;
        }
    };
    if !seen_dirs.insert(snapshot_path_key(&canon_dir)) {
        return None;
    }
    let skill_val = WorkspacePathValidator::new(&canon_dir, std::iter::empty::<PathBuf>())
        .map_err(|e| {
            warn(
                diags,
                PromptDiagnosticKind::AssetReadError,
                format!("初始化技能目录 `{sub_rel}` 校验器失败：{e}"),
                Some(sub_rel.clone()),
            );
        })
        .ok()?;

    let md_rel = format!("{sub_rel}/SKILL.md");
    let before = diags.len();
    let Some(md_path) = validate_subfile(root_val, &skill_val, &sub_rel, "SKILL.md", diags) else {
        if diags.len() == before {
            warn(
                diags,
                PromptDiagnosticKind::AssetReadError,
                format!("技能目录 `{sub_rel}` 缺少 `SKILL.md`，已忽略"),
                Some(sub_rel),
            );
        }
        return None;
    };
    if !fs::metadata(&md_path).is_ok_and(|m| m.is_file()) {
        return None;
    }

    let raw_md = read_bounded_utf8(&md_path, &md_rel, diags)?;
    let fm = parse_markdown_frontmatter::<SkillMdFrontmatter>(&raw_md)
        .map_err(|e| {
            warn(
                diags,
                PromptDiagnosticKind::FrontmatterParseError,
                format!("解析 `{md_rel}` frontmatter 失败：{e}"),
                Some(md_rel.clone()),
            );
        })
        .ok()?
        .frontmatter;
    let (id, fallback_name) = resolve_skill_identity(dir_name, fm.name, &md_rel, diags)?;
    if !tier_ids.insert(id.clone()) {
        warn(
            diags,
            PromptDiagnosticKind::SkillIdConflict,
            format!("同级技能目录 `{sub_rel}` 声明了重复技能 ID `{id}`，已忽略"),
            Some(md_rel),
        );
        return None;
    }

    let meta_ext = parse_metadata_extensions(fm.metadata, &md_rel, diags)?;
    let zach_ext = load_optional_zach_yaml(root_val, &skill_val, &sub_rel, diags)?;
    let fm_ext = SkillExtensionsYaml {
        disable_model_invocation: fm.disable_model_invocation,
        ..SkillExtensionsYaml::default()
    };
    let ext = fm_ext.merge(meta_ext).merge(zach_ext);

    Some(SkillSpec {
        display_name: ext.display_name.unwrap_or_else(|| fallback_name.clone()),
        id,
        name: fallback_name,
        description: clean_optional_text(fm.description).unwrap_or_default(),
        compatibility: clean_optional_text(fm.compatibility),
        icon: ext.icon,
        domains: ext.domains.unwrap_or_default(),
        invocation: ext.invocation.unwrap_or(SkillInvocationMode::Auto),
        required_tools: ext.required_tools.unwrap_or_default(),
        restricted_tools: ext.restricted_tools,
        context_mode: ext.context_mode.unwrap_or(SkillContextMode::Inline),
        readonly: !matches!(source, AssetSource::UserGlobal),
        source,
        source_path: md_rel,
        canonical_dir: canon_dir,
    })
}

/// 按预设 `allowedSkills` 与会话可用工具集过滤授权技能；缺失 `requiredTools` 时隐藏并产出 `skill_missing_tools` 诊断。
#[must_use]
pub fn filter_authorized_skills(
    skills: Vec<SkillSpec>,
    allowed_skills: Option<&[String]>,
    available_tools: &[String],
) -> FilteredSkills {
    let mut out = FilteredSkills::default();
    for skill in skills {
        if let Some(wl) = allowed_skills
            && !wl.iter().any(|id| id == &skill.id)
        {
            continue;
        }
        let missing: Vec<String> = skill
            .required_tools
            .iter()
            .filter(|req| !available_tools.iter().any(|avail| avail == *req))
            .cloned()
            .collect();
        if missing.is_empty() {
            out.available.push(skill);
        } else {
            warn(
                &mut out.diagnostics,
                PromptDiagnosticKind::SkillMissingTools,
                format!(
                    "技能 `{}`（{}）因缺少必需工具 [{}] 已隐藏",
                    skill.display_name,
                    skill.id,
                    missing.join(", ")
                ),
                Some(skill.source_path.clone()),
            );
            out.hidden_missing_tools.push(SkillMissingToolsInfo {
                skill_id: skill.id,
                display_name: skill.display_name,
                missing_tools: missing,
                source_path: skill.source_path,
            });
        }
    }
    out
}

fn single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[must_use]
pub(crate) fn format_skill_summary_line(skill: &SkillSpec) -> String {
    let id_attr = escape_xml_attr(&skill.id);
    let display = single_line(&skill.display_name);
    let name_attr = if display.is_empty() || display == skill.id {
        String::new()
    } else {
        format!(" name=\"{}\"", escape_xml_attr(&display))
    };
    let manual_attr = if skill.invocation == SkillInvocationMode::ManualOnly {
        " manual_only=\"true\""
    } else {
        ""
    };
    let desc = single_line(&skill.description);
    if desc.is_empty() {
        format!("<skill id=\"{id_attr}\"{name_attr}{manual_attr} />")
    } else {
        let escaped_desc = escape_xml_text(&desc);
        format!("<skill id=\"{id_attr}\"{name_attr}{manual_attr}>{escaped_desc}</skill>")
    }
}

/// 生成供注入 `SystemPrompt.session_blocks` 的 L1 `<available_skills>` XML 索引块（零技能时返回 `None`）。
#[must_use]
pub fn format_skill_index_block(skills: &[SkillSpec]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut out = String::from(
        "<available_skills>\nUse `load_skill` to load full instructions for a skill when relevant (skills marked `manual_only=\"true\"` require explicit `/skill:<id>` user invocation).",
    );
    for skill in skills {
        out.push('\n');
        out.push_str(&format_skill_summary_line(skill));
    }
    out.push_str("\n</available_skills>");
    Some(out)
}

/// 安全读取已授权技能的 `SKILL.md` L2 指令正文（`WorkspacePathValidator` 复核 + 256 KiB 有界读取）。
pub fn read_skill_instructions(skill: &SkillSpec) -> Result<(String, bool), String> {
    let val = WorkspacePathValidator::new(&skill.canonical_dir, std::iter::empty::<PathBuf>())
        .map_err(|e| format!("校验技能 `{}` 目录失败：{e}", skill.id))?;
    let resolved = match val.validate("SKILL.md") {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            exists: true,
            ..
        } => resolved_path,
        PathCheckOutcome::InsideWorkspace { exists: false, .. } => {
            return Err(format!("技能 `{}` 的 `SKILL.md` 不存在", skill.id));
        }
        PathCheckOutcome::Violation(v) => {
            return Err(format!(
                "已拦截技能 `{}` 非法 `SKILL.md` 路径：{}",
                skill.id,
                v.reason()
            ));
        }
    };
    if !fs::metadata(&resolved).is_ok_and(|m| m.is_file()) {
        return Err(format!("技能 `{}` 的 `SKILL.md` 不是常规文件", skill.id));
    }
    let mut diags = Vec::new();
    let raw = read_bounded_utf8(&resolved, &skill.source_path, &mut diags).ok_or_else(|| {
        diags
            .first()
            .map_or_else(|| "读取失败".to_owned(), |d| d.message.clone())
    })?;
    if raw.as_bytes().contains(&0) {
        return Err(format!(
            "技能 `{}` 的 `SKILL.md` 包含二进制空字节",
            skill.id
        ));
    }
    let capped = diags
        .iter()
        .any(|d| d.kind == PromptDiagnosticKind::FileReadCapped);
    let parsed = parse_markdown_frontmatter::<SkillMdFrontmatter>(&raw)
        .map_err(|e| format!("解析技能 `{}` 正文失败：{e}", skill.id))?;
    Ok((parsed.body, capped))
}
