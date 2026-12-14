//! 结构化提示词诊断模型（截断、越界拦截、YAML 解析错误与预设冲突/缺失）。

use serde::{Deserialize, Serialize};

/// 提示词编译与资产发现诊断严重程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

/// 结构化诊断分类枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDiagnosticKind {
    PresetMissing,
    PresetIdConflict,
    PathEscapeBlocked,
    FileReadCapped,
    RuleTruncated,
    ProfileTruncated,
    FrontmatterParseError,
    AssetReadError,
    SkillMissingTools,
    SkillIdConflict,
    TemplateIdConflict,
}

impl PromptDiagnosticKind {
    /// 与契约一致的稳定诊断代码字符串。
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PresetMissing => "preset_missing",
            Self::PresetIdConflict => "preset_id_conflict",
            Self::PathEscapeBlocked => "path_escape_blocked",
            Self::FileReadCapped => "file_read_capped",
            Self::RuleTruncated => "rule_truncated",
            Self::ProfileTruncated => "profile_truncated",
            Self::FrontmatterParseError => "frontmatter_parse_error",
            Self::AssetReadError => "asset_read_error",
            Self::SkillMissingTools => "skill_missing_tools",
            Self::SkillIdConflict => "skill_id_conflict",
            Self::TemplateIdConflict => "template_id_conflict",
        }
    }
}

/// 结构化编译与发现诊断条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptDiagnostic {
    pub kind: PromptDiagnosticKind,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_bytes: Option<u64>,
}

impl PromptDiagnostic {
    /// 构造一般警告诊断项。
    #[must_use]
    pub fn warning(
        kind: PromptDiagnosticKind,
        message: impl Into<String>,
        source_path: Option<String>,
    ) -> Self {
        Self {
            kind,
            severity: DiagnosticSeverity::Warning,
            code: kind.code().to_owned(),
            message: message.into(),
            source_path,
            original_bytes: None,
            kept_bytes: None,
        }
    }

    /// 构造带截断字节明细的诊断项。
    #[must_use]
    pub fn truncation(
        kind: PromptDiagnosticKind,
        message: impl Into<String>,
        source_path: impl Into<String>,
        original_bytes: u64,
        kept_bytes: u64,
    ) -> Self {
        Self {
            kind,
            severity: DiagnosticSeverity::Warning,
            code: kind.code().to_owned(),
            message: message.into(),
            source_path: Some(source_path.into()),
            original_bytes: Some(original_bytes),
            kept_bytes: Some(kept_bytes),
        }
    }
}
