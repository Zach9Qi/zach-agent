//! 提示词、角色预设、规则、技能与快捷模板管理 IPC DTO（ADR-0032 第 5 节）。
//!
//! 严守输出零 `null`、零 `bigint` 与输入 `deny_unknown_fields`。

use agent_core::ApprovalMode;
use serde::{Deserialize, Serialize};

use super::super::provider::ReasoningEffortDto;
use super::{PromptAssetScopeDto, PromptDiagnosticDto};

/// 技能触发方式：`auto` 允许模型按索引自动加载；`manual_only` 须由用户 `/skill:<id>` 显式指定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SkillInvocationMode", export_to = "prompts/")
)]
pub enum SkillInvocationModeDto {
    #[default]
    Auto,
    ManualOnly,
}

/// 技能执行上下文模式（P4 预留 `fork` 子 Agent 委托）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "SkillContextMode", export_to = "prompts/")
)]
pub enum SkillContextModeDto {
    #[default]
    Inline,
    Fork,
}

/// 受控提示词资产目录闭集枚举（仅允许在 Rust 侧解析并打开 `<app_config_dir>` 下固定目录，零前端路径入参）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub enum PromptAssetDirKind {
    Root,
    Presets,
    Rules,
    Skills,
    Templates,
}

/// `open_prompt_assets_dir` 入参：仅接受闭集目录枚举并严格拒绝未知字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct OpenPromptAssetsDirInput {
    pub kind: PromptAssetDirKind,
}

/// `get_prompt_assets_snapshot` 入参：可选传入当前工作区路径（仅当已信任时附带空间只读资产）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct GetPromptAssetsSnapshotInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub workspace_root: Option<String>,
}

/// 提示词与外部指令全局设置（对应 `settings.json` 的 `defaultPresetId` 与 `externalInstructionsEnabled`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PromptSettingsDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub default_preset_id: Option<String>,
    pub external_instructions_enabled: bool,
}

/// `update_prompt_settings` 入参：校验 `defaultPresetId` 与 `externalInstructionsEnabled` 后原子更新 `settings.json`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct UpdatePromptSettingsInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub default_preset_id: Option<String>,
    pub external_instructions_enabled: bool,
}

/// 用户全局个人画像 `profile.md` 资产快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct ProfileAssetDto {
    pub enabled: bool,
    pub body: String,
    pub source_path: String,
}

/// 管理页角色预设完整资产（含 `enabled`、`body` 与来源相对路径，覆盖已禁用自定义预设）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PresetAssetDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub scope: PromptAssetScopeDto,
    pub readonly: bool,
    pub enabled: bool,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub source_path: Option<String>,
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

/// 作用域规则管理摘要（用户全局可编辑，已信任工作区只读）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct RuleSummaryDto {
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub scope: PromptAssetScopeDto,
    pub readonly: bool,
    pub source_path: String,
    pub paths: Vec<String>,
    pub body: String,
}

/// 技能管理与 `/` 菜单共享摘要（含 `requiredTools` 缺失提示与触发模式）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct SkillSummaryDto {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub scope: PromptAssetScopeDto,
    pub readonly: bool,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub compatibility: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub icon: Option<String>,
    pub domains: Vec<String>,
    pub invocation: SkillInvocationModeDto,
    pub required_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub restricted_tools: Option<Vec<String>>,
    pub missing_tools: Vec<String>,
    pub context_mode: SkillContextModeDto,
}

/// 快捷模板具名参数定义 DTO（读写共用，零 `null` 输出）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct TemplateArgSpecDto {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub default_value: Option<String>,
    #[serde(default)]
    pub required: bool,
}

/// 快捷模板管理与 `/` 菜单摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct TemplateSummaryDto {
    pub id: String,
    pub title: String,
    pub description: String,
    pub scope: PromptAssetScopeDto,
    pub readonly: bool,
    pub source_path: String,
    pub args: Vec<TemplateArgSpecDto>,
    pub body: String,
}

/// `get_prompt_assets_snapshot` / `save_prompt_asset` / `delete_prompt_asset` 返回的完整资产快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct PromptAssetsSnapshotDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub workspace_root: Option<String>,
    pub workspace_trusted: bool,
    pub settings: PromptSettingsDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub profile: Option<ProfileAssetDto>,
    pub presets: Vec<PresetAssetDto>,
    pub rules: Vec<RuleSummaryDto>,
    pub skills: Vec<SkillSummaryDto>,
    pub templates: Vec<TemplateSummaryDto>,
    pub diagnostics: Vec<PromptDiagnosticDto>,
}

/// `save_prompt_asset` 强类型判别联合入参（支持 `profile` / `preset` / `rule` / `template`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub enum PromptAssetSaveInput {
    Profile {
        enabled: bool,
        body: String,
    },
    Preset {
        id: String,
        name: String,
        description: String,
        enabled: bool,
        body: String,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        default_model: Option<String>,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        default_reasoning_effort: Option<ReasoningEffortDto>,
        #[serde(default)]
        #[cfg_attr(
            feature = "ts-export",
            ts(optional = nullable, as = "Option<crate::ts_export::ApprovalModeProxy>")
        )]
        default_approval_mode: Option<ApprovalMode>,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        allowed_tools: Option<Vec<String>>,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        allowed_skills: Option<Vec<String>>,
    },
    Rule {
        id: String,
        title: String,
        description: String,
        enabled: bool,
        #[serde(default)]
        paths: Vec<String>,
        body: String,
    },
    Template {
        id: String,
        title: String,
        description: String,
        #[serde(default)]
        args: Vec<TemplateArgSpecDto>,
        body: String,
    },
}

/// `delete_prompt_asset` 强类型判别联合入参（仅允许删除用户全局资产，拒绝内置或空间只读项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub enum PromptAssetDeleteInput {
    Profile {},
    Preset {
        id: String,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        scope: Option<PromptAssetScopeDto>,
    },
    Rule {
        id: String,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        scope: Option<PromptAssetScopeDto>,
    },
    Skill {
        id: String,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        scope: Option<PromptAssetScopeDto>,
    },
    Template {
        id: String,
        #[serde(default)]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        scope: Option<PromptAssetScopeDto>,
    },
}

/// `import_skill_directory` 入参：将本地技能目录安全导入至 `<app_config_dir>/skills/<id>/`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct ImportSkillDirectoryInput {
    pub source_dir: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<bool>"))]
    pub overwrite: bool,
}

/// `import_skill_directory` 返回结果摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "prompts/")
)]
pub struct ImportSkillDirectoryResultDto {
    pub skill: SkillSummaryDto,
    pub file_count: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_bytes: u64,
    pub replaced_existing: bool,
}
