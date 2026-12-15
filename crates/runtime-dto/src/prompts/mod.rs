//! 提示词、角色预设与生效预览 IPC DTO（ADR-0032 第 2、3、5 节）。
//!
//! 导出至独立第 7 域 `prompts/`，保持与 `prompt-kit` 领域枚举一致的线协议语义，
//! 不引入 `prompt-kit` 依赖，并严格遵守输出零 `null`、零 `bigint` 与输入 `deny_unknown_fields`。

mod manage;

use agent_core::ApprovalMode;
use serde::{Deserialize, Serialize};

use super::provider::ReasoningEffortDto;

pub use manage::{
    GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto,
    OpenPromptAssetsDirInput, PresetAssetDto, ProfileAssetDto, PromptAssetDeleteInput,
    PromptAssetDirKind, PromptAssetSaveInput, PromptAssetsSnapshotDto, PromptSettingsDto,
    RuleSummaryDto, SkillContextModeDto, SkillInvocationModeDto, SkillSummaryDto,
    TemplateArgSpecDto, TemplateSummaryDto, UpdatePromptSettingsInput,
};

/// 提示词与技能资产来源作用域（ADR-0032 第 2、6 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "PromptAssetScope", export_to = "prompts/")
)]
pub enum PromptAssetScopeDto {
    Builtin,
    Global,
    Workspace,
    CapabilityPack,
}

/// 提示词编译或资产发现诊断严重程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "PromptDiagnosticSeverity", export_to = "prompts/")
)]
pub enum PromptDiagnosticSeverityDto {
    Info,
    Warning,
    Error,
}

/// 提示词层级归属（用于来源追踪与按层 Token 估算分布）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "PromptLayer", export_to = "prompts/")
)]
pub enum PromptLayerDto {
    CoreL0,
    PresetL1,
    ProfileL1,
    GlobalRulesL1,
    WorkspaceRulesL2,
    SkillIndexL1,
}

/// 双段不可变系统提示词分段类型（对应 `SystemPrompt` 的静态内核与会话前缀，ADR-0033 第 1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "PromptSegmentKind", export_to = "prompts/")
)]
pub enum PromptSegmentKindDto {
    Static,
    Session,
}

/// 可选角色预设摘要与建议默认值（`list_presets` 与生效预览共用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PresetSummaryDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub scope: PromptAssetScopeDto,
    pub readonly: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub default_reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<crate::ts_export::ApprovalModeProxy>")
    )]
    pub default_approval_mode: Option<ApprovalMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub allowed_skills: Option<Vec<String>>,
}

/// `list_presets` 返回结果：全局默认预设 ID 与全部已启用预设列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct ListPresetsResultDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub default_preset_id: Option<String>,
    pub presets: Vec<PresetSummaryDto>,
}

/// 提示词编译或资产发现产生的一条脱敏诊断记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PromptDiagnosticDto {
    pub code: String,
    pub severity: PromptDiagnosticSeverityDto,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub original_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub kept_bytes: Option<u64>,
}

/// 注入生效系统提示词的单条来源文件摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PromptSourceDto {
    pub layer: PromptLayerDto,
    pub scope: PromptAssetScopeDto,
    pub source_path: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub original_bytes: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub kept_bytes: u64,
    pub truncated: bool,
}

/// 两段式系统提示词的单段实发预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PromptSegmentPreviewDto {
    pub kind: PromptSegmentKindDto,
    pub text: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub estimated_tokens: u64,
    pub block_count: u32,
}

/// 系统提示词按层级拆分的确定性估算 Token 明细。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct SystemPromptBreakdownDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub l0_core_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub preset_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub profile_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub global_rules_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub workspace_rules_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub skill_index_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub workspace_context_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_tokens: u64,
}

/// 生效提示词预览中单条已授权 L1 技能索引摘要（独立于后续 `list_skills` 契约，零 `null` 字段）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct EffectiveSkillSummaryDto {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub scope: PromptAssetScopeDto,
    pub manual_only: bool,
}

/// `get_effective_prompt_preview` 返回的只读生效提示词、工具收窄与诊断快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct EffectivePromptPreviewDto {
    pub cache_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub requested_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub effective_preset: Option<PresetSummaryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub workspace_root: Option<String>,
    pub workspace_trusted: bool,
    pub external_instructions_enabled: bool,
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub approval_mode: ApprovalMode,
    pub local_date: String,
    pub effective_tools: Vec<String>,
    /// 当前会话已授权并进入 L1 索引的技能摘要（零技能或全被停用/缺少必需工具时省略）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<EffectiveSkillSummaryDto>>")
    )]
    pub skill_index: Vec<EffectiveSkillSummaryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub context_fingerprint: Option<String>,
    pub segments: Vec<PromptSegmentPreviewDto>,
    /// 下一轮随用户消息按变更增量注入的运行时上下文完整预览（不进入 `SystemPrompt`，ADR-0033 第 1 节）。
    pub turn_context_preview: String,
    pub breakdown: SystemPromptBreakdownDto,
    pub sources: Vec<PromptSourceDto>,
    pub diagnostics: Vec<PromptDiagnosticDto>,
}

/// `set_session_preset` 入参：为闲置或空会话切换（或清空为通用模式）角色预设。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct SetSessionPresetInput {
    pub session_id: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub preset_id: Option<String>,
}

/// `get_effective_prompt_preview` 入参：按已有会话或草稿上下文预览生效系统提示词。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct GetEffectivePromptPreviewInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub session_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub preset_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub workspace_root: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional = nullable, as = "Option<crate::ts_export::ApprovalModeProxy>")
    )]
    pub approval_mode: Option<ApprovalMode>,
}
