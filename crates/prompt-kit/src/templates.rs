//! 快捷模板（`templates/*.md`）安全发现、YAML frontmatter 解析与单遍防注入变量展开（ADR-0032 第 5 节）。
//!
//! 约束：
//! - 作用域优先级：`已信任工作区 .agents/templates/*.md > 用户全局 <app_config_dir>/templates/*.md`；未信任工作区绝不扫描；
//! - 保留系统斜杠命令名（`compact`、`skill`）禁止注册为模板；
//! - 展开器严格单遍扫描原始模板正文，替换值（`{{input}}`、`{{date}}`、`{{arg}}`）绝不二次扫描，未知占位符原样保留；
//! - 快捷模板仅展开为用户消息原文，绝不进入 `SystemPrompt` 与模型 L1 目录。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize};
use workspace_sandbox::snapshot_path_key;

use crate::asset_store::validate_asset_slug;
use crate::cache_key::resolve_safe_date;
use crate::frontmatter::{clean_optional_text, parse_markdown_frontmatter};
use crate::fs_guard::{init_validator, read_bounded_utf8, scan_markdown_entries};
use crate::types::{AssetSource, PromptAssetError, PromptDiagnostic, PromptDiagnosticKind};

/// 保留的系统斜杠命令名黑名单（禁止与内置 `/compact` 或 `/skill:<name>` 冲突）。
pub const RESERVED_TEMPLATE_SLUGS: &[&str] = &["compact", "skill"];

/// 判断给定模板 slug 是否命中系统斜杠命令保留黑名单（大小写不敏感）。
#[must_use]
pub fn is_reserved_template_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    RESERVED_TEMPLATE_SLUGS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(trimmed))
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 快捷模板具名参数规格。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateArgSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        alias = "default_value",
        alias = "default",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_value: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
}

/// 已发现并经校验的快捷模板规格。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub title: String,
    pub description: String,
    pub source: AssetSource,
    pub readonly: bool,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<TemplateArgSpec>,
    pub body: String,
}

/// 快捷模板发现结果（按 `id` 字典序排列，空间级覆盖同 ID 全局模板）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateDiscoveryReport {
    pub templates: Vec<PromptTemplate>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

/// 单遍模板变量展开输入（`{{input}}`、`{{date}}` 与具名参数映射）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpandTemplateInput {
    pub input: String,
    pub date: Option<String>,
    pub args: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TemplateFrontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_template_args"
    )]
    pub args: Vec<TemplateArgSpec>,
}

fn deserialize_template_args<'de, D>(deserializer: D) -> Result<Vec<TemplateArgSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ArgEntry {
        NameOnly(String),
        Full(TemplateArgSpec),
    }

    let Some(items) = Option::<Vec<ArgEntry>>::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .map(|entry| match entry {
            ArgEntry::NameOnly(name) => TemplateArgSpec {
                name,
                ..TemplateArgSpec::default()
            },
            ArgEntry::Full(spec) => spec,
        })
        .collect())
}

pub(crate) fn normalize_and_validate_args(
    args: Vec<TemplateArgSpec>,
) -> Result<Vec<TemplateArgSpec>, PromptAssetError> {
    let mut cleaned = Vec::with_capacity(args.len());
    let mut seen = HashSet::with_capacity(args.len());
    for raw in args {
        let name = raw.name.trim().to_owned();
        let valid_name = !name.is_empty()
            && name.len() <= 64
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid_name {
            return Err(PromptAssetError::InvalidInput(format!(
                "模板参数名 `{name}` 格式非法，须匹配 `[A-Za-z0-9][A-Za-z0-9_-]{{0,63}}`"
            )));
        }
        if !seen.insert(name.clone()) {
            return Err(PromptAssetError::InvalidInput(format!(
                "模板参数 `{name}` 重复声明"
            )));
        }
        cleaned.push(TemplateArgSpec {
            name,
            label: clean_optional_text(raw.label),
            description: clean_optional_text(raw.description),
            default_value: clean_optional_text(raw.default_value),
            required: raw.required,
        });
    }
    Ok(cleaned)
}

/// 发现用户全局 `<app_config_dir>/templates/*.md`。
#[must_use]
pub fn discover_global_templates(app_config_dir: Option<&Path>) -> TemplateDiscoveryReport {
    discover_templates(app_config_dir, None, false)
}

/// 发现已信任工作区 `.agents/templates/*.md`；未信任或未绑定工作区时直接返回空。
#[must_use]
pub fn discover_workspace_templates(
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
) -> TemplateDiscoveryReport {
    if !workspace_trusted || workspace_root.is_none() {
        return TemplateDiscoveryReport::default();
    }
    discover_templates(None, workspace_root, true)
}

/// 发现并合并全部作用域的快捷模板（优先级：`已信任空间级 > 用户全局`，按 `id` 字典序排列）。
#[must_use]
pub fn discover_templates(
    app_config_dir: Option<&Path>,
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
) -> TemplateDiscoveryReport {
    let mut diagnostics = Vec::new();
    let mut by_id: BTreeMap<String, PromptTemplate> = BTreeMap::new();
    let mut seen_paths = HashSet::new();

    if workspace_trusted
        && let Some(ws) = workspace_root
        && let Some(validator) = init_validator(ws, "工作区", &mut diagnostics)
    {
        scan_template_dir(
            &validator,
            ".agents/templates",
            AssetSource::Workspace,
            &mut seen_paths,
            &mut by_id,
            &mut diagnostics,
        );
    }

    if let Some(cfg) = app_config_dir
        && let Some(validator) = init_validator(cfg, "应用配置", &mut diagnostics)
    {
        scan_template_dir(
            &validator,
            "templates",
            AssetSource::UserGlobal,
            &mut seen_paths,
            &mut by_id,
            &mut diagnostics,
        );
    }

    TemplateDiscoveryReport {
        templates: by_id.into_values().collect(),
        diagnostics,
    }
}

fn scan_template_dir(
    validator: &workspace_sandbox::WorkspacePathValidator,
    dir_rel: &str,
    source: AssetSource,
    seen_paths: &mut HashSet<String>,
    by_id: &mut BTreeMap<String, PromptTemplate>,
    diagnostics: &mut Vec<PromptDiagnostic>,
) {
    let mut tier_ids = HashSet::new();
    for (rel_path, resolved) in scan_markdown_entries(validator, dir_rel, diagnostics) {
        if !seen_paths.insert(snapshot_path_key(&resolved)) {
            continue;
        }
        let Some(raw) = read_bounded_utf8(&resolved, &rel_path, diagnostics) else {
            continue;
        };
        let parsed = match parse_markdown_frontmatter::<TemplateFrontmatter>(&raw) {
            Ok(p) => p,
            Err(err) => {
                diagnostics.push(PromptDiagnostic::warning(
                    PromptDiagnosticKind::FrontmatterParseError,
                    format!("解析快捷模板 `{rel_path}` 的 YAML frontmatter 失败：{err}"),
                    Some(rel_path),
                ));
                continue;
            }
        };
        let fm = parsed.frontmatter;
        let stem = Path::new(&rel_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&rel_path);
        let raw_id = clean_optional_text(fm.id).unwrap_or_else(|| stem.to_owned());
        if is_reserved_template_slug(&raw_id) {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::TemplateIdConflict,
                format!("快捷模板 `{rel_path}` 使用了保留系统斜杠命令名 `{raw_id}`，已忽略"),
                Some(rel_path),
            ));
            continue;
        }
        let Ok(id) = validate_asset_slug(&raw_id) else {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::FrontmatterParseError,
                format!("快捷模板 `{rel_path}` 的 ID `{raw_id}` 不符合 slug 规范，已忽略"),
                Some(rel_path),
            ));
            continue;
        };
        if !tier_ids.insert(id.clone()) {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::TemplateIdConflict,
                format!("同级快捷模板 `{rel_path}` 声明了重复 ID `{id}`，已忽略"),
                Some(rel_path),
            ));
            continue;
        }
        let args = match normalize_and_validate_args(fm.args) {
            Ok(valid) => valid,
            Err(err) => {
                diagnostics.push(PromptDiagnostic::warning(
                    PromptDiagnosticKind::FrontmatterParseError,
                    format!("快捷模板 `{rel_path}` 参数配置非法：{err}"),
                    Some(rel_path),
                ));
                continue;
            }
        };
        let title = clean_optional_text(fm.title)
            .or_else(|| clean_optional_text(fm.name))
            .unwrap_or_else(|| id.clone());
        let template = PromptTemplate {
            id: id.clone(),
            title,
            description: clean_optional_text(fm.description).unwrap_or_default(),
            readonly: !matches!(source, AssetSource::UserGlobal),
            source: source.clone(),
            source_path: rel_path,
            args,
            body: parsed.body,
        };
        by_id.entry(id).or_insert(template);
    }
}

/// 对模板正文执行单遍安全变量展开（支持 `{{input}}`、`{{date}}`、`{{arg}}`；未知占位符原样保留）。
#[must_use]
pub fn expand_template_body(body: &str, input: &ExpandTemplateInput) -> String {
    expand_with_specs(body, &[], input)
}

/// 对已发现的 `PromptTemplate` 执行单遍安全变量展开（未传入的具名参数回退为 `default_value`）。
#[must_use]
pub fn expand_template(template: &PromptTemplate, input: &ExpandTemplateInput) -> String {
    expand_with_specs(&template.body, &template.args, input)
}

fn expand_with_specs(
    body: &str,
    arg_specs: &[TemplateArgSpec],
    input: &ExpandTemplateInput,
) -> String {
    let safe_date = resolve_safe_date(input.date.as_deref());
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0;

    while cursor < body.len() {
        let Some(open_rel) = body[cursor..].find("{{") else {
            out.push_str(&body[cursor..]);
            break;
        };
        let open = cursor + open_rel;
        out.push_str(&body[cursor..open]);

        let rest = &body[open + 2..];
        let Some(close_rel) = rest.find("}}") else {
            out.push_str(&body[open..]);
            break;
        };
        let inside = &rest[..close_rel];
        if let Some(nested_rel) = inside.find("{{") {
            out.push_str(&body[open..open + 2 + nested_rel]);
            cursor = open + 2 + nested_rel;
            continue;
        }
        if inside.contains('\n') || inside.contains('\r') {
            out.push_str(&body[open..open + 2]);
            cursor = open + 2;
            continue;
        }

        let key = inside.trim();
        let token_end = open + 2 + close_rel + 2;
        if key == "input" {
            out.push_str(&input.input);
        } else if key == "date" {
            out.push_str(&safe_date);
        } else if !key.is_empty() && !key.chars().any(char::is_whitespace) {
            if let Some(val) = input.args.get(key).map(String::as_str).or_else(|| {
                arg_specs
                    .iter()
                    .find(|spec| spec.name == key)
                    .and_then(|spec| spec.default_value.as_deref())
            }) {
                out.push_str(val);
            } else {
                out.push_str(&body[open..token_end]);
            }
        } else {
            out.push_str(&body[open..token_end]);
        }
        cursor = token_end;
    }

    out
}
