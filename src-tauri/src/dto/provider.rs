//! 多 Provider 连接配置、推理强度、运行时状态与模型同步 DTO（ADR-0013 / ADR-0014）。

use std::collections::BTreeMap;
use std::fmt;

use agent_core::{ProtocolKind, ReasoningEffort, SecretString};
use provider_anthropic::AuthMode;
use provider_openai_chat::{MaxTokensParam, SystemRole};
use serde::{Deserialize, Serialize};

use super::common::PlatformDto;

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
