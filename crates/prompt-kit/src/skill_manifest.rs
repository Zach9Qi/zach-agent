//! `SKILL.md` frontmatter、`metadata` 兼容与旁路 `zach.yaml` 扩展解析（包内复用）。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer};
use workspace_sandbox::{PathCheckOutcome, WorkspacePathValidator};

use crate::frontmatter::{clean_optional_string_list, clean_optional_text, parse_yaml_with_budget};
use crate::fs_guard::read_bounded_utf8;
use crate::skills::validate_skill_id;
use crate::types::{PromptDiagnostic, PromptDiagnosticKind, SkillContextMode, SkillInvocationMode};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillExtensionsYaml {
    #[serde(default, alias = "display_name", alias = "display-name")]
    pub(crate) display_name: Option<String>,
    #[serde(default)]
    pub(crate) icon: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string_list")]
    pub(crate) domains: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) invocation: Option<SkillInvocationMode>,
    #[serde(
        default,
        alias = "disable_model_invocation",
        alias = "disable-model-invocation",
        deserialize_with = "deserialize_opt_bool"
    )]
    pub(crate) disable_model_invocation: Option<bool>,
    #[serde(
        default,
        alias = "required_tools",
        alias = "required-tools",
        deserialize_with = "deserialize_opt_string_list"
    )]
    pub(crate) required_tools: Option<Vec<String>>,
    #[serde(
        default,
        alias = "restricted_tools",
        alias = "restricted-tools",
        deserialize_with = "deserialize_opt_string_list"
    )]
    pub(crate) restricted_tools: Option<Vec<String>>,
    #[serde(default, alias = "context_mode", alias = "context-mode")]
    pub(crate) context_mode: Option<SkillContextMode>,
}

impl SkillExtensionsYaml {
    pub(crate) fn normalized_invocation(&self) -> Option<SkillInvocationMode> {
        self.invocation.or_else(|| {
            self.disable_model_invocation.map(|dis| {
                if dis {
                    SkillInvocationMode::ManualOnly
                } else {
                    SkillInvocationMode::Auto
                }
            })
        })
    }

    pub(crate) fn merge(self, over: Self) -> Self {
        let invocation = over
            .normalized_invocation()
            .or_else(|| self.normalized_invocation());
        Self {
            display_name: clean_optional_text(over.display_name)
                .or_else(|| clean_optional_text(self.display_name)),
            icon: clean_optional_text(over.icon).or_else(|| clean_optional_text(self.icon)),
            domains: over.domains.or(self.domains),
            invocation,
            disable_model_invocation: None,
            required_tools: over.required_tools.or(self.required_tools),
            restricted_tools: over.restricted_tools.or(self.restricted_tools),
            context_mode: over.context_mode.or(self.context_mode),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillMdFrontmatter {
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[serde(default)]
    pub(crate) compatibility: Option<String>,
    #[serde(
        default,
        alias = "disable_model_invocation",
        alias = "disable-model-invocation",
        deserialize_with = "deserialize_opt_bool"
    )]
    pub(crate) disable_model_invocation: Option<bool>,
    #[serde(default)]
    pub(crate) metadata: Option<serde_json::Value>,
}

fn deserialize_opt_string_list<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        List(Vec<String>),
        Single(String),
    }
    let Some(raw) = Option::<StringOrVec>::deserialize(d)? else {
        return Ok(None);
    };
    let items = match raw {
        StringOrVec::List(list) => list,
        StringOrVec::Single(s) => s.split(',').map(|p| p.trim().to_owned()).collect(),
    };
    Ok(clean_optional_string_list(Some(items)))
}

fn deserialize_opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BoolOrStr {
        Bool(bool),
        Str(String),
    }
    match Option::<BoolOrStr>::deserialize(d)? {
        None => Ok(None),
        Some(BoolOrStr::Bool(b)) => Ok(Some(b)),
        Some(BoolOrStr::Str(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(Some(true)),
            "false" | "0" | "no" => Ok(Some(false)),
            _ => Err(serde::de::Error::custom(format!(
                "无效布尔字符串 `{}`",
                s.trim()
            ))),
        },
    }
}

pub(crate) fn warn(
    diags: &mut Vec<PromptDiagnostic>,
    kind: PromptDiagnosticKind,
    msg: String,
    path: Option<String>,
) {
    diags.push(PromptDiagnostic::warning(kind, msg, path));
}

pub(crate) fn validate_subfile(
    root_val: &WorkspacePathValidator,
    skill_val: &WorkspacePathValidator,
    sub_rel: &str,
    file_name: &str,
    diags: &mut Vec<PromptDiagnostic>,
) -> Option<PathBuf> {
    let full_rel = format!("{sub_rel}/{file_name}");
    match (skill_val.validate(file_name), root_val.validate(&full_rel)) {
        (PathCheckOutcome::Violation(v), _) | (_, PathCheckOutcome::Violation(v)) => {
            warn(
                diags,
                PromptDiagnosticKind::PathEscapeBlocked,
                format!("已拦截越界技能文件 `{full_rel}`：{}", v.reason()),
                Some(full_rel),
            );
            None
        }
        (
            PathCheckOutcome::InsideWorkspace {
                resolved_path,
                exists: true,
                ..
            },
            PathCheckOutcome::InsideWorkspace { exists: true, .. },
        ) => Some(resolved_path),
        _ => None,
    }
}

pub(crate) fn resolve_skill_identity(
    dir_name: &str,
    fm_name: Option<String>,
    md_rel: &str,
    diags: &mut Vec<PromptDiagnostic>,
) -> Option<(String, String)> {
    let cleaned = clean_optional_text(fm_name);
    if let Some(ref raw) = cleaned {
        if raw.contains(['/', '\\', ':']) || raw.contains("..") || raw.chars().any(char::is_control)
        {
            warn(
                diags,
                PromptDiagnosticKind::FrontmatterParseError,
                format!("技能 `{md_rel}` 的 `name` `{raw}` 含非法路径或控制字符"),
                Some(md_rel.to_owned()),
            );
            return None;
        }
        if let Ok(valid) = validate_skill_id(raw) {
            return Some((valid, raw.clone()));
        }
    }
    validate_skill_id(dir_name)
        .map(|id| {
            let disp = cleaned.unwrap_or_else(|| id.clone());
            (id, disp)
        })
        .map_err(|e| {
            warn(
                diags,
                PromptDiagnosticKind::FrontmatterParseError,
                format!("技能 `{md_rel}` 标识非法：{e}"),
                Some(md_rel.to_owned()),
            );
        })
        .ok()
}

pub(crate) fn parse_metadata_extensions(
    metadata: Option<serde_json::Value>,
    md_rel: &str,
    diags: &mut Vec<PromptDiagnostic>,
) -> Option<SkillExtensionsYaml> {
    let Some(val) = metadata.filter(|v| !v.is_null()) else {
        return Some(SkillExtensionsYaml::default());
    };
    let serde_json::Value::Object(map) = val else {
        warn(
            diags,
            PromptDiagnosticKind::FrontmatterParseError,
            format!("技能 `{md_rel}` 的 `metadata` 必须为对象"),
            Some(md_rel.to_owned()),
        );
        return None;
    };
    let direct: SkillExtensionsYaml =
        serde_json::from_value(serde_json::Value::Object(map.clone()))
            .map_err(|e| {
                warn(
                    diags,
                    PromptDiagnosticKind::FrontmatterParseError,
                    format!("解析 `{md_rel}` 的 `metadata` 失败：{e}"),
                    Some(md_rel.to_owned()),
                );
            })
            .ok()?;
    let nested = match map.get("zach") {
        None | Some(serde_json::Value::Null) => SkillExtensionsYaml::default(),
        Some(v @ serde_json::Value::Object(_)) => serde_json::from_value(v.clone())
            .map_err(|e| {
                warn(
                    diags,
                    PromptDiagnosticKind::FrontmatterParseError,
                    format!("解析 `{md_rel}` 的 `metadata.zach` 失败：{e}"),
                    Some(md_rel.to_owned()),
                );
            })
            .ok()?,
        Some(_) => {
            warn(
                diags,
                PromptDiagnosticKind::FrontmatterParseError,
                format!("技能 `{md_rel}` 的 `metadata.zach` 必须为对象"),
                Some(md_rel.to_owned()),
            );
            return None;
        }
    };
    Some(direct.merge(nested))
}

pub(crate) fn load_optional_zach_yaml(
    root_val: &WorkspacePathValidator,
    skill_val: &WorkspacePathValidator,
    sub_rel: &str,
    diags: &mut Vec<PromptDiagnostic>,
) -> Option<SkillExtensionsYaml> {
    let zach_rel = format!("{sub_rel}/zach.yaml");
    let before = diags.len();
    let Some(path) = validate_subfile(root_val, skill_val, sub_rel, "zach.yaml", diags) else {
        let escaped = diags[before..]
            .iter()
            .any(|d| d.kind == PromptDiagnosticKind::PathEscapeBlocked);
        return (!escaped).then(SkillExtensionsYaml::default);
    };
    if !fs::metadata(&path).is_ok_and(|m| m.is_file()) {
        warn(
            diags,
            PromptDiagnosticKind::AssetReadError,
            format!("技能配置 `{zach_rel}` 不是常规文件，已拒绝加载"),
            Some(zach_rel),
        );
        return None;
    }
    let before_read = diags.len();
    let raw = read_bounded_utf8(&path, &zach_rel, diags)?;
    if diags[before_read..]
        .iter()
        .any(|d| d.kind == PromptDiagnosticKind::FileReadCapped)
    {
        warn(
            diags,
            PromptDiagnosticKind::FrontmatterParseError,
            format!("技能配置 `{zach_rel}` 超出 256 KiB 读取上限，安全起见已拒绝加载该技能"),
            Some(zach_rel),
        );
        return None;
    }
    if raw.trim().is_empty() {
        return Some(SkillExtensionsYaml::default());
    }
    parse_yaml_with_budget::<Option<SkillExtensionsYaml>>(&raw)
        .map(|opt| opt.unwrap_or_default())
        .map_err(|e| {
            warn(
                diags,
                PromptDiagnosticKind::FrontmatterParseError,
                format!("解析 `{zach_rel}` 失败（安全起见已忽略该技能）：{e}"),
                Some(zach_rel),
            );
        })
        .ok()
}
