//! IPC 传输 DTO、事件脱敏投影与结构化错误映射（契约见 ADR-0010 第 2 节）。

use std::collections::BTreeMap;
use std::fmt;

use agent_core::{
    AgentEvent, CoreError, ImageSource, ModelStreamEvent, PartialUsage, ProtocolKind,
    ReasoningEffort, RiskLevel, SecretString, SessionRecord, StopReason, StreamBlockDelta,
    StreamBlockKind, TokenUsage, ToolOutput, ToolOutputChannel, ToolResultContent,
};
use approval_policy::{PolicyEffect, PolicyRule, RuleMatcher, WorkspaceBoundary};
use provider_anthropic::AuthMode;
use provider_openai_chat::{MaxTokensParam, SystemRole};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 宿主机平台标识，前端据此切换 macOS 原生交通灯留白与 Windows/Linux 自绘三键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformDto {
    Macos,
    Windows,
    Linux,
}

impl PlatformDto {
    /// 返回当前编译目标对应的宿主机平台。
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
    }
}

/// 支持的三大模型协议 DTO（与 `agent_core::ProtocolKind` 逐项互转，ADR-0013 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProtocolKindDto {
    #[default]
    #[serde(rename = "anthropic_messages")]
    AnthropicMessages,
    #[serde(rename = "openai_chat_completions")]
    OpenAiChatCompletions,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
}

impl From<ProtocolKind> for ProtocolKindDto {
    fn from(value: ProtocolKind) -> Self {
        match value {
            ProtocolKind::AnthropicMessages => Self::AnthropicMessages,
            ProtocolKind::OpenAiChatCompletions => Self::OpenAiChatCompletions,
            ProtocolKind::OpenAiResponses => Self::OpenAiResponses,
        }
    }
}

impl From<ProtocolKindDto> for ProtocolKind {
    fn from(value: ProtocolKindDto) -> Self {
        match value {
            ProtocolKindDto::AnthropicMessages => Self::AnthropicMessages,
            ProtocolKindDto::OpenAiChatCompletions => Self::OpenAiChatCompletions,
            ProtocolKindDto::OpenAiResponses => Self::OpenAiResponses,
        }
    }
}

/// 上游认证头模式 DTO（与 `provider_anthropic::AuthMode` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthModeDto {
    #[default]
    ApiKey,
    Bearer,
}

impl From<AuthModeDto> for AuthMode {
    fn from(value: AuthModeDto) -> Self {
        match value {
            AuthModeDto::ApiKey => Self::ApiKey,
            AuthModeDto::Bearer => Self::Bearer,
        }
    }
}

impl From<AuthMode> for AuthModeDto {
    fn from(value: AuthMode) -> Self {
        match value {
            AuthMode::ApiKey => Self::ApiKey,
            AuthMode::Bearer => Self::Bearer,
        }
    }
}

/// 推理强度七值并集 DTO（与 `agent_core::ReasoningEffort` 逐项互转，ADR-0014 决策 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffortDto {
    #[serde(rename = "none")]
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl From<ReasoningEffort> for ReasoningEffortDto {
    fn from(value: ReasoningEffort) -> Self {
        match value {
            ReasoningEffort::Off => Self::Off,
            ReasoningEffort::Minimal => Self::Minimal,
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::XHigh => Self::XHigh,
            ReasoningEffort::Max => Self::Max,
        }
    }
}

impl From<ReasoningEffortDto> for ReasoningEffort {
    fn from(value: ReasoningEffortDto) -> Self {
        match value {
            ReasoningEffortDto::Off => Self::Off,
            ReasoningEffortDto::Minimal => Self::Minimal,
            ReasoningEffortDto::Low => Self::Low,
            ReasoningEffortDto::Medium => Self::Medium,
            ReasoningEffortDto::High => Self::High,
            ReasoningEffortDto::XHigh => Self::XHigh,
            ReasoningEffortDto::Max => Self::Max,
        }
    }
}

/// Anthropic Messages 协议专属连接选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnthropicProfileOptionsDto {
    #[serde(default)]
    pub auth_mode: AuthModeDto,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
}

/// OpenAI Chat Completions 顶层系统消息角色 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiSystemRoleDto {
    #[default]
    Developer,
    System,
}

impl From<OpenAiSystemRoleDto> for SystemRole {
    fn from(value: OpenAiSystemRoleDto) -> Self {
        match value {
            OpenAiSystemRoleDto::Developer => Self::Developer,
            OpenAiSystemRoleDto::System => Self::System,
        }
    }
}

impl From<SystemRole> for OpenAiSystemRoleDto {
    fn from(value: SystemRole) -> Self {
        match value {
            SystemRole::Developer => Self::Developer,
            SystemRole::System => Self::System,
        }
    }
}

/// OpenAI Chat Completions 最大输出 Token 字段名 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiMaxTokensParamDto {
    #[default]
    MaxCompletionTokens,
    MaxTokens,
}

impl From<OpenAiMaxTokensParamDto> for MaxTokensParam {
    fn from(value: OpenAiMaxTokensParamDto) -> Self {
        match value {
            OpenAiMaxTokensParamDto::MaxCompletionTokens => Self::MaxCompletionTokens,
            OpenAiMaxTokensParamDto::MaxTokens => Self::MaxTokens,
        }
    }
}

impl From<MaxTokensParam> for OpenAiMaxTokensParamDto {
    fn from(value: MaxTokensParam) -> Self {
        match value {
            MaxTokensParam::MaxCompletionTokens => Self::MaxCompletionTokens,
            MaxTokensParam::MaxTokens => Self::MaxTokens,
        }
    }
}

fn default_include_usage() -> bool {
    true
}

/// OpenAI Chat Completions 协议专属兼容选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenAiChatProfileOptionsDto {
    #[serde(default)]
    pub system_role: OpenAiSystemRoleDto,
    #[serde(default)]
    pub max_tokens_param: OpenAiMaxTokensParamDto,
    #[serde(default = "default_include_usage")]
    pub include_usage: bool,
}

impl Default for OpenAiChatProfileOptionsDto {
    fn default() -> Self {
        Self {
            system_role: OpenAiSystemRoleDto::Developer,
            max_tokens_param: OpenAiMaxTokensParamDto::MaxCompletionTokens,
            include_usage: true,
        }
    }
}

/// 面向前端展示的单条非敏感连接配置 DTO，绝不含明文密钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProfileDto {
    pub id: String,
    pub name: String,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anthropic: Option<AnthropicProfileOptionsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_chat: Option<OpenAiChatProfileOptionsDto>,
    pub synced_models: Vec<String>,
    pub custom_models: Vec<String>,
    #[serde(default)]
    pub reasoning_efforts: BTreeMap<String, ReasoningEffortDto>,
    pub supported_reasoning_efforts: Vec<ReasoningEffortDto>,
    pub api_key_configured: bool,
}

/// 运行时非敏感状态摘要（多 Profile 破坏性升级，ADR-0013 / ADR-0014），绝不含任何密钥明文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatusDto {
    pub platform: PlatformDto,
    pub active_profile_id: Option<String>,
    pub active_model: Option<String>,
    pub profiles: Vec<ProviderProfileDto>,
    #[serde(default)]
    pub max_steps: Option<u32>,
}

/// 新增或更新单条连接配置与可选钥匙串凭据的入参。
///
/// `api_key` 直接反序列化为 `SecretString` 并在析构时清零；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveProviderProfileInput {
    pub id: String,
    pub name: String,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default)]
    pub anthropic: Option<AnthropicProfileOptionsDto>,
    #[serde(default)]
    pub openai_chat: Option<OpenAiChatProfileOptionsDto>,
    #[serde(default)]
    pub synced_models: Vec<String>,
    #[serde(default)]
    pub custom_models: Vec<String>,
    #[serde(default)]
    pub api_key: Option<SecretString>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub activate: Option<bool>,
    #[serde(default)]
    pub preferred_model: Option<String>,
}

impl fmt::Debug for SaveProviderProfileInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveProviderProfileInput")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("anthropic", &self.anthropic)
            .field("openai_chat", &self.openai_chat)
            .field("synced_models", &self.synced_models)
            .field("custom_models", &self.custom_models)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("clear_api_key", &self.clear_api_key)
            .field("activate", &self.activate)
            .field("preferred_model", &self.preferred_model)
            .finish()
    }
}

/// 删除指定连接配置及其对应钥匙串条目的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteProviderProfileInput {
    pub profile_id: String,
}

/// 切换全局激活连接配置与模型的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetActiveModelInput {
    pub profile_id: String,
    pub model: String,
}

/// 设置或清除指定连接配置下某个模型的推理强度入参（ADR-0014 决策 9）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetModelReasoningEffortInput {
    pub profile_id: String,
    pub model: String,
    #[serde(default)]
    pub effort: Option<ReasoningEffortDto>,
}

/// 设置或清除全局单轮最大执行步数的入参（ADR-0014 决策 9）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMaxStepsInput {
    #[serde(default)]
    pub max_steps: Option<u32>,
}

/// 从上游 `/v1/models` 同步可用模型列表的入参。
///
/// `api_key` 仅在本次调用期间存于内存临时存储，绝不写钥匙串或磁盘；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncProviderModelsInput {
    #[serde(default)]
    pub profile_id: Option<String>,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default)]
    pub anthropic: Option<AnthropicProfileOptionsDto>,
    #[serde(default)]
    pub api_key: Option<SecretString>,
}

impl fmt::Debug for SyncProviderModelsInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncProviderModelsInput")
            .field("profile_id", &self.profile_id)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("anthropic", &self.anthropic)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// `sync_provider_models` 返回的归一化模型列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProviderModelsResult {
    pub models: Vec<String>,
}

/// 内置 5 项受控工具的工作区内默认策略动作 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinToolPolicyActionDto {
    Allow,
    Ask,
    Deny,
}

/// 内置 5 项工具默认动作配置（`fileRead`/`fileList` 默认 `allow`，其余默认 `ask`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuiltinToolDefaultsDto {
    pub file_read: BuiltinToolPolicyActionDto,
    pub file_list: BuiltinToolPolicyActionDto,
    pub file_write: BuiltinToolPolicyActionDto,
    pub file_edit: BuiltinToolPolicyActionDto,
    pub terminal_exec: BuiltinToolPolicyActionDto,
}

impl Default for BuiltinToolDefaultsDto {
    fn default() -> Self {
        Self {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Ask,
            file_edit: BuiltinToolPolicyActionDto::Ask,
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
        }
    }
}

/// 自定义安全策略规则的效果类别 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffectKindDto {
    Allow,
    Ask,
    Deny,
}

/// 自定义安全策略规则的工作区边界匹配条件 DTO（与 `approval_policy::WorkspaceBoundary` 互转）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBoundaryDto {
    InsideWorkspace,
    OutsideWorkspace,
    #[default]
    Any,
}

impl From<WorkspaceBoundaryDto> for WorkspaceBoundary {
    fn from(value: WorkspaceBoundaryDto) -> Self {
        match value {
            WorkspaceBoundaryDto::InsideWorkspace => Self::InsideWorkspace,
            WorkspaceBoundaryDto::OutsideWorkspace => Self::OutsideWorkspace,
            WorkspaceBoundaryDto::Any => Self::Any,
        }
    }
}

impl From<WorkspaceBoundary> for WorkspaceBoundaryDto {
    fn from(value: WorkspaceBoundary) -> Self {
        match value {
            WorkspaceBoundary::InsideWorkspace => Self::InsideWorkspace,
            WorkspaceBoundary::OutsideWorkspace => Self::OutsideWorkspace,
            WorkspaceBoundary::Any => Self::Any,
        }
    }
}

/// 持久化自定义安全策略规则 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomPolicyRuleDto {
    pub id: String,
    pub effect: PolicyEffectKindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_level: Option<ApprovalRiskLevelDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub workspace_boundary: WorkspaceBoundaryDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_pattern: Option<String>,
    pub reason: String,
}

impl CustomPolicyRuleDto {
    /// 将已通过宿主校验的自定义规则转换为 `approval_policy::PolicyRule`。
    #[must_use]
    pub fn to_policy_rule(&self) -> PolicyRule {
        let effect = match self.effect {
            PolicyEffectKindDto::Allow => PolicyEffect::Allow,
            PolicyEffectKindDto::Ask => PolicyEffect::Ask {
                risk_level: self
                    .risk_level
                    .map(RiskLevel::from)
                    .unwrap_or(RiskLevel::Medium),
            },
            PolicyEffectKindDto::Deny => PolicyEffect::Deny,
        };
        PolicyRule {
            id: self.id.clone(),
            effect,
            matcher: RuleMatcher {
                tool_name: self.tool_name.clone(),
                workspace_boundary: self.workspace_boundary.into(),
                path_pattern: self.path_pattern.clone(),
                command_pattern: self.command_pattern.clone(),
            },
            reason: self.reason.clone(),
        }
    }
}

/// 面向前端展示的持久化安全策略配置 DTO（`enableHighRiskCommandBaseline` 恒为 `true`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityPolicyDto {
    pub builtin_defaults: BuiltinToolDefaultsDto,
    pub custom_rules: Vec<CustomPolicyRuleDto>,
    pub denied_path_patterns: Vec<String>,
    pub default_denied_path_patterns: Vec<String>,
    pub enable_high_risk_command_baseline: bool,
}

/// 保存安全策略配置的入参；刻意不含 `enableHighRiskCommandBaseline` 并启用 `deny_unknown_fields`，
/// 在反序列化期直接拒绝任何试图关闭高危命令内置拒绝基线的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSecurityPolicyInput {
    pub builtin_defaults: BuiltinToolDefaultsDto,
    pub custom_rules: Vec<CustomPolicyRuleDto>,
    pub denied_path_patterns: Vec<String>,
}

/// 发起单轮对话的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendMessageInput {
    #[serde(default)]
    pub session_id: Option<String>,
    pub content: String,
    /// 仅新建会话（`sessionId == null`）时允许携带初始工作区目录路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
}

/// `send_message` 立即返回的启动确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunAck {
    pub session_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
}

/// 取消指定会话当前运行的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelRunInput {
    pub session_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
}

/// `cancel_run` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelRunAck {
    pub accepted: bool,
}

/// 按会话 ID 查询或删除的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionIdInput {
    pub session_id: String,
}

/// 重命名会话的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameSessionInput {
    pub session_id: String,
    pub title: String,
}

/// 绑定、切换或清空会话工作区的入参（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSessionWorkspaceInput {
    pub session_id: String,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// 审批请求风险等级 DTO（与 `agent_core::RiskLevel` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRiskLevelDto {
    Low,
    Medium,
    High,
}

impl From<RiskLevel> for ApprovalRiskLevelDto {
    fn from(value: RiskLevel) -> Self {
        match value {
            RiskLevel::Low => Self::Low,
            RiskLevel::Medium => Self::Medium,
            RiskLevel::High => Self::High,
        }
    }
}

impl From<ApprovalRiskLevelDto> for RiskLevel {
    fn from(value: ApprovalRiskLevelDto) -> Self {
        match value {
            ApprovalRiskLevelDto::Low => Self::Low,
            ApprovalRiskLevelDto::Medium => Self::Medium,
            ApprovalRiskLevelDto::High => Self::High,
        }
    }
}

/// 前端提交的人工审批决策 DTO（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionDto {
    Once,
    Always,
    Deny,
}

/// `resolve_approval` 入参（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveApprovalInput {
    pub session_id: String,
    pub run_id: String,
    pub tool_use_id: String,
    pub decision: ApprovalDecisionDto,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `resolve_approval` 幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalAck {
    pub resolved: bool,
}

/// 左栏与详情复用的会话摘要 DTO（契约见 ADR-0011 第 4 节、ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummaryDto {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub is_active: bool,
}

impl SessionSummaryDto {
    /// 由底层 `SessionRecord` 与当前活跃运行态构造摘要 DTO。
    #[must_use]
    pub fn from_record(record: SessionRecord, is_active: bool) -> Self {
        Self {
            id: record.id,
            title: record.title,
            model: record.model,
            workspace_root: record.workspace_root,
            created_at_ms: record.created_at_ms,
            updated_at_ms: record.updated_at_ms,
            is_active,
        }
    }
}

/// `delete_session` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionAck {
    pub deleted: bool,
}

/// 面向前端展示的消息角色（仅投影用户与助手逻辑回合，绝不暴露独立 `tool` 消息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageRoleDto {
    User,
    Assistant,
}

/// 历史会话详情中的单条对话消息 DTO（T-018 冻结基础字段，T-019 向后兼容扩展，契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageDto {
    pub id: String,
    pub role: ChatMessageRoleDto,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RunFinishedOutcomeDto>,
    /// 本回合全部步骤 Token 用量之和；无 Trace 的旧会话省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TraceStepDto>,
}

/// `get_session_detail` 返回的会话详情 DTO（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailDto {
    pub session: SessionSummaryDto,
    pub messages: Vec<ChatMessageDto>,
    pub is_active: bool,
}

/// 模型停止原因 DTO，与内核 `StopReason` 的 `{ kind, value? }` 序列化结构一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum StopReasonDto {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    ContentFilter,
    PauseTurn,
    ContextWindowExceeded,
    Other(String),
}

impl From<&StopReason> for StopReasonDto {
    fn from(value: &StopReason) -> Self {
        match value {
            StopReason::EndTurn => Self::EndTurn,
            StopReason::ToolUse => Self::ToolUse,
            StopReason::MaxTokens => Self::MaxTokens,
            StopReason::StopSequence => Self::StopSequence,
            StopReason::ContentFilter => Self::ContentFilter,
            StopReason::PauseTurn => Self::PauseTurn,
            StopReason::ContextWindowExceeded => Self::ContextWindowExceeded,
            StopReason::Other(raw) => Self::Other(redact_text_shared(raw)),
        }
    }
}

/// 工具输出中的图片来源 DTO；URL 已清洗 userinfo 与敏感查询参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ImageSourceDto {
    Base64 { media_type: String, data: String },
    Url { url: String },
}

/// 工具输出的单个内容项 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ToolResultContentDto {
    Text { text: String },
    Image { source: ImageSourceDto },
}

/// 经脱敏的工具输出 DTO（`isError` 映射内核 `is_error`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputDto {
    pub content: Vec<ToolResultContentDto>,
    pub is_error: bool,
}

impl ToolOutputDto {
    /// 先按 Trace 落盘规则脱敏，再转换为传输 DTO；任何工具输出出 Rust 前都必须经过这里。
    #[must_use]
    pub fn redacted(output: &ToolOutput) -> Self {
        let cleaned = storage_sqlite::redact_tool_output(output);
        Self {
            content: cleaned
                .content
                .into_iter()
                .map(|item| match item {
                    ToolResultContent::Text(text) => ToolResultContentDto::Text { text },
                    ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                        ToolResultContentDto::Image {
                            source: ImageSourceDto::Base64 { media_type, data },
                        }
                    }
                    ToolResultContent::Image(ImageSource::Url { url }) => {
                        ToolResultContentDto::Image {
                            source: ImageSourceDto::Url { url },
                        }
                    }
                })
                .collect(),
            is_error: cleaned.is_error,
        }
    }
}

/// 单次工具调用在时间轴上的状态；`running` 仅由前端实时归并产生，
/// `cancelled` 只来自 Trace 显式记录（ADR-0011 第 4、6 节），兜底步骤不会输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatusDto {
    Running,
    Completed,
    Error,
    Cancelled,
}

/// 单步在时间轴上的状态；`running` 仅由前端实时归并产生，历史投影不会输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStepStatusDto {
    Running,
    Completed,
    Cancelled,
    Failed,
}

/// 时间轴中单次工具调用的入参、出参与耗时（均已脱敏）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceToolCallDto {
    pub tool_use_id: String,
    pub tool_name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ToolOutputDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub status: ToolCallStatusDto,
}

/// 时间轴中单个 ReAct 步骤的投影（契约见 ADR-0011 第 4 节、ADR-0017 第 1 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceStepDto {
    pub id: String,
    pub step_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReasonDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_redacted_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub tool_calls: Vec<TraceToolCallDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub status: TraceStepStatusDto,
}

/// 复用 `storage_sqlite` 的文本脱敏规则，保证流式推送、历史投影与落盘口径一致。
fn redact_text_shared(input: &str) -> String {
    storage_sqlite::redact_text(input)
}

/// 面向前端的稳定错误码枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IpcErrorCode {
    InvalidInput,
    InvalidWorkspace,
    MissingApiKey,
    CredentialError,
    RunAlreadyActive,
    ProviderError,
    StorageError,
    InternalError,
}

/// 经脱敏的结构化 IPC 错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
    pub retryable: bool,
}

impl IpcError {
    #[must_use]
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn invalid_workspace(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InvalidWorkspace,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn missing_api_key(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::MissingApiKey,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn run_already_active(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::RunAlreadyActive,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn storage_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }
}

/// 归一化 Token 用量 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageDto {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl From<TokenUsage> for TokenUsageDto {
    fn from(usage: TokenUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            total_tokens: usage.total_tokens,
        }
    }
}

/// 流式进行中的部分真实 Token 用量 DTO；未上报字段保持 `None` 并在序列化时省略（ADR-0019 第 1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialUsageDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl PartialUsageDto {
    /// 6 个字段全为 `None` 时返回 `true`，用于折叠为 `Option::None` 禁止序列化出 `"usage": {}`。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_creation_tokens.is_none()
            && self.reasoning_tokens.is_none()
            && self.total_tokens.is_none()
    }
}

/// 从 `MessageStart.usage` 提取真实输入侧字段（`input_tokens`/`cache_read_tokens`/`cache_creation_tokens`），
/// 显式忽略上游流首占位 `output_tokens`；若过滤后全为空则折叠为 `None`。
#[must_use]
pub(crate) fn project_message_start_usage(usage: &PartialUsage) -> Option<PartialUsageDto> {
    let dto = PartialUsageDto {
        input_tokens: usage.input_tokens,
        output_tokens: None,
        cache_read_tokens: usage.cache_read_tokens,
        cache_creation_tokens: usage.cache_creation_tokens,
        reasoning_tokens: None,
        total_tokens: None,
    };
    (!dto.is_empty()).then_some(dto)
}

/// 从 `MessageDelta.usage` 提取非空真实部分用量；6 项均为空时折叠为 `None`。
#[must_use]
pub(crate) fn project_partial_usage(usage: &PartialUsage) -> Option<PartialUsageDto> {
    let dto = PartialUsageDto {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_creation_tokens: usage.cache_creation_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        total_tokens: usage.total_tokens,
    };
    (!dto.is_empty()).then_some(dto)
}

/// 工具实时增量输出所属通道 DTO，序列化为 `"stdout"` / `"stderr"`（ADR-0015 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutputChannelDto {
    Stdout,
    Stderr,
}

impl From<ToolOutputChannel> for ToolOutputChannelDto {
    fn from(channel: ToolOutputChannel) -> Self {
        match channel {
            ToolOutputChannel::Stdout => Self::Stdout,
            ToolOutputChannel::Stderr => Self::Stderr,
        }
    }
}

/// 单轮运行的终态分类 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFinishedOutcomeDto {
    Completed,
    Cancelled,
    MaxStepsExceeded,
    Failed,
}

/// 经脱敏投影后的对话流事件体（不包含任何 `ReasoningOpaque` 或原始 `ModelCompleted` 正文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ChatStreamEvent {
    RunStarted,
    StepStarted {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    TextDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    ThinkingDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    /// 模型开始输出加密推理块；只传位置索引，密文与签名永不出 Rust。
    RedactedThinking {
        step_index: u32,
        block_index: u32,
    },
    /// 单步流式模型进行中的真实增量观测（模型快照、首字耗时与部分真实用量）；
    /// 严禁包含 `response_id`、`content` 与任何 `ReasoningOpaque`/估算值（ADR-0019 第 1 节）。
    ModelProgress {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<PartialUsageDto>,
    },
    /// 单步模型流收敛后的脱敏标量观测快照（严禁含 `response.content` 与任何 `ReasoningOpaque`；ADR-0018 第 3 节）。
    ModelFinished {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        model_duration_ms: u64,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReasonDto>,
    },
    /// 入参已经 `storage_sqlite::redact_tool_arguments` 脱敏。
    ToolCallStarted {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        arguments: Value,
    },
    /// 工具调用触发人工审批挂起；入参和原因均已按 Trace 规则与二次密钥擦除脱敏。
    ApprovalRequested {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        arguments: Value,
        reason: String,
        risk_level: ApprovalRiskLevelDto,
    },
    /// 人工审批裁决已落地（通过或拒绝），前端据此收敛流内审批卡。
    ApprovalResolved {
        step_index: u32,
        tool_use_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// 工具执行期逐行脱敏后的实时增量输出；仅供时间轴实时显示，不落盘（ADR-0015 第 5 节）。
    ToolOutputDelta {
        step_index: u32,
        tool_use_id: String,
        channel: ToolOutputChannelDto,
        text: String,
    },
    /// 输出已经 `storage_sqlite::redact_tool_output` 脱敏；`durationMs` 仅计工具执行耗时。
    ToolCallFinished {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        output: ToolOutputDto,
        duration_ms: u64,
    },
    /// 仅在步正常完成时下发；取消或报错的活跃步由前端收到 `run_finished` 后统一收口。
    StepFinished {
        step_index: u32,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_duration_ms: Option<u64>,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReasonDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    RunFinished {
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<IpcError>,
    },
}

/// 通过 `tauri::ipc::Channel` 下发的对话流事件信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamEnvelope {
    pub session_id: String,
    pub run_id: String,
    pub seq: u64,
    #[serde(flatten)]
    pub event: ChatStreamEvent,
}

/// 将内核 `AgentEvent` 投影为可安全下发前端的 `ChatStreamEvent`。
///
/// 显式过滤与脱敏：
/// - `AgentEvent::RunFinished`：由后台任务在释放 `RunRegistry` 锁后统一构造并发送唯一终态；
/// - `ThinkingOpaque`：包含协议签名/密文，严禁出 Rust；
/// - `AgentEvent::ModelCompleted`：仅投影标量观测字段为 `ChatStreamEvent::ModelFinished`，
///   严禁透传 `response.content` 及任何 `ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`；
/// - `RedactedThinking` 块开启只投影为 `redacted_thinking { stepIndex, blockIndex }` 位置提示，
///   丢弃 `opaque`（`protocol`/`payload`/`item_id`）全部字段；
/// - 工具入参与输出在投影时经 `storage_sqlite::redact_*` 脱敏，与 Trace 落盘规则一致。
#[must_use]
pub fn project_agent_event(event: &AgentEvent) -> Option<ChatStreamEvent> {
    match event {
        AgentEvent::RunStarted { .. } => Some(ChatStreamEvent::RunStarted),
        AgentEvent::StepStarted {
            step_index, model, ..
        } => Some(ChatStreamEvent::StepStarted {
            step_index: *step_index,
            model: non_blank_model(model.as_deref()),
        }),
        AgentEvent::ModelCompleted {
            step_index,
            response,
            model,
            first_token_ms,
            model_duration_ms,
            ..
        } => Some(ChatStreamEvent::ModelFinished {
            step_index: *step_index,
            model: non_blank_model(model.as_deref())
                .or_else(|| non_blank_model(response.model.as_deref())),
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(response.usage),
            stop_reason: Some(StopReasonDto::from(&response.stop_reason)),
        }),
        AgentEvent::ModelStream {
            step_index,
            event: ModelStreamEvent::MessageStart { model, usage, .. },
            ..
        } => {
            let model = non_blank_model(model.as_deref());
            let usage = usage.as_ref().and_then(project_message_start_usage);
            if model.is_none() && usage.is_none() {
                None
            } else {
                Some(ChatStreamEvent::ModelProgress {
                    step_index: *step_index,
                    model,
                    first_token_ms: None,
                    usage,
                })
            }
        }
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::MessageDelta {
                    usage: Some(usage), ..
                },
            ..
        } => project_partial_usage(usage).map(|partial| ChatStreamEvent::ModelProgress {
            step_index: *step_index,
            model: None,
            first_token_ms: None,
            usage: Some(partial),
        }),
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::BlockDelta {
                    index,
                    delta: StreamBlockDelta::Text(text),
                },
            ..
        } => Some(ChatStreamEvent::TextDelta {
            step_index: *step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::BlockDelta {
                    index,
                    delta: StreamBlockDelta::Thinking(text),
                },
            ..
        } => Some(ChatStreamEvent::ThinkingDelta {
            step_index: *step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::BlockStart {
                    index,
                    kind: StreamBlockKind::RedactedThinking { .. },
                },
            ..
        } => Some(ChatStreamEvent::RedactedThinking {
            step_index: *step_index,
            block_index: *index,
        }),
        AgentEvent::ToolCallStarted {
            step_index,
            tool_use_id,
            tool_name,
            arguments,
            ..
        } => Some(ChatStreamEvent::ToolCallStarted {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            arguments: storage_sqlite::redact_tool_arguments(arguments),
        }),
        AgentEvent::ToolCallFinished {
            step_index,
            tool_use_id,
            tool_name,
            output,
            duration_ms,
            ..
        } => Some(ChatStreamEvent::ToolCallFinished {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            output: ToolOutputDto::redacted(output),
            duration_ms: *duration_ms,
        }),
        AgentEvent::StepFinished {
            step_index,
            duration_ms,
            first_token_ms,
            model_duration_ms,
            usage,
            stop_reason,
            model,
            ..
        } => Some(ChatStreamEvent::StepFinished {
            step_index: *step_index,
            duration_ms: *duration_ms,
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(*usage),
            stop_reason: stop_reason.as_ref().map(StopReasonDto::from),
            model: non_blank_model(model.as_deref()),
        }),
        AgentEvent::ApprovalRequested { request } => Some(ChatStreamEvent::ApprovalRequested {
            step_index: request.step_index,
            tool_use_id: request.tool_use_id.clone(),
            tool_name: request.tool_name.clone(),
            arguments: redact_approval_arguments(&request.arguments),
            reason: redact_sensitive_text(&storage_sqlite::redact_text(&request.reason)),
            risk_level: ApprovalRiskLevelDto::from(request.risk_level),
        }),
        AgentEvent::ApprovalResolved {
            step_index,
            tool_use_id,
            approved,
            reason,
            ..
        } => Some(ChatStreamEvent::ApprovalResolved {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            approved: *approved,
            reason: reason
                .as_deref()
                .map(|text| redact_sensitive_text(&storage_sqlite::redact_text(text))),
        }),
        AgentEvent::ModelStream { .. } | AgentEvent::RunFinished { .. } => None,
        // 增量须先经有状态 `ToolOutputLineRedactor` 行缓冲脱敏才能下发（runtime.rs 拦截处理），
        // 无状态的 `project_agent_event` 不得直接透传原始增量。
        AgentEvent::ToolOutputDelta { .. } => None,
    }
}

pub(crate) fn non_blank_model(model: Option<&str>) -> Option<String> {
    model
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn redact_value_sensitive_strings(value: &mut Value) {
    match value {
        Value::String(text) => {
            *text = redact_sensitive_text(text);
        }
        Value::Array(items) => {
            for item in items {
                redact_value_sensitive_strings(item);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                redact_value_sensitive_strings(val);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn redact_approval_arguments(arguments: &Value) -> Value {
    let mut cleaned = storage_sqlite::redact_tool_arguments(arguments);
    redact_value_sensitive_strings(&mut cleaned);
    cleaned
}

/// 将 `CoreError` 映射为结构化 `IpcError`，并在传输边界执行二次密钥擦除。
#[must_use]
pub fn to_ipc_error(err: &CoreError) -> IpcError {
    match err {
        CoreError::InvalidInput { message } => IpcError {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Credential { message } => IpcError {
            code: IpcErrorCode::CredentialError,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Provider { retryable, .. } => IpcError {
            code: IpcErrorCode::ProviderError,
            message: redact_sensitive_text(&err.to_string()),
            retryable: *retryable,
        },
        CoreError::Storage { message } => IpcError {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Tool { .. }
        | CoreError::Context { .. }
        | CoreError::PolicyDenied { .. }
        | CoreError::Cancelled
        | CoreError::Internal { .. } => IpcError {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&err.to_string()),
            retryable: false,
        },
    }
}

/// 二次擦除文本中可能残留的 `sk-`、`Bearer `、`x-api-key`、`authorization` 等敏感片段。
#[must_use]
pub fn redact_sensitive_text(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    // 先擦除带键值前缀（允许引号包裹键名与冒号/等号间带空白，以及 `Authorization: Bearer/Basic "..."`），
    // 再擦除独立 `Bearer <token>` / `Bearer "<token>"`。
    result = redact_key_value_secret(&result, "authorization", true);
    result = redact_key_value_secret(&result, "x-api-key", false);
    result = redact_bearer_secret(&result);
    result
}

fn is_sk_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
}

fn redact_sk_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok && bytes[i..].starts_with(b"sk-") {
            let mut end = i + 3;
            while end < bytes.len() && is_sk_token_char(bytes[end]) {
                end += 1;
            }
            if end - (i + 3) >= 6 {
                out.push_str("[REDACTED]");
                i = end;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 擦除位于 `i` 处的带引号值或非引号令牌，返回消费后的新字节位置。
fn consume_secret_value(bytes: &[u8], mut i: usize, out: &mut String) -> usize {
    // 叠加在 storage_sqlite::redact_text 之后时可能直接遇到已脱敏占位，整体跳过避免残留末尾 `]`。
    if bytes[i..].starts_with(b"[REDACTED]") {
        out.push_str("[REDACTED]");
        return i + b"[REDACTED]".len();
    }
    if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
        let quote = bytes[i];
        out.push(quote as char);
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                i += 1;
            }
        }
        if i > start {
            out.push_str("[REDACTED]");
        }
        if i < bytes.len() && bytes[i] == quote {
            out.push(quote as char);
            i += 1;
        }
        return i;
    }

    let start = i;
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(bytes[i], b'"' | b'\'' | b',' | b'}' | b')' | b']' | b';')
    {
        i += 1;
    }
    if i > start {
        out.push_str("[REDACTED]");
    }
    i
}

/// 匹配 `<key> <ws>* (:|=)` 或 `("<key>"|'<key>') <ws>* (:|=)` 并返回分隔符后的字节位置。
fn match_key_separator(lower_bytes: &[u8], i: usize, key_lower: &[u8]) -> Option<usize> {
    let mut cursor = i;
    if matches!(lower_bytes.get(cursor), Some(b'"' | b'\'')) {
        let quote = lower_bytes[cursor];
        cursor += 1;
        if !lower_bytes[cursor..].starts_with(key_lower) {
            return None;
        }
        cursor += key_lower.len();
        if lower_bytes.get(cursor) != Some(&quote) {
            return None;
        }
        cursor += 1;
    } else {
        let boundary_ok = i == 0 || !lower_bytes[i - 1].is_ascii_alphanumeric();
        if !boundary_ok || !lower_bytes[cursor..].starts_with(key_lower) {
            return None;
        }
        cursor += key_lower.len();
    }

    while cursor < lower_bytes.len() && matches!(lower_bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    if matches!(lower_bytes.get(cursor), Some(b':' | b'=')) {
        Some(cursor + 1)
    } else {
        None
    }
}

fn redact_key_value_secret(input: &str, key_lower: &str, is_auth_header: bool) -> String {
    // 仅转换 ASCII 大小写，保证与原串字节长度和 UTF-8 字符边界严格一致。
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let key_bytes = key_lower.as_bytes();

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(after_sep) = match_key_separator(lower_bytes, i, key_bytes) {
            out.push_str(&input[i..after_sep]);
            i = after_sep;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                out.push(bytes[i] as char);
                i += 1;
            }

            // `authorization: Bearer <val>` / `authorization: Basic <val>`（含引号包裹值）跳过方案名后再擦除值段。
            if is_auth_header
                && (lower_bytes[i..].starts_with(b"bearer ")
                    || lower_bytes[i..].starts_with(b"bearer\t")
                    || lower_bytes[i..].starts_with(b"basic ")
                    || lower_bytes[i..].starts_with(b"basic\t"))
            {
                let scheme_len = if lower_bytes[i..].starts_with(b"bearer") {
                    7
                } else {
                    6
                };
                i += scheme_len;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
            }

            i = consume_secret_value(bytes, i, &mut out);
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_bearer_secret(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok
            && (lower_bytes[i..].starts_with(b"bearer ")
                || lower_bytes[i..].starts_with(b"bearer\t"))
        {
            out.push_str(&input[i..i + 7]);
            i += 7;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                out.push(bytes[i] as char);
                i += 1;
            }
            i = consume_secret_value(bytes, i, &mut out);
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
