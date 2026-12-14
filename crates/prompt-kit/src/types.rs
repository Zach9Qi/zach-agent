//! `prompt-kit` 共享领域模型、预算常量与编译产物类型（ADR-0032）。

use std::fmt;
use std::path::PathBuf;

use agent_core::{ApprovalMode, ReasoningEffort, SystemPrompt};
use serde::{Deserialize, Serialize};
use workspace_sandbox::path_glob_match;

pub use crate::diagnostics::{DiagnosticSeverity, PromptDiagnostic, PromptDiagnosticKind};

/// 内置只读「代码助手」预设唯一标识。
pub const BUILTIN_CODE_ASSISTANT_ID: &str = "code-assistant";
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
    DynamicL3,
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

/// 按提示词层级拆分的确定性 Token 估算明细。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectivePromptBreakdown {
    pub l0_core_tokens: u64,
    pub preset_tokens: u64,
    pub profile_tokens: u64,
    pub global_rules_tokens: u64,
    pub workspace_rules_tokens: u64,
    pub skill_index_tokens: u64,
    pub dynamic_tail_tokens: u64,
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
            .saturating_add(self.dynamic_tail_tokens)
    }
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<LoadedPromptSource>,
    pub breakdown: EffectivePromptBreakdown,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<PromptDiagnostic>,
}
