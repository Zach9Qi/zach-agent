//! Markdown YAML frontmatter 分割与受控预算解析（基于 `serde-saphyr`）。

use agent_core::{ApprovalMode, ReasoningEffort};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

/// 拆解后的 Markdown frontmatter 与正文结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMarkdown<T> {
    pub frontmatter: T,
    pub body: String,
    pub has_frontmatter: bool,
}

/// 预设与规则共享的 Markdown YAML frontmatter 契约。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetFrontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(
        default,
        alias = "default_model",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<String>,
    #[serde(
        default,
        alias = "default_reasoning_effort",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_reasoning_effort"
    )]
    pub default_reasoning_effort: Option<ReasoningEffort>,
    #[serde(
        default,
        alias = "default_approval_mode",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_approval_mode"
    )]
    pub default_approval_mode: Option<ApprovalMode>,
    #[serde(
        default,
        alias = "allowed_tools",
        skip_serializing_if = "Option::is_none"
    )]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(
        default,
        alias = "allowed_skills",
        skip_serializing_if = "Option::is_none"
    )]
    pub allowed_skills: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default_vec"
    )]
    pub paths: Vec<String>,
}

fn deserialize_null_default_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<Vec<String>>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

fn deserialize_optional_reasoning_effort<'de, D>(
    deserializer: D,
) -> Result<Option<ReasoningEffort>, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(raw) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "none" | "off" => Ok(Some(ReasoningEffort::Off)),
        "minimal" => Ok(Some(ReasoningEffort::Minimal)),
        "low" => Ok(Some(ReasoningEffort::Low)),
        "medium" => Ok(Some(ReasoningEffort::Medium)),
        "high" => Ok(Some(ReasoningEffort::High)),
        "xhigh" | "x_high" | "x-high" => Ok(Some(ReasoningEffort::XHigh)),
        "max" => Ok(Some(ReasoningEffort::Max)),
        _ => Err(serde::de::Error::custom(format!(
            "未知推理强度 `defaultReasoningEffort`: `{trimmed}`"
        ))),
    }
}

fn deserialize_optional_approval_mode<'de, D>(
    deserializer: D,
) -> Result<Option<ApprovalMode>, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(raw) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed {
        "read_only" | "readOnly" | "read-only" => Ok(Some(ApprovalMode::ReadOnly)),
        "auto_edit" | "autoEdit" | "auto-edit" => Ok(Some(ApprovalMode::AutoEdit)),
        "full_auto" | "fullAuto" | "full-auto" => Ok(Some(ApprovalMode::FullAuto)),
        _ => Err(serde::de::Error::custom(format!(
            "未知审批模式 `defaultApprovalMode`: `{trimmed}`"
        ))),
    }
}

/// 剥离前导 UTF-8 BOM 并拆出顶层 YAML frontmatter 与正文。
///
/// 仅当首行（去空白尾）严格为 `---` 且后续存在独立关闭行 `---` 时视为有效 frontmatter；
/// 未闭合的 `---` 视为普通 Markdown 分隔线，整体作为正文处理。
#[must_use]
pub fn split_frontmatter(raw: &str) -> (Option<String>, String) {
    let without_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let normalized = without_bom.replace("\r\n", "\n");
    let mut lines = normalized.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return (None, String::new());
    };
    if first.trim_end_matches(['\n', ' ', '\t']) != "---" {
        return (None, normalized);
    }

    let first_len = first.len();
    let mut offset = first_len;
    for line in lines {
        let line_len = line.len();
        if line.trim_end_matches(['\n', ' ', '\t']) == "---" {
            let yaml = normalized[first_len..offset].to_owned();
            let body = normalized[offset + line_len..].to_owned();
            return (Some(yaml), body);
        }
        offset += line_len;
    }

    (None, normalized)
}

/// 在受限预算下解析 YAML 字符串（防止别名炸弹与深层递归）。
pub fn parse_yaml_with_budget<T: DeserializeOwned>(yaml: &str) -> Result<T, String> {
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_documents: 1,
            max_depth: 16,
            max_aliases: 32,
            max_anchors: 32,
            max_events: 4096,
        },
    };
    serde_saphyr::from_str_with_options(yaml, options).map_err(|err| err.to_string())
}

/// 解析带可选 YAML frontmatter 的 Markdown 文档。
pub fn parse_markdown_frontmatter<T: DeserializeOwned + Default>(
    raw: &str,
) -> Result<ParsedMarkdown<T>, String> {
    let (yaml_opt, body) = split_frontmatter(raw);
    let trimmed_body = body.trim_matches(['\r', '\n']).to_owned();
    match yaml_opt {
        None => Ok(ParsedMarkdown {
            frontmatter: T::default(),
            body: trimmed_body,
            has_frontmatter: false,
        }),
        Some(yaml) if yaml.trim().is_empty() => Ok(ParsedMarkdown {
            frontmatter: T::default(),
            body: trimmed_body,
            has_frontmatter: true,
        }),
        Some(yaml) => {
            let frontmatter = parse_yaml_with_budget(&yaml)?;
            Ok(ParsedMarkdown {
                frontmatter,
                body: trimmed_body,
                has_frontmatter: true,
            })
        }
    }
}

/// 将任意可序列化结构输出为标准 YAML 文本（供资产落盘与往返测试使用）。
pub fn serialize_yaml_string<T: Serialize>(value: &T) -> Result<String, String> {
    serde_saphyr::to_string(value).map_err(|err| err.to_string())
}

/// 将 YAML frontmatter 与 Markdown 正文渲染为规范、可无损往返读取的文档文本。
pub(crate) fn render_markdown_doc<T: Serialize>(
    frontmatter: &T,
    body: &str,
) -> Result<String, String> {
    let yaml_raw = serialize_yaml_string(frontmatter)?;
    let yaml_trimmed = yaml_raw.trim();
    let yaml_block = if yaml_trimmed.is_empty() {
        "{}"
    } else {
        yaml_trimmed
    };
    let clean_body = body.replace("\r\n", "\n");
    let clean_body = clean_body.trim_matches(['\r', '\n']);
    if clean_body.is_empty() {
        Ok(format!("---\n{yaml_block}\n---\n"))
    } else {
        Ok(format!("---\n{yaml_block}\n---\n\n{clean_body}\n"))
    }
}

/// 清理可选字符串（去首尾空白并将空串归一为 `None`）。
#[must_use]
pub fn clean_optional_text(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// 清理并去重可选字符串列表（保留原序，空列表保留为 `Some(Vec::new())` 以区分 `None`）。
#[must_use]
pub fn clean_optional_string_list(list: Option<Vec<String>>) -> Option<Vec<String>> {
    list.map(|items| {
        let mut seen = Vec::with_capacity(items.len());
        for raw in items {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !seen.iter().any(|existing| existing == trimmed) {
                seen.push(trimmed.to_owned());
            }
        }
        seen
    })
}
