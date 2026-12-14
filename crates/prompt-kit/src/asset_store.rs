//! 本地提示词与技能资产安全原子存储（`profile.md` / `presets` / `rules` / `templates` / `skills` 删除）。
//!
//! 安全守卫：
//! - 统一 slug 校验（`^[a-z0-9][a-z0-9_-]{0,63}$`，拒绝 Windows 保留设备名、控制字符与路径分隔符）；
//! - 禁止写删内置只读 `code-assistant` 预设，禁止保存保留系统斜杠命令名（`compact`、`skill`）模板；
//! - 写盘一律采用同目录唯一临时文件 + `sync_all` + 关闭句柄 + 原子 `rename`；
//! - 删除全局 `skills/<id>/` 前执行规范化父子边界与符号链接/重解析点递归复核，严防软链误删外部目录。

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use agent_core::{ApprovalMode, ReasoningEffort};
use serde::Serialize;
use workspace_sandbox::{is_symlink_or_reparse_link, paths_equivalent};

use crate::discovery::build_rule_from_parsed;
use crate::frontmatter::{
    AssetFrontmatter, clean_optional_string_list, clean_optional_text, parse_markdown_frontmatter,
    render_markdown_doc,
};
use crate::fs_guard::{
    ensure_safe_asset_dir, probe_regular_non_link, read_checked_utf8, remove_checked_file,
    verify_existing_dir_no_create, verify_tree_contains_no_links, write_file_atomic,
};
use crate::skills::is_windows_reserved_name;
use crate::templates::{
    PromptTemplate, TemplateArgSpec, TemplateFrontmatter, is_reserved_template_slug,
    normalize_and_validate_args,
};
use crate::types::{
    AssetSource, BUILTIN_CODE_ASSISTANT_ID, MAX_ASSET_FILE_READ_BYTES, PROFILE_FILENAME,
    PresetSpec, PromptAssetError, RuleDocument,
};

const MAX_ASSET_SLUG_LEN: usize = 64;

/// 个人画像 `profile.md` 写入输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveProfileInput {
    pub enabled: bool,
    pub body: String,
}

impl Default for SaveProfileInput {
    fn default() -> Self {
        Self {
            enabled: true,
            body: String::new(),
        }
    }
}

/// 用户自定义角色预设 `presets/<id>.md` 写入输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavePresetInput {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub body: String,
    pub default_model: Option<String>,
    pub default_reasoning_effort: Option<ReasoningEffort>,
    pub default_approval_mode: Option<ApprovalMode>,
    pub allowed_tools: Option<Vec<String>>,
    pub allowed_skills: Option<Vec<String>>,
}

/// 用户全局规则 `rules/<id>.md` 写入输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRuleInput {
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub paths: Vec<String>,
    pub body: String,
}

/// 用户全局快捷模板 `templates/<id>.md` 写入输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveTemplateInput {
    pub id: String,
    pub title: String,
    pub description: String,
    pub args: Vec<TemplateArgSpec>,
    pub body: String,
}

/// 校验本地资产 slug（严格匹配 `^[a-z0-9][a-z0-9_-]{0,63}$` 且排除 Windows 保留设备名）。
pub fn validate_asset_slug(raw: &str) -> Result<String, PromptAssetError> {
    if raw.is_empty() || raw.len() > MAX_ASSET_SLUG_LEN {
        return Err(PromptAssetError::InvalidInput(format!(
            "资产 ID `{raw}` 长度须在 1..={MAX_ASSET_SLUG_LEN} 之间"
        )));
    }
    if raw.contains(['/', '\\', ':', '.']) || raw.chars().any(char::is_control) {
        return Err(PromptAssetError::InvalidInput(format!(
            "资产 ID `{raw}` 包含非法路径或控制字符"
        )));
    }
    let bytes = raw.as_bytes();
    let valid = matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
    if !valid {
        return Err(PromptAssetError::InvalidInput(format!(
            "资产 ID `{raw}` 须匹配 `^[a-z0-9][a-z0-9_-]{{0,63}}$`"
        )));
    }
    if is_windows_reserved_name(raw) {
        return Err(PromptAssetError::InvalidInput(format!(
            "资产 ID `{raw}` 为系统保留设备名"
        )));
    }
    Ok(raw.to_owned())
}

/// 校验可写预设 ID：遵循通用 slug 规范且禁止修改或删除内置只读 `code-assistant`。
pub fn validate_preset_writable_id(raw: &str) -> Result<String, PromptAssetError> {
    let id = validate_asset_slug(raw)?;
    if id == BUILTIN_CODE_ASSISTANT_ID {
        return Err(PromptAssetError::InvalidInput(format!(
            "内置只读预设 `{BUILTIN_CODE_ASSISTANT_ID}` 禁止修改或删除"
        )));
    }
    Ok(id)
}

/// 校验可写快捷模板 ID：遵循通用 slug 规范且排除保留系统斜杠命令名（`compact`、`skill`）。
pub fn validate_template_slug(raw: &str) -> Result<String, PromptAssetError> {
    if is_reserved_template_slug(raw) {
        return Err(PromptAssetError::InvalidInput(format!(
            "模板 ID `{raw}` 与系统保留斜杠命令冲突，禁止使用"
        )));
    }
    validate_asset_slug(raw)
}

/// 读取用户全局个人画像 `<app_config_dir>/profile.md`（不存在返回 `Ok(None)`）。
pub fn read_profile(app_config_dir: &Path) -> Result<Option<RuleDocument>, PromptAssetError> {
    let Some(safe_dir) = verify_existing_dir_no_create(app_config_dir, &[])? else {
        return Ok(None);
    };
    let path = safe_dir.join(PROFILE_FILENAME);
    if !probe_regular_non_link(&path, PROFILE_FILENAME)? {
        return Ok(None);
    }
    let raw = read_checked_utf8(&path, PROFILE_FILENAME)?;
    let parsed = parse_markdown_frontmatter::<AssetFrontmatter>(&raw).map_err(|err| {
        PromptAssetError::InvalidInput(format!("解析 `{PROFILE_FILENAME}` frontmatter 失败：{err}"))
    })?;
    Ok(Some(build_rule_from_parsed(
        PROFILE_FILENAME.to_owned(),
        AssetSource::UserGlobal,
        parsed.frontmatter,
        parsed.body,
    )))
}

/// 原子覆写用户全局个人画像 `<app_config_dir>/profile.md`。
pub fn save_profile(
    app_config_dir: &Path,
    input: &SaveProfileInput,
) -> Result<RuleDocument, PromptAssetError> {
    let body = normalize_body(&input.body);
    let fm = AssetFrontmatter {
        enabled: Some(input.enabled),
        ..AssetFrontmatter::default()
    };
    write_markdown_asset(
        app_config_dir,
        PROFILE_FILENAME,
        PROFILE_FILENAME,
        &fm,
        &body,
    )?;
    Ok(build_rule_from_parsed(
        PROFILE_FILENAME.to_owned(),
        AssetSource::UserGlobal,
        fm,
        body,
    ))
}

/// 清空（删除）用户全局个人画像 `<app_config_dir>/profile.md`。
pub fn clear_profile(app_config_dir: &Path) -> Result<bool, PromptAssetError> {
    let Some(safe_dir) = verify_existing_dir_no_create(app_config_dir, &[])? else {
        return Ok(false);
    };
    remove_checked_file(&safe_dir.join(PROFILE_FILENAME), PROFILE_FILENAME)
}

/// 原子创建或覆写用户全局角色预设 `<app_config_dir>/presets/<id>.md`。
pub fn save_preset(
    app_config_dir: &Path,
    input: &SavePresetInput,
) -> Result<PresetSpec, PromptAssetError> {
    let id = validate_preset_writable_id(&input.id)?;
    let name = clean_optional_text(Some(input.name.clone())).unwrap_or_else(|| id.clone());
    let description = clean_optional_text(Some(input.description.clone())).unwrap_or_default();
    let default_model = clean_optional_text(input.default_model.clone());
    let allowed_tools = clean_optional_string_list(input.allowed_tools.clone());
    let allowed_skills = clean_optional_string_list(input.allowed_skills.clone());
    let body = normalize_body(&input.body);
    let rel_path = format!("presets/{id}.md");

    let fm = AssetFrontmatter {
        id: Some(id.clone()),
        name: Some(name.clone()),
        description: (!description.is_empty()).then_some(description.clone()),
        enabled: Some(input.enabled),
        default_model: default_model.clone(),
        default_reasoning_effort: input.default_reasoning_effort,
        default_approval_mode: input.default_approval_mode,
        allowed_tools: allowed_tools.clone(),
        allowed_skills: allowed_skills.clone(),
        ..AssetFrontmatter::default()
    };
    write_markdown_asset(
        &app_config_dir.join("presets"),
        &format!("{id}.md"),
        &rel_path,
        &fm,
        &body,
    )?;

    Ok(PresetSpec {
        id,
        name,
        description,
        source: AssetSource::UserGlobal,
        readonly: false,
        enabled: input.enabled,
        body,
        source_path: Some(rel_path),
        default_model,
        default_reasoning_effort: input.default_reasoning_effort,
        default_approval_mode: input.default_approval_mode,
        allowed_tools,
        allowed_skills,
    })
}

/// 删除用户全局角色预设 `<app_config_dir>/presets/<id>.md`（禁止删除内置 `code-assistant`）。
pub fn delete_preset(app_config_dir: &Path, id: &str) -> Result<bool, PromptAssetError> {
    let valid_id = validate_preset_writable_id(id)?;
    delete_markdown_asset(app_config_dir, "presets", &valid_id)
}

/// 原子创建或覆写用户全局规则 `<app_config_dir>/rules/<id>.md`。
pub fn save_rule(
    app_config_dir: &Path,
    input: &SaveRuleInput,
) -> Result<RuleDocument, PromptAssetError> {
    let id = validate_asset_slug(&input.id)?;
    let title = clean_optional_text(Some(input.title.clone())).unwrap_or_else(|| id.clone());
    let description = clean_optional_text(Some(input.description.clone())).unwrap_or_default();
    let paths: Vec<String> = input
        .paths
        .iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    let body = normalize_body(&input.body);
    let rel_path = format!("rules/{id}.md");

    let fm = AssetFrontmatter {
        id: Some(id.clone()),
        title: Some(title.clone()),
        description: (!description.is_empty()).then_some(description.clone()),
        enabled: Some(input.enabled),
        paths: paths.clone(),
        ..AssetFrontmatter::default()
    };
    write_markdown_asset(
        &app_config_dir.join("rules"),
        &format!("{id}.md"),
        &rel_path,
        &fm,
        &body,
    )?;

    Ok(RuleDocument {
        id,
        title,
        description,
        enabled: input.enabled,
        source: AssetSource::UserGlobal,
        source_path: rel_path,
        body,
        paths,
    })
}

/// 原子切换用户全局规则 `<app_config_dir>/rules/<id>.md` 的 `enabled` 状态。
pub fn set_rule_enabled(
    app_config_dir: &Path,
    id: &str,
    enabled: bool,
) -> Result<RuleDocument, PromptAssetError> {
    let valid_id = validate_asset_slug(id)?;
    let rel_path = format!("rules/{valid_id}.md");
    let Some(dir) = verify_existing_dir_no_create(app_config_dir, &["rules"])? else {
        return Err(PromptAssetError::NotFound(format!(
            "全局规则 `{valid_id}` 不存在"
        )));
    };
    let path = dir.join(format!("{valid_id}.md"));
    if !probe_regular_non_link(&path, &rel_path)? {
        return Err(PromptAssetError::NotFound(format!(
            "全局规则 `{valid_id}` 不存在"
        )));
    }
    let raw = read_checked_utf8(&path, &rel_path)?;
    let mut parsed = parse_markdown_frontmatter::<AssetFrontmatter>(&raw).map_err(|err| {
        PromptAssetError::InvalidInput(format!("解析 `{rel_path}` frontmatter 失败：{err}"))
    })?;
    parsed.frontmatter.enabled = Some(enabled);
    if parsed.frontmatter.id.is_none() {
        parsed.frontmatter.id = Some(valid_id);
    }
    let doc =
        render_markdown_doc(&parsed.frontmatter, &parsed.body).map_err(PromptAssetError::Io)?;
    write_file_atomic(&path, doc.as_bytes())?;
    Ok(build_rule_from_parsed(
        rel_path,
        AssetSource::UserGlobal,
        parsed.frontmatter,
        parsed.body,
    ))
}

/// 删除用户全局规则 `<app_config_dir>/rules/<id>.md`。
pub fn delete_rule(app_config_dir: &Path, id: &str) -> Result<bool, PromptAssetError> {
    let valid_id = validate_asset_slug(id)?;
    delete_markdown_asset(app_config_dir, "rules", &valid_id)
}

/// 原子创建或覆写用户全局快捷模板 `<app_config_dir>/templates/<id>.md`。
pub fn save_template(
    app_config_dir: &Path,
    input: &SaveTemplateInput,
) -> Result<PromptTemplate, PromptAssetError> {
    let id = validate_template_slug(&input.id)?;
    let args = normalize_and_validate_args(input.args.clone())?;
    let title = clean_optional_text(Some(input.title.clone())).unwrap_or_else(|| id.clone());
    let description = clean_optional_text(Some(input.description.clone())).unwrap_or_default();
    let body = normalize_body(&input.body);
    let rel_path = format!("templates/{id}.md");

    let fm = TemplateFrontmatter {
        id: Some(id.clone()),
        title: Some(title.clone()),
        name: None,
        description: (!description.is_empty()).then_some(description.clone()),
        args: args.clone(),
    };
    write_markdown_asset(
        &app_config_dir.join("templates"),
        &format!("{id}.md"),
        &rel_path,
        &fm,
        &body,
    )?;

    Ok(PromptTemplate {
        id,
        title,
        description,
        source: AssetSource::UserGlobal,
        readonly: false,
        source_path: rel_path,
        args,
        body,
    })
}

/// 删除用户全局快捷模板 `<app_config_dir>/templates/<id>.md`。
pub fn delete_template(app_config_dir: &Path, id: &str) -> Result<bool, PromptAssetError> {
    let valid_id = validate_asset_slug(id)?;
    delete_markdown_asset(app_config_dir, "templates", &valid_id)
}

/// 安全删除用户全局技能目录 `<app_config_dir>/skills/<id>/`（规范化边界复核防软链误删外部目录）。
pub fn delete_skill(app_config_dir: &Path, id: &str) -> Result<bool, PromptAssetError> {
    let valid_id = validate_asset_slug(id)?;
    let Some(skills_dir) = verify_existing_dir_no_create(app_config_dir, &["skills"])? else {
        return Ok(false);
    };
    let target = skills_dir.join(&valid_id);
    match fs::symlink_metadata(&target) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => {
            return Err(PromptAssetError::Io(format!(
                "读取技能目录 `skills/{valid_id}` 元数据失败：{err}"
            )));
        }
        Ok(meta) if is_symlink_or_reparse_link(&target, &meta) || !meta.is_dir() => {
            return Err(PromptAssetError::SecurityViolation(format!(
                "拒绝删除非真实目录或符号链接技能条目 `skills/{valid_id}`"
            )));
        }
        Ok(_) => {}
    }
    let canon_skills = fs::canonicalize(&skills_dir)
        .map_err(|err| PromptAssetError::Io(format!("规范化 `skills` 目录失败：{err}")))?;
    let canon_target = fs::canonicalize(&target).map_err(|err| {
        PromptAssetError::Io(format!("规范化技能目录 `skills/{valid_id}` 失败：{err}"))
    })?;
    if !canon_target
        .parent()
        .is_some_and(|parent| paths_equivalent(parent, &canon_skills))
    {
        return Err(PromptAssetError::SecurityViolation(format!(
            "技能目录 `skills/{valid_id}` 规范化路径越界，已拒绝删除"
        )));
    }
    verify_tree_contains_no_links(&canon_target)?;
    fs::remove_dir_all(&canon_target).map_err(|err| {
        PromptAssetError::Io(format!("删除技能目录 `skills/{valid_id}` 失败：{err}"))
    })?;
    Ok(true)
}

fn write_markdown_asset<T: Serialize>(
    target_dir: &Path,
    file_name: &str,
    rel_path: &str,
    frontmatter: &T,
    body: &str,
) -> Result<(), PromptAssetError> {
    let doc = render_markdown_doc(frontmatter, body).map_err(PromptAssetError::Io)?;
    if doc.len() > MAX_ASSET_FILE_READ_BYTES {
        return Err(PromptAssetError::LimitExceeded(format!(
            "资产文件 `{rel_path}` 大小 {} 字节超过单文件读取上限 {MAX_ASSET_FILE_READ_BYTES} 字节",
            doc.len()
        )));
    }
    let dir = ensure_safe_asset_dir(target_dir)?;
    let path = dir.join(file_name);
    let _existed = probe_regular_non_link(&path, rel_path)?;
    write_file_atomic(&path, doc.as_bytes())
}

fn delete_markdown_asset(
    app_config_dir: &Path,
    subdir: &str,
    valid_id: &str,
) -> Result<bool, PromptAssetError> {
    let Some(dir) = verify_existing_dir_no_create(app_config_dir, &[subdir])? else {
        return Ok(false);
    };
    let rel_path = format!("{subdir}/{valid_id}.md");
    remove_checked_file(&dir.join(format!("{valid_id}.md")), &rel_path)
}

fn normalize_body(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .trim_matches(['\r', '\n'])
        .to_owned()
}
