//! 多 Provider 连接配置、服务商预设、推理强度、运行时状态与模型同步 DTO（ADR-0013 / ADR-0014 / ADR-0021）。

use std::collections::BTreeMap;
use std::fmt;

use agent_core::{ProtocolKind, ReasoningEffort, SecretString};
use serde::{Deserialize, Serialize};

use super::common::PlatformDto;
use super::model_catalog::{ModelOverrideDto, ResolvedModelMetaDto};

/// 支持的三大模型协议 DTO（与 `agent_core::ProtocolKind` 逐项互转，ADR-0013 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ProtocolKind", export_to = "provider/")
)]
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

/// 服务商预设标识 DTO（7 个官方预设 + `custom` 自定义连接形态，ADR-0021 第 2、4 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ProviderPresetId", export_to = "provider/")
)]
pub enum ProviderPresetIdDto {
    #[default]
    Anthropic,
    Openai,
    Deepseek,
    Openrouter,
    Moonshot,
    Zhipu,
    Dashscope,
    Custom,
}

/// 面向前端只读下发的官方服务商预设元数据 DTO（不含 `custom`，ADR-0021 第 2、5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ProviderPresetDto {
    #[cfg_attr(feature = "ts-export", ts(type = "BuiltInProviderPresetId"))]
    pub id: ProviderPresetIdDto,
    pub name: String,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    pub supports_model_listing: bool,
    pub default_models: Vec<String>,
}

/// 上游认证头模式 DTO（与协议适配器的认证头模式一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "AuthMode", export_to = "provider/")
)]
pub enum AuthModeDto {
    #[default]
    ApiKey,
    Bearer,
}

/// `preset == "custom"` 时的自定义连接配置 DTO（ADR-0021 第 4、5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct CustomConnectionDto {
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub auth_mode: Option<AuthModeDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub include_usage: Option<bool>,
}

/// 推理强度七值并集 DTO（与 `agent_core::ReasoningEffort` 逐项互转，ADR-0014 决策 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ReasoningEffort", export_to = "provider/")
)]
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

/// 面向前端展示的单条非敏感连接配置 DTO，绝不含明文密钥（ADR-0021 第 5 节、ADR-0027）。
///
/// `protocol`、`base_url`、`supports_model_listing`、`resolved_models` 为解析后的只读值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ProviderProfileDto {
    pub id: String,
    pub name: String,
    pub preset: ProviderPresetIdDto,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub custom: Option<CustomConnectionDto>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    pub synced_models: Vec<String>,
    pub custom_models: Vec<String>,
    pub supports_model_listing: bool,
    pub api_key_configured: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(type = "Record<string, ModelOverrideDto>"))]
    pub model_overrides: BTreeMap<String, ModelOverrideDto>,
    #[serde(default)]
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "Record<string, ResolvedModelMetaDto>")
    )]
    pub resolved_models: BTreeMap<String, ResolvedModelMetaDto>,
}

/// 默认模型选择策略 DTO（`recent`：最近使用过的模型；`manual`：手工指定具体服务商与模型）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "DefaultModelMode", export_to = "provider/")
)]
pub enum DefaultModelModeDto {
    #[default]
    Recent,
    Manual,
}

/// 跨服务商指向具体模型的轻量引用 DTO（收藏与最近使用模型列表，均不含密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ModelRefDto {
    pub profile_id: String,
    pub model: String,
}

/// 运行时非敏感状态摘要（ADR-0013 / ADR-0014 / ADR-0021），绝不含任何密钥明文。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct RuntimeStatusDto {
    #[cfg_attr(feature = "ts-export", ts(type = "Platform"))]
    pub platform: PlatformDto,
    pub active_profile_id: Option<String>,
    pub active_model: Option<String>,
    #[serde(default)]
    pub default_model_mode: DefaultModelModeDto,
    #[serde(default)]
    pub default_model: Option<ModelRefDto>,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    pub default_reasoning_effort: Option<ReasoningEffortDto>,
    pub supported_reasoning_efforts: Vec<ReasoningEffortDto>,
    pub profiles: Vec<ProviderProfileDto>,
    pub provider_presets: Vec<ProviderPresetDto>,
    #[serde(default)]
    pub favorite_models: Vec<ModelRefDto>,
    #[serde(default)]
    pub recent_models: Vec<ModelRefDto>,
    #[serde(default)]
    pub max_steps: Option<u32>,
    pub auto_compact_enabled: bool,
    pub auto_compact_threshold_percent: u8,
}

/// 新增或更新单条连接配置与可选钥匙串凭据的入参（ADR-0021 第 5 节）。
///
/// `api_key` 直接反序列化为 `SecretString` 并在析构时清零；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SaveProviderProfileInput {
    pub id: String,
    pub name: String,
    pub preset: ProviderPresetIdDto,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub custom: Option<CustomConnectionDto>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub synced_models: Vec<String>,
    #[serde(default)]
    pub custom_models: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable, as = "Option<String>"))]
    pub api_key: Option<SecretString>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<bool>"))]
    pub clear_api_key: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(type = "Record<string, ModelOverrideDto>"))]
    pub model_overrides: BTreeMap<String, ModelOverrideDto>,
}

impl fmt::Debug for SaveProviderProfileInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveProviderProfileInput")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("preset", &self.preset)
            .field("custom", &self.custom)
            .field("max_output_tokens", &self.max_output_tokens)
            .field("synced_models", &self.synced_models)
            .field("custom_models", &self.custom_models)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("clear_api_key", &self.clear_api_key)
            .field("model_overrides", &self.model_overrides)
            .finish()
    }
}

/// 删除指定连接配置及其对应钥匙串条目的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct DeleteProviderProfileInput {
    pub profile_id: String,
}

/// 切换全局激活连接配置与模型的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetActiveModelInput {
    pub profile_id: String,
    pub model: String,
}

/// 设置或关闭当前运行态思考推理强度的入参（`effort: None` 表示关闭思考开关，非空取跨协议通用档位；仅更新内存运行态，不改写默认配置）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetReasoningEffortInput {
    #[serde(default)]
    pub effort: Option<ReasoningEffortDto>,
}

/// 设置持久化默认模型策略的入参（`manual` 必须附带有效 `defaultModel`，`recent` 禁止附带）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetDefaultModelPolicyInput {
    pub mode: DefaultModelModeDto,
    #[serde(default)]
    pub default_model: Option<ModelRefDto>,
}

/// 设置持久化默认思考推理强度的入参（`effort: None` 表示默认关闭思考，非空取跨协议通用档位）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetDefaultReasoningEffortInput {
    #[serde(default)]
    pub effort: Option<ReasoningEffortDto>,
}

/// 收藏或取消收藏指定连接配置下某个模型的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetModelFavoriteInput {
    pub profile_id: String,
    pub model: String,
    pub favorite: bool,
}

/// 设置或清除全局单轮最大执行步数的入参（ADR-0014 决策 9）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetMaxStepsInput {
    #[serde(default)]
    pub max_steps: Option<u32>,
}

/// 设置全局上下文自动压缩开关与触发阈值百分比的入参（阈值限定在 `50..=85`，ADR-0025 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetCompactionSettingsInput {
    pub auto_compact_enabled: bool,
    pub auto_compact_threshold_percent: u8,
}

/// 从上游列模型端点同步可用模型列表的入参（ADR-0021 第 5、6 节）。
///
/// `api_key` 仅在本次调用期间存于内存临时存储，绝不写钥匙串或磁盘；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SyncProviderModelsInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub profile_id: Option<String>,
    pub preset: ProviderPresetIdDto,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub custom: Option<CustomConnectionDto>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable, as = "Option<String>"))]
    pub api_key: Option<SecretString>,
}

impl fmt::Debug for SyncProviderModelsInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncProviderModelsInput")
            .field("profile_id", &self.profile_id)
            .field("preset", &self.preset)
            .field("custom", &self.custom)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// `sync_provider_models` 返回的归一化模型列表及按目录解析的元数据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SyncProviderModelsResult {
    pub models: Vec<String>,
    #[serde(default)]
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "Record<string, ResolvedModelMetaDto>")
    )]
    pub resolved_models: BTreeMap<String, ResolvedModelMetaDto>,
}

/// 按已落盘连接配置刷新上游模型列表并原子写回 `syncedModels` 的入参（ADR-0021 第 5、6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct RefreshProviderModelsInput {
    pub profile_id: String,
}

/// 针对指定连接配置与具体模型发起真实流式连通探测的入参（T-061）。
///
/// `api_key` 仅在本次调用期间存于内存临时存储，绝不写钥匙串或磁盘；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct TestProviderModelInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub profile_id: Option<String>,
    pub preset: ProviderPresetIdDto,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub custom: Option<CustomConnectionDto>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable, as = "Option<String>"))]
    pub api_key: Option<SecretString>,
    pub model: String,
}

impl fmt::Debug for TestProviderModelInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestProviderModelInput")
            .field("profile_id", &self.profile_id)
            .field("preset", &self.preset)
            .field("custom", &self.custom)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model", &self.model)
            .finish()
    }
}

/// `test_provider_model` 探测成功返回的目标模型与实测首响延迟（毫秒）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct TestProviderModelResult {
    pub model: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub latency_ms: u64,
}
