//! `prompt-kit` 共享领域模型、预算常量与编译产物类型（ADR-0032）。

use std::fmt;
use std::path::PathBuf;

use agent_core::{ApprovalMode, ReasoningEffort, SystemPrompt};
use serde::{Deserialize, Serialize};
use workspace_sandbox::path_glob_match;

pub use crate::diagnostics::{DiagnosticSeverity, PromptDiagnostic, PromptDiagnosticKind};

/// 内置只读「代码助手」预设唯一标识。
pub const BUILTIN_CODE_ASSISTANT_ID: &str = "code-assistant";
/// 用户全局个人画像标准文件名（大小写敏感平台必须统一小写）。
pub const PROFILE_FILENAME: &str = "profile.md";
/// 单资产文件物理读取上限（256 KiB，防止恶意超大文件耗尽内存）。
pub const MAX_ASSET_FILE_READ_BYTES: usize = 256 * 1024;
/// 单条规则（及个人画像）字节上限（8 KiB）。
pub const SINGLE_RULE_BUDGET_BYTES: usize = 8 * 1024;
/// 用户全局规则总字节上限（24 KiB）。
pub const GLOBAL_RULES_BUDGET_BYTES: usize = 24 * 1024;
/// 已信任工作区规则总字节上限（32 KiB）。
pub const WORKSPACE_RULES_BUDGET_BYTES: usize = 32 * 1024;

/// 提示词与技能资产来源作用域（预留 `CapabilityPack` 供 P4 插件能力包扩展）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssetSource {
    Builtin,
    UserGlobal,
    Workspace,
    CapabilityPack { pack_id: String },
}

impl AssetSource {
    /// 返回稳定的作用域标识字符串。
    #[must_use]
    pub const fn scope_label(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::UserGlobal => "user_global",
            Self::Workspace => "workspace",
            Self::CapabilityPack { .. } => "capability_pack",
        }
    }
}

/// 提示词层级归属（用于来源追踪与分项 Token 统计）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptLayer {
    CoreL0,
    PresetL1,
    ProfileL1,
    GlobalRulesL1,
    WorkspaceRulesL2,
    SkillIndexL1,
}

/// 角色预设规格（内置只读 `code-assistant` 或用户自建 `presets/*.md`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetSpec {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source: AssetSource,
    pub readonly: bool,
    pub enabled: bool,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_approval_mode: Option<ApprovalMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_skills: Option<Vec<String>>,
}

/// 用户画像或作用域规则文档。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDocument {
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub source: AssetSource,
    pub source_path: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

impl RuleDocument {
    /// 是否为带 `paths:` 条件匹配的规则（非空时仅在匹配活跃路径时触发）。
    #[must_use]
    pub fn is_conditional(&self) -> bool {
        !self.paths.is_empty()
    }

    /// 判断规则是否匹配给定的相对路径集合；无条件规则恒返回 `true`。
    #[must_use]
    pub fn matches_paths(&self, active_paths: &[&str]) -> bool {
        if self.paths.is_empty() {
            return true;
        }
        self.paths.iter().any(|pattern| {
            active_paths
                .iter()
                .any(|cand| path_glob_match(pattern, cand, cfg!(windows)))
        })
    }
}

/// 已注入生效提示词的单个来源记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedPromptSource {
    pub layer: PromptLayer,
    pub source: AssetSource,
    pub source_path: String,
    pub original_bytes: u64,
    pub kept_bytes: u64,
    pub truncated: bool,
}

/// 按提示词层级拆分的确定性 Token 估算明细（仅统计不可变 `SystemPrompt` 两段，ADR-0033 第 1 节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectivePromptBreakdown {
    pub l0_core_tokens: u64,
    pub preset_tokens: u64,
    pub profile_tokens: u64,
    pub global_rules_tokens: u64,
    pub workspace_rules_tokens: u64,
    pub skill_index_tokens: u64,
    pub workspace_context_tokens: u64,
}

impl EffectivePromptBreakdown {
    /// 按层累加的总估算 Token 数。
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.l0_core_tokens
            .saturating_add(self.preset_tokens)
            .saturating_add(self.profile_tokens)
            .saturating_add(self.global_rules_tokens)
            .saturating_add(self.workspace_rules_tokens)
            .saturating_add(self.skill_index_tokens)
            .saturating_add(self.workspace_context_tokens)
    }
}

/// 轮次级动态运行时上下文（绝不进入 `SystemPrompt`，由运行时按变更增量附着于当轮 `Role::User` 消息）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRuntimeContext {
    pub local_date: String,
    pub approval_mode: ApprovalMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explicit_skills: Vec<String>,
}

/// 确定性前缀缓存路由键（基于生效 `preset_id` 与规范化 `workspace_root` 的 SHA-256 前缀）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PromptCacheKey(pub String);

impl PromptCacheKey {
    /// 返回缓存路由键字符串切片。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PromptCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<PromptCacheKey> for String {
    fn from(value: PromptCacheKey) -> Self {
        value.0
    }
}

/// `PromptCompiler::compile` 的确定性编译输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilePromptInput {
    pub app_config_dir: Option<PathBuf>,
    pub preset_id: Option<String>,
    pub workspace_root: Option<PathBuf>,
    pub workspace_trusted: bool,
    pub external_instructions_enabled: bool,
    pub approval_mode: ApprovalMode,
    /// 可选本地日期（`YYYY-MM-DD`）；缺失时回退为当前 UTC 日期。
    pub local_date: Option<String>,
}

impl Default for CompilePromptInput {
    fn default() -> Self {
        Self {
            app_config_dir: None,
            preset_id: None,
            workspace_root: None,
            workspace_trusted: false,
            external_instructions_enabled: true,
            approval_mode: ApprovalMode::default(),
            local_date: None,
        }
    }
}

/// 提示词编译器的完整输出快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledPrompt {
    pub system: SystemPrompt,
    pub cache_key: PromptCacheKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_preset: Option<PresetSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalized_workspace_root: Option<String>,
    pub local_date: String,
    pub turn_context: TurnRuntimeContext,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<LoadedPromptSource>,
    pub breakdown: EffectivePromptBreakdown,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<PromptDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SkillSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_skills: Vec<SkillMissingToolsInfo>,
}

/// 技能触发方式：`Auto` 允许模型按索引自动加载；`ManualOnly` 须由用户 `/skill:<id>` 显式指定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillInvocationMode {
    #[default]
    Auto,
    #[serde(alias = "manual-only", alias = "manualOnly")]
    ManualOnly,
}

/// 技能执行上下文模式（P4 预留 `Fork` 子 Agent 委托）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillContextMode {
    #[default]
    Inline,
    Fork,
}

/// 已发现并经信任与路径安全校验的技能元数据规格（L1 索引与运行时授权快照）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSpec {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    #[serde(default)]
    pub invocation: SkillInvocationMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restricted_tools: Option<Vec<String>>,
    #[serde(default)]
    pub context_mode: SkillContextMode,
    pub source: AssetSource,
    pub readonly: bool,
    pub source_path: String,
    #[serde(skip)]
    pub canonical_dir: PathBuf,
}

/// 技能发现报告（按优先级合并去重并按 `id` 字典序排列）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillDiscoveryReport {
    pub skills: Vec<SkillSpec>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

/// 因缺失 `requiredTools` 而被当前会话隐藏的技能记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMissingToolsInfo {
    pub skill_id: String,
    pub display_name: String,
    pub missing_tools: Vec<String>,
    pub source_path: String,
}

/// 经预设 `allowedSkills` 与 `requiredTools` 过滤后的技能结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilteredSkills {
    pub available: Vec<SkillSpec>,
    pub hidden_missing_tools: Vec<SkillMissingToolsInfo>,
    pub diagnostics: Vec<PromptDiagnostic>,
}

/// 附加技能编译上下文（供 `PromptCompiler::compile_with_skills` 使用）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillCompileOptions {
    pub available_tools: Vec<String>,
    pub explicit_skills: Vec<String>,
}

/// 本地资产 CRUD、快捷模板校验与外部技能导入的统一结构化错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAssetError {
    /// 非法 slug、保留系统斜杠名、试图写删内置只读 `code-assistant` 或参数格式不合法。
    InvalidInput(String),
    /// 目标资产已存在且未启用覆写。
    Conflict(String),
    /// 目标资产或源目录不存在。
    NotFound(String),
    /// 符号链接/重解析点、路径逃逸或非预期特殊文件类型被安全策略阻断。
    SecurityViolation(String),
    /// 超出文件数或总字节数等资源硬上限。
    LimitExceeded(String),
    /// 磁盘读写、YAML 编解码或原子替换失败。
    Io(String),
}

impl PromptAssetError {
    /// 返回人类可读错误说明切片。
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidInput(msg)
            | Self::Conflict(msg)
            | Self::NotFound(msg)
            | Self::SecurityViolation(msg)
            | Self::LimitExceeded(msg)
            | Self::Io(msg) => msg,
        }
    }
}

impl fmt::Display for PromptAssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for PromptAssetError {}
