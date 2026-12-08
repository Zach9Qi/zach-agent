//! 非敏感多配置服务商连接管理与原子落盘（`providers.json`，契约见 ADR-0021 第 1～6 节与 ADR-0013 第 2 节）。
//!
//! 约束：
//! - 本模块结构体与落盘 JSON 严禁包含任何 API 密钥或凭据字段，也不再包含通用运行偏好（`maxSteps` 已拆入 `settings.json`）；
//! - 预设配置的协议与根地址不落盘，运行期一律经 `provider_presets::resolve_connection_spec` 解析；
//! - 首个正式版本前不做旧配置文件格式迁移或兼容层：文件不存在、解析或一致性校验失败直接回退空默认配置；
//! - 写入时复用意图明确的同目录原子写原语 `config_store::write_json_atomic`。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use agent_core::{ProtocolKind, ReasoningEffort};
use provider_openai_chat::SystemRole;
use serde::{Deserialize, Serialize};

use crate::config_store::{PROVIDERS_CONFIG_FILENAME, write_json_atomic};
use crate::dto::{
    AuthModeDto, CustomConnectionDto, IpcError, ProtocolKindDto, ProviderPresetIdDto,
    ProviderProfileDto, ReasoningEffortDto,
};
pub use crate::model_refs::{
    MAX_RECENT_MODELS, ModelRefConfig, converge_model_refs, record_recent_model,
};
use crate::provider_presets::{PROVIDER_PRESETS, ResolvedConnection, resolve_connection_spec};

/// 模型标识最大字符数（复用 `provider-common` 唯一真相源，与三协议 `list_models` 归一化口径完全一致）。
pub use provider_common::MAX_MODEL_ID_CHARS;

/// Profile ID 最大字节数（ASCII `[a-zA-Z0-9_-]`）。
pub const MAX_PROFILE_ID_BYTES: usize = 64;

/// Profile 展示名称最大字符数。
pub const MAX_PROFILE_NAME_CHARS: usize = 80;

/// Anthropic 单次输出上限允许最小值（ADR-0014 决策 8）。
pub const MIN_MAX_OUTPUT_TOKENS: u32 = 1;

/// Anthropic 单次输出上限允许最大值（ADR-0014 决策 8）。
pub const MAX_MAX_OUTPUT_TOKENS: u32 = 1_000_000;

/// OpenAI 官方 API 主机名（仅自定义 OpenAI Chat 主机名小写全等该值时推断 `developer` 角色，ADR-0021 第 3 节）。
const OPENAI_OFFICIAL_HOST: &str = "api.openai.com";

/// 返回指定 Profile 在系统钥匙串中使用的隔离账户名（`provider-profile:<id>`）。
#[must_use]
pub fn profile_credential_key(profile_id: &str) -> String {
    format!("provider-profile:{profile_id}")
}

/// 归一化后的 URL 源三元组（`scheme` 与 `host` 小写，`port` 按协议补齐默认端口 80 / 443，ADR-0021 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

/// 落盘至 `providers.json` 的自定义连接配置（当且仅当 `preset == "custom"` 时存在，ADR-0021 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomConnectionConfig {
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<AuthModeDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
}

impl From<CustomConnectionDto> for CustomConnectionConfig {
    fn from(value: CustomConnectionDto) -> Self {
        Self {
            protocol: value.protocol,
            base_url: value.base_url,
            auth_mode: value.auth_mode,
            include_usage: value.include_usage,
        }
    }
}

impl From<&CustomConnectionDto> for CustomConnectionConfig {
    fn from(value: &CustomConnectionDto) -> Self {
        Self {
            protocol: value.protocol,
            base_url: value.base_url.clone(),
            auth_mode: value.auth_mode,
            include_usage: value.include_usage,
        }
    }
}

impl From<&CustomConnectionConfig> for CustomConnectionDto {
    fn from(value: &CustomConnectionConfig) -> Self {
        Self {
            protocol: value.protocol,
            base_url: value.base_url.clone(),
            auth_mode: value.auth_mode,
            include_usage: value.include_usage,
        }
    }
}

/// 落盘至 `providers.json` 的单条非敏感连接配置（ADR-0021 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProfileConfig {
    pub id: String,
    pub name: String,
    pub preset: ProviderPresetIdDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomConnectionConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub synced_models: Vec<String>,
    #[serde(default)]
    pub custom_models: Vec<String>,
    #[serde(default)]
    pub reasoning_efforts: BTreeMap<String, ReasoningEffortDto>,
}

impl ProviderProfileConfig {
    /// 返回该配置对应的钥匙串账户名。
    #[must_use]
    pub fn credential_key(&self) -> String {
        profile_credential_key(&self.id)
    }

    /// 按确定性顺序返回首个可用模型：先取 `synced_models` 首个，空则取 `custom_models` 首个。
    #[must_use]
    pub fn first_available_model(&self) -> Option<&str> {
        self.synced_models
            .first()
            .or_else(|| self.custom_models.first())
            .map(String::as_str)
    }

    /// 判断模型是否位于该配置的 `synced_models ∪ custom_models` 中。
    #[must_use]
    pub fn contains_model(&self, model: &str) -> bool {
        self.synced_models.iter().any(|m| m == model)
            || self.custom_models.iter().any(|m| m == model)
    }

    /// 按预设注册表或自定义连接解析统一的运行期连接参数（ADR-0021 第 4 节）。
    pub fn resolve(&self) -> Result<ResolvedConnection, IpcError> {
        resolve_connection_spec(self.preset, self.custom.as_ref()).map(|(resolved, _)| resolved)
    }

    /// 转换为前端展示 DTO（附加只读解析字段、钥匙串配置状态与按协议派生的可选档位，不含密钥明文）。
    #[must_use]
    pub fn to_dto(&self, api_key_configured: bool) -> ProviderProfileDto {
        let resolved = match self.resolve() {
            Ok(resolved) => resolved,
            Err(_) => {
                debug_assert!(false, "已校验的 ProviderProfileConfig 不应解析失败");
                PROVIDER_PRESETS[0].to_resolved_connection()
            }
        };
        let supported_reasoning_efforts = ProtocolKind::from(resolved.protocol)
            .supported_reasoning_efforts()
            .iter()
            .copied()
            .map(ReasoningEffortDto::from)
            .collect();
        ProviderProfileDto {
            id: self.id.clone(),
            name: self.name.clone(),
            preset: self.preset,
            protocol: resolved.protocol,
            base_url: resolved.base_url,
            custom: self.custom.as_ref().map(CustomConnectionDto::from),
            max_output_tokens: self.max_output_tokens,
            synced_models: self.synced_models.clone(),
            custom_models: self.custom_models.clone(),
            reasoning_efforts: self.reasoning_efforts.clone(),
            supported_reasoning_efforts,
            supports_model_listing: resolved.supports_model_listing,
            api_key_configured,
        }
    }
}

/// 落盘至 `providers.json` 的多配置服务商存储根结构。
///
/// 未配置服务商或 `providers.json` 不存在/损坏回退时默认为空，不预置任何默认服务商或模型。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderStoreConfig {
    pub active_profile_id: Option<String>,
    pub active_model: Option<String>,
    #[serde(default)]
    pub favorite_models: Vec<ModelRefConfig>,
    #[serde(default)]
    pub recent_models: Vec<ModelRefConfig>,
    pub profiles: Vec<ProviderProfileConfig>,
}

impl ProviderStoreConfig {
    /// 按 `profile_id` 查找配置。
    #[must_use]
    pub fn find_profile(&self, profile_id: &str) -> Option<&ProviderProfileConfig> {
        self.profiles.iter().find(|p| p.id == profile_id)
    }

    /// 返回当前激活配置（若存在）。
    #[must_use]
    pub fn active_profile(&self) -> Option<&ProviderProfileConfig> {
        let id = self.active_profile_id.as_deref()?;
        self.find_profile(id)
    }
}

/// 按自定义 OpenAI Chat 的 `baseUrl` 主机名推断系统提示词角色（ADR-0021 第 3 节）。
///
/// 仅当解析出的主机名小写全等 `api.openai.com` 时返回 `SystemRole::Developer`，其余一律返回 `SystemRole::System`。
#[must_use]
pub fn infer_openai_chat_system_role(base_url: &str) -> SystemRole {
    let Ok(parsed) = tauri::Url::parse(base_url.trim()) else {
        return SystemRole::System;
    };
    match parsed.host_str() {
        Some(host) if host.eq_ignore_ascii_case(OPENAI_OFFICIAL_HOST) => SystemRole::Developer,
        _ => SystemRole::System,
    }
}

/// 提取 `baseUrl` 的归一化源三元组（`scheme` 与 `host` 小写，`port` 缺省时 `http` 取 80、`https` 取 443）。
pub fn extract_normalized_origin(base_url: &str) -> Result<NormalizedOrigin, IpcError> {
    let normalized = validate_base_url(base_url)?;
    let parsed = tauri::Url::parse(&normalized)
        .map_err(|_| IpcError::invalid_input("Base URL 格式不合法"))?;
    let Some(host) = parsed.host_str().filter(|h| !h.trim().is_empty()) else {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    };
    let Some(port) = parsed.port_or_known_default() else {
        return Err(IpcError::invalid_input("Base URL 缺少有效端口"));
    };
    Ok(NormalizedOrigin {
        scheme: parsed.scheme().to_ascii_lowercase(),
        host: host.to_ascii_lowercase(),
        port,
    })
}

/// 校验 Profile ID：`1..=64` 字节且仅允许 ASCII 字母、数字、`-`、`_`。
pub fn validate_profile_id(raw: &str) -> Result<String, IpcError> {
    if raw.is_empty() || raw.len() > MAX_PROFILE_ID_BYTES {
        return Err(IpcError::invalid_input(format!(
            "连接配置 ID 长度须在 1 到 {MAX_PROFILE_ID_BYTES} 字节之间"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(IpcError::invalid_input(
            "连接配置 ID 仅允许使用 ASCII 字母、数字、连字符与下划线",
        ));
    }
    Ok(raw.to_owned())
}

/// 校验 Profile 展示名称：`trim()` 后 `1..=80` 标量值且无控制字符。
pub fn validate_profile_name(raw: &str) -> Result<String, IpcError> {
    if raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("连接配置名称不能包含控制字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("连接配置名称不能为空"));
    }
    if trimmed.chars().count() > MAX_PROFILE_NAME_CHARS {
        return Err(IpcError::invalid_input(format!(
            "连接配置名称不能超过 {MAX_PROFILE_NAME_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_owned())
}

/// 校验并归一化模型名称：`trim()` 后非空、无控制字符且 `<= 128` 字符（与三协议 `list_models` 一致）。
pub fn validate_model(raw: &str) -> Result<String, IpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("模型名称不能为空"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("模型名称不能包含控制字符"));
    }
    if trimmed.chars().count() > MAX_MODEL_ID_CHARS {
        return Err(IpcError::invalid_input(format!(
            "模型名称不能超过 {MAX_MODEL_ID_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_owned())
}

/// 校验并归一化模型列表（逐项校验并保序去重）。
pub fn validate_model_list(raw: &[String]) -> Result<Vec<String>, IpcError> {
    let mut out = Vec::with_capacity(raw.len());
    let mut seen = HashSet::with_capacity(raw.len());
    for item in raw {
        let normalized = validate_model(item)?;
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// 校验 Anthropic 可选最大输出 Token：`None` 表示按档位默认，非空时必须在 `1..=1_000_000` 内（ADR-0014 决策 8）。
pub fn validate_max_output_tokens(raw: Option<u32>) -> Result<Option<u32>, IpcError> {
    match raw {
        None => Ok(None),
        Some(v) if (MIN_MAX_OUTPUT_TOKENS..=MAX_MAX_OUTPUT_TOKENS).contains(&v) => Ok(Some(v)),
        Some(v) => Err(IpcError::invalid_input(format!(
            "最大输出 Token 须在 {MIN_MAX_OUTPUT_TOKENS} 到 {MAX_MAX_OUTPUT_TOKENS} 之间，当前为 {v}"
        ))),
    }
}

/// 按解析后的协议校验 `maxOutputTokens`：仅 `anthropic_messages` 可非空，其余协议必须为空（ADR-0021 第 3、4 节）。
pub fn validate_max_output_tokens_for_protocol(
    protocol: ProtocolKindDto,
    raw: Option<u32>,
) -> Result<Option<u32>, IpcError> {
    match protocol {
        ProtocolKindDto::AnthropicMessages => validate_max_output_tokens(raw),
        ProtocolKindDto::OpenAiChatCompletions | ProtocolKindDto::OpenAiResponses => {
            if raw.is_some() {
                return Err(IpcError::invalid_input(
                    "仅 anthropic_messages 协议允许设置最大输出 Token",
                ));
            }
            Ok(None)
        }
    }
}

/// 校验推理强度档位是否属于指定协议的可选档位（单一真相源：`ProtocolKind::supported_reasoning_efforts`）。
pub fn validate_reasoning_effort_for_protocol(
    protocol: ProtocolKindDto,
    effort: ReasoningEffortDto,
) -> Result<ReasoningEffortDto, IpcError> {
    let supported = ProtocolKind::from(protocol).supported_reasoning_efforts();
    if !supported.contains(&ReasoningEffort::from(effort)) {
        return Err(IpcError::invalid_input(format!(
            "当前协议不支持推理强度档位 `{effort:?}`"
        )));
    }
    Ok(effort)
}

/// 收敛单条 Profile 的按模型推理强度表：仅保留属于 `synced_models ∪ custom_models` 且受当前协议支持的条目。
///
/// 保存与加载共用同一收敛逻辑（ADR-0014 决策 6）。
#[must_use]
pub fn converge_profile_reasoning_efforts(
    protocol: ProtocolKindDto,
    synced_models: &[String],
    custom_models: &[String],
    raw: &BTreeMap<String, ReasoningEffortDto>,
) -> BTreeMap<String, ReasoningEffortDto> {
    let supported = ProtocolKind::from(protocol).supported_reasoning_efforts();
    raw.iter()
        .filter(|(model, effort)| {
            let model_available = synced_models.iter().any(|m| m == *model)
                || custom_models.iter().any(|m| m == *model);
            let effort_supported = supported.contains(&ReasoningEffort::from(**effort));
            model_available && effort_supported
        })
        .map(|(model, effort)| (model.clone(), *effort))
        .collect()
}

/// 校验自定义连接配置的 `baseUrl` 与协议专属选项互斥关系（ADR-0021 第 4 节）。
pub fn validate_custom_connection(
    raw: &CustomConnectionConfig,
) -> Result<CustomConnectionConfig, IpcError> {
    let base_url = validate_base_url(&raw.base_url)?;
    match raw.protocol {
        ProtocolKindDto::AnthropicMessages => {
            if raw.include_usage.is_some() {
                return Err(IpcError::invalid_input(
                    "anthropic_messages 自定义连接不能传入 includeUsage",
                ));
            }
        }
        ProtocolKindDto::OpenAiChatCompletions => {
            if raw.auth_mode.is_some() {
                return Err(IpcError::invalid_input(
                    "openai_chat_completions 自定义连接不能传入 authMode",
                ));
            }
        }
        ProtocolKindDto::OpenAiResponses => {
            if raw.auth_mode.is_some() || raw.include_usage.is_some() {
                return Err(IpcError::invalid_input(
                    "openai_responses 自定义连接不能传入 authMode 或 includeUsage",
                ));
            }
        }
    }
    Ok(CustomConnectionConfig {
        protocol: raw.protocol,
        base_url,
        auth_mode: raw.auth_mode,
        include_usage: raw.include_usage,
    })
}

/// 校验并归一化 `baseUrl`：仅允许 `http://` 或 `https://`，须含有效 host，严禁内嵌凭据段与查询/片段。
pub fn validate_base_url(raw: &str) -> Result<String, IpcError> {
    if raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("Base URL 不能包含控制字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("Base URL 不能为空"));
    }
    if trimmed.contains('\\') {
        return Err(IpcError::invalid_input("Base URL 不能包含反斜杠"));
    }
    // 显式校验 `scheme://authority` 形态：WHATWG `Url::parse` 会静默接受 `https:host`、
    // 折叠 `https:///v1` 为 host=`v1`，并把 `https://@host` 规范为空用户名，必须先拦住。
    let Some((_, after_scheme)) = trimmed.split_once("://") else {
        return Err(IpcError::invalid_input(
            "Base URL 仅允许使用 http:// 或 https:// 协议",
        ));
    };
    if after_scheme.starts_with('/') || after_scheme.starts_with('\\') {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    if authority.trim().is_empty() {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    if authority.contains('@') {
        return Err(IpcError::invalid_input(
            "Base URL 不允许内嵌 user:pass@ 凭据信息",
        ));
    }

    let parsed =
        tauri::Url::parse(trimmed).map_err(|_| IpcError::invalid_input("Base URL 格式不合法"))?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(IpcError::invalid_input(
            "Base URL 仅允许使用 http:// 或 https:// 协议",
        ));
    }
    if !parsed.has_host() || parsed.host_str().is_none_or(|h| h.trim().is_empty()) {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(IpcError::invalid_input(
            "Base URL 不允许内嵌 user:pass@ 凭据信息",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(IpcError::invalid_input("Base URL 不能包含查询参数或片段"));
    }

    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// 校验并归一化单条 `ProviderProfileConfig`；无效推理强度条目按 ADR-0014 决策 6 原地收敛丢弃，不报错。
pub fn validate_provider_profile(
    profile: &ProviderProfileConfig,
) -> Result<ProviderProfileConfig, IpcError> {
    let id = validate_profile_id(&profile.id)?;
    let name = validate_profile_name(&profile.name)?;
    let (resolved, custom) = resolve_connection_spec(profile.preset, profile.custom.as_ref())?;
    let max_output_tokens =
        validate_max_output_tokens_for_protocol(resolved.protocol, profile.max_output_tokens)?;
    let synced_models = validate_model_list(&profile.synced_models)?;
    let custom_models = validate_model_list(&profile.custom_models)?;
    let reasoning_efforts = converge_profile_reasoning_efforts(
        resolved.protocol,
        &synced_models,
        &custom_models,
        &profile.reasoning_efforts,
    );
    Ok(ProviderProfileConfig {
        id,
        name,
        preset: profile.preset,
        custom,
        max_output_tokens,
        synced_models,
        custom_models,
        reasoning_efforts,
    })
}

/// 校验完整 `ProviderStoreConfig` 跨字段不变量并返回归一化副本。
pub fn validate_provider_store_config(
    config: &ProviderStoreConfig,
) -> Result<ProviderStoreConfig, IpcError> {
    let mut profiles = Vec::with_capacity(config.profiles.len());
    let mut seen_ids = HashSet::with_capacity(config.profiles.len());
    for raw_profile in &config.profiles {
        let validated = validate_provider_profile(raw_profile)?;
        if !seen_ids.insert(validated.id.clone()) {
            return Err(IpcError::invalid_input(format!(
                "连接配置 ID `{}` 重复",
                validated.id
            )));
        }
        profiles.push(validated);
    }

    let (active_profile_id, active_model) = match (&config.active_profile_id, &config.active_model)
    {
        (None, Some(_)) => {
            return Err(IpcError::invalid_input(
                "未选择激活连接配置时 activeModel 必须为空",
            ));
        }
        (None, None) => (None, None),
        (Some(raw_id), raw_model) => {
            let id = validate_profile_id(raw_id)?;
            let Some(active_profile) = profiles.iter().find(|p| p.id == id) else {
                return Err(IpcError::invalid_input(format!(
                    "激活连接配置 `{id}` 不存在"
                )));
            };
            let resolved_model = match raw_model {
                Some(m) => {
                    let normalized = validate_model(m)?;
                    if !active_profile.contains_model(&normalized) {
                        return Err(IpcError::invalid_input(format!(
                            "激活模型 `{normalized}` 不属于连接配置 `{id}` 的可用模型列表"
                        )));
                    }
                    Some(normalized)
                }
                None => None,
            };
            (Some(id), resolved_model)
        }
    };

    let favorite_models = converge_model_refs(&profiles, &config.favorite_models, None);
    let recent_models =
        converge_model_refs(&profiles, &config.recent_models, Some(MAX_RECENT_MODELS));

    Ok(ProviderStoreConfig {
        active_profile_id,
        active_model,
        favorite_models,
        recent_models,
        profiles,
    })
}

/// 在磁盘加载路径清理 Anthropic 配置越界的 `maxOutputTokens`（重置为 `None`），防止仅因取值越界触发整文件回退（ADR-0014 决策 6）。
///
/// 非 Anthropic 协议带非空 `maxOutputTokens` 属于结构违约，不在此清理，交由后续校验触发整文件回退默认（ADR-0021 第 4 节）。
fn sanitize_loaded_store_bounds(store: &mut ProviderStoreConfig) {
    for profile in &mut store.profiles {
        let is_anthropic = profile
            .resolve()
            .is_ok_and(|resolved| resolved.protocol == ProtocolKindDto::AnthropicMessages);
        if is_anthropic
            && let Some(limit) = profile.max_output_tokens
            && !(MIN_MAX_OUTPUT_TOKENS..=MAX_MAX_OUTPUT_TOKENS).contains(&limit)
        {
            profile.max_output_tokens = None;
        }
    }
}

/// 从磁盘加载 `providers.json`；文件不存在、损坏、含旧形状/未知字段或不符合核心跨字段不变量时回退默认配置。
///
/// 无效的 `reasoningEfforts` 条目在内存中丢弃，Anthropic 越界的 `maxOutputTokens` 重置为 `None`，
/// 不触发整文件回退（ADR-0014 决策 6、ADR-0021 第 4 节）。
#[must_use]
pub fn load_provider_store_or_default(path: &Path) -> ProviderStoreConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return ProviderStoreConfig::default();
    };
    let Ok(mut parsed) = serde_json::from_str::<ProviderStoreConfig>(&text) else {
        return ProviderStoreConfig::default();
    };
    sanitize_loaded_store_bounds(&mut parsed);
    validate_provider_store_config(&parsed).unwrap_or_default()
}

/// 在目标文件同一父目录下写临时文件、刷盘后 `rename` 原子替换 `providers.json`。
pub fn save_provider_store_atomic(
    path: &Path,
    config: &ProviderStoreConfig,
) -> Result<(), IpcError> {
    let validated = validate_provider_store_config(config)?;
    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化服务商配置失败：{err}")))?;
    write_json_atomic(path, PROVIDERS_CONFIG_FILENAME, &payload)
}

#[cfg(test)]
mod tests {
    use provider_anthropic::AuthMode;
    use provider_openai_chat::MaxTokensParam;

    use super::*;
    use crate::dto::IpcErrorCode;

    #[test]
    fn base_url_validation_accepts_http_https_and_strips_trailing_slash() {
        assert_eq!(
            validate_base_url("https://api.anthropic.com").unwrap(),
            "https://api.anthropic.com"
        );
        assert_eq!(
            validate_base_url("http://127.0.0.1:8080/").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_base_url("  https://gw.example.com/v1/  ").unwrap(),
            "https://gw.example.com/v1"
        );
    }

    #[test]
    fn base_url_validation_rejects_disallowed_schemes_empty_host_and_userinfo() {
        for bad in [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://example.com",
            "javascript:alert(1)",
            "http://",
            "https:///v1",
            "https://user:pass@api.example.com",
            "https://user@api.example.com",
            "https://:pass@api.example.com",
            "https://@api.example.com",
            "https://api.example.com?key=1",
            "https://api.example.com#frag",
            "https://api.example.com/v1\n/extra",
            "https://api\t.example.com",
            "https://api.example.com/v1\r",
            "https://api.example.com\\path",
        ] {
            let err = validate_base_url(bad).expect_err(&format!("应拒绝 {bad:?}"));
            assert_eq!(err.code, IpcErrorCode::InvalidInput);
        }
    }

    #[test]
    fn infers_openai_chat_system_role_by_exact_lowercase_hostname() {
        assert_eq!(
            infer_openai_chat_system_role("https://api.openai.com"),
            SystemRole::Developer
        );
        assert_eq!(
            infer_openai_chat_system_role("HTTPS://API.OPENAI.COM:443/proxy"),
            SystemRole::Developer
        );
        for other in [
            "https://api.openai.com.evil.example",
            "https://api.openai.com.",
            "https://sub.api.openai.com",
            "http://127.0.0.1:8080",
            "https://relay.example.com",
            "not a url",
        ] {
            assert_eq!(
                infer_openai_chat_system_role(other),
                SystemRole::System,
                "主机 `{other}` 应推断为 system"
            );
        }
    }

    #[test]
    fn extracts_and_compares_normalized_origins() {
        let https_default = extract_normalized_origin("https://gw.example").unwrap();
        let https_explicit = extract_normalized_origin("HTTPS://GW.EXAMPLE:443/proxy/v2").unwrap();
        assert_eq!(
            https_default,
            NormalizedOrigin {
                scheme: "https".into(),
                host: "gw.example".into(),
                port: 443,
            }
        );
        assert_eq!(https_default, https_explicit);

        let http_default = extract_normalized_origin("http://gw.example").unwrap();
        let http_explicit = extract_normalized_origin("HTTP://GW.EXAMPLE:80/v1").unwrap();
        assert_eq!(http_default, http_explicit);
        assert_ne!(https_default, http_default);

        let https_alt_port = extract_normalized_origin("https://gw.example:8443").unwrap();
        assert_ne!(https_default, https_alt_port);

        let other_host = extract_normalized_origin("https://other.example").unwrap();
        assert_ne!(https_default, other_host);
    }

    #[test]
    fn validates_profile_id_name_models_preset_custom_exclusivity_and_max_output_tokens() {
        assert_eq!(validate_profile_id("ant_prod-1").unwrap(), "ant_prod-1");
        for bad_id in ["", "has space", "bad:colon", "a/b", &"x".repeat(65)] {
            assert_eq!(
                validate_profile_id(bad_id).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
        }

        assert_eq!(validate_profile_name("  公司中转  ").unwrap(), "公司中转");
        for bad_name in ["", "   ", "bad\nname", &"名".repeat(81)] {
            assert_eq!(
                validate_profile_name(bad_name).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
        }

        assert_eq!(
            validate_model_list(&["  gpt-5  ".into(), "gpt-5".into(), "o4-mini".into()]).unwrap(),
            vec!["gpt-5".to_owned(), "o4-mini".to_owned()]
        );
        assert_eq!(
            validate_model(&"m".repeat(MAX_MODEL_ID_CHARS + 1))
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // preset != custom 却带 custom -> 拒绝
        let preset_with_custom = ProviderProfileConfig {
            id: "ds-1".into(),
            name: "DeepSeek".into(),
            preset: ProviderPresetIdDto::Deepseek,
            custom: Some(CustomConnectionConfig {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://relay.example.com".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec!["deepseek-chat".into()],
            reasoning_efforts: BTreeMap::new(),
        };
        assert_eq!(
            validate_provider_profile(&preset_with_custom)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // preset == custom 却缺 custom -> 拒绝
        let custom_without_spec = ProviderProfileConfig {
            id: "custom-1".into(),
            name: "自定义".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: None,
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec![],
            reasoning_efforts: BTreeMap::new(),
        };
        assert_eq!(
            validate_provider_profile(&custom_without_spec)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // custom 字段与 protocol 不匹配 -> 全部拒绝
        for bad_custom in [
            CustomConnectionConfig {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: "https://relay.example.com".into(),
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            },
            CustomConnectionConfig {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: "https://relay.example.com".into(),
                auth_mode: None,
                include_usage: Some(false),
            },
            CustomConnectionConfig {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://relay.example.com".into(),
                auth_mode: None,
                include_usage: Some(true),
            },
            CustomConnectionConfig {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://relay.example.com".into(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            },
        ] {
            assert_eq!(
                validate_custom_connection(&bad_custom).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
        }

        // maxOutputTokens 仅允许 anthropic_messages 且在 1..=1_000_000 内
        assert_eq!(
            validate_max_output_tokens_for_protocol(ProtocolKindDto::AnthropicMessages, Some(8192))
                .unwrap(),
            Some(8192)
        );
        assert_eq!(
            validate_max_output_tokens_for_protocol(
                ProtocolKindDto::OpenAiChatCompletions,
                Some(1024)
            )
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_max_output_tokens_for_protocol(ProtocolKindDto::OpenAiResponses, Some(1024))
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }

    #[test]
    fn builds_provider_configs_from_resolved_preset_and_custom_connections() {
        let deepseek = ProviderProfileConfig {
            id: "ds-1".into(),
            name: "DeepSeek".into(),
            preset: ProviderPresetIdDto::Deepseek,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["deepseek-chat".into()],
            custom_models: vec![],
            reasoning_efforts: BTreeMap::new(),
        };
        let ds_resolved = deepseek.resolve().expect("应解析 DeepSeek 连接");
        let ds_cfg = ds_resolved
            .to_openai_chat_config(Some(&deepseek.id), deepseek.credential_key())
            .expect("应构造 OpenAI Chat 配置");
        assert_eq!(ds_cfg.provider_id, "ds-1");
        assert_eq!(ds_cfg.credential_key, deepseek.credential_key());
        assert_eq!(ds_cfg.base_url, "https://api.deepseek.com");
        assert_eq!(ds_cfg.api_path_prefix, "");
        assert_eq!(ds_cfg.system_role, SystemRole::System);
        assert!(ds_cfg.include_usage);
        assert_eq!(ds_cfg.max_tokens_param, MaxTokensParam::default());
        assert!(
            ds_resolved
                .to_anthropic_config(Some(&deepseek.id), deepseek.credential_key())
                .is_none()
        );
        assert!(
            ds_resolved
                .to_openai_responses_config(Some(&deepseek.id), deepseek.credential_key())
                .is_none()
        );

        let zhipu = ProviderProfileConfig {
            id: "zp-1".into(),
            name: "智谱".into(),
            preset: ProviderPresetIdDto::Zhipu,
            custom: None,
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec!["glm-5.4".into()],
            reasoning_efforts: BTreeMap::new(),
        };
        let zp_cfg = zhipu
            .resolve()
            .unwrap()
            .to_openai_chat_config(Some(&zhipu.id), zhipu.credential_key())
            .expect("应构造智谱配置");
        assert_eq!(zp_cfg.base_url, "https://open.bigmodel.cn/api/paas");
        assert_eq!(zp_cfg.api_path_prefix, "/v4");
        assert_eq!(zp_cfg.system_role, SystemRole::System);
        assert!(!zp_cfg.include_usage);

        let openai_preset = ProviderProfileConfig {
            id: "oa-1".into(),
            name: "OpenAI".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: vec![],
            reasoning_efforts: BTreeMap::new(),
        };
        let oa_cfg = openai_preset
            .resolve()
            .unwrap()
            .to_openai_responses_config(Some(&openai_preset.id), openai_preset.credential_key())
            .expect("应构造 Responses 配置");
        assert_eq!(oa_cfg.provider_id, "oa-1");
        assert_eq!(oa_cfg.base_url, "https://api.openai.com");
        assert_eq!(oa_cfg.store, None);

        let custom_openai = ProviderProfileConfig {
            id: "custom-oa".into(),
            name: "OpenAI Chat 官方".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionConfig {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://api.openai.com".into(),
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["gpt-4o".into()],
            custom_models: vec![],
            reasoning_efforts: BTreeMap::new(),
        };
        let custom_oa_cfg = custom_openai
            .resolve()
            .unwrap()
            .to_openai_chat_config(Some(&custom_openai.id), custom_openai.credential_key())
            .unwrap();
        assert_eq!(custom_oa_cfg.api_path_prefix, "/v1");
        assert_eq!(custom_oa_cfg.system_role, SystemRole::Developer);
        assert!(!custom_oa_cfg.include_usage);

        let custom_ant_default = ProviderProfileConfig {
            id: "custom-ant-1".into(),
            name: "自定义 Anthropic 默认".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionConfig {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://relay.example.com".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec![],
            reasoning_efforts: BTreeMap::new(),
        };
        assert_eq!(
            custom_ant_default
                .resolve()
                .unwrap()
                .to_anthropic_config(
                    Some(&custom_ant_default.id),
                    custom_ant_default.credential_key(),
                )
                .unwrap()
                .auth_mode,
            AuthMode::ApiKey
        );

        let custom_ant_bearer = ProviderProfileConfig {
            custom: Some(CustomConnectionConfig {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://relay.example.com".into(),
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            ..custom_ant_default
        };
        assert_eq!(
            custom_ant_bearer
                .resolve()
                .unwrap()
                .to_anthropic_config(
                    Some(&custom_ant_bearer.id),
                    custom_ant_bearer.credential_key(),
                )
                .unwrap()
                .auth_mode,
            AuthMode::Bearer
        );
    }

    #[test]
    fn default_provider_store_is_empty() {
        let default_store = ProviderStoreConfig::default();
        assert_eq!(default_store.active_profile_id, None);
        assert_eq!(default_store.active_model, None);
        assert!(default_store.profiles.is_empty());
        assert_eq!(default_store.active_profile(), None);
        assert_eq!(
            validate_provider_store_config(&default_store).unwrap(),
            default_store
        );
    }

    #[test]
    fn enforces_store_cross_field_invariants_and_falls_back_on_t057_shape_or_corrupt_json() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-config-unit-{}", std::process::id()));
        let path = dir.join("deep").join("providers.json");
        let _ = fs::remove_dir_all(&dir);

        // 文件不存在时返回空默认配置，不预置任何服务商或模型。
        let missing_loaded = load_provider_store_or_default(&path);
        assert_eq!(missing_loaded, ProviderStoreConfig::default());
        assert!(missing_loaded.profiles.is_empty());

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for invalid_raw in [
            // 旧单配置
            r#"{"provider":"anthropic","model":"claude-sonnet-4-5","baseUrl":"https://api.anthropic.com","authMode":"api_key"}"#,
            // 语法损坏
            "{ not valid json",
            // T-057 形状（顶层含 protocol / baseUrl，缺 preset）
            r#"{
              "activeProfileId": "anthropic",
              "activeModel": "claude-sonnet-4-5",
              "profiles": [
                {
                  "id": "anthropic",
                  "name": "Anthropic",
                  "protocol": "anthropic_messages",
                  "baseUrl": "https://api.anthropic.com",
                  "anthropic": { "authMode": "api_key" },
                  "syncedModels": ["claude-sonnet-4-5"],
                  "customModels": []
                }
              ]
            }"#,
            // 非 Anthropic 协议带非空 maxOutputTokens -> 整文件回退默认
            r#"{
              "activeProfileId": "ds-1",
              "activeModel": "deepseek-chat",
              "profiles": [
                {
                  "id": "ds-1",
                  "name": "DeepSeek",
                  "preset": "deepseek",
                  "maxOutputTokens": 4096,
                  "syncedModels": ["deepseek-chat"],
                  "customModels": []
                }
              ]
            }"#,
        ] {
            fs::write(&path, invalid_raw).unwrap();
            let fallback = load_provider_store_or_default(&path);
            assert_eq!(
                fallback,
                ProviderStoreConfig::default(),
                "非法或 T-057 旧形状的 providers.json 必须整文件回退空默认"
            );
            assert!(fallback.profiles.is_empty());
            assert_eq!(fallback.active_profile_id, None);
            assert_eq!(fallback.active_model, None);
        }

        // 跨字段不变量：悬空 activeProfileId、activeProfileId=None 但 activeModel!=None、模型不属于该配置均应拒登。
        let sample_profile = ProviderProfileConfig {
            id: "ant-sample".into(),
            name: "Anthropic".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into()],
            reasoning_efforts: BTreeMap::new(),
        };

        let model_without_profile = ProviderStoreConfig {
            active_profile_id: None,
            active_model: Some("claude-sonnet-4-5".into()),
            profiles: vec![sample_profile.clone()],
            ..Default::default()
        };
        assert_eq!(
            validate_provider_store_config(&model_without_profile)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        let dangling_profile = ProviderStoreConfig {
            active_profile_id: Some("missing-profile".into()),
            active_model: None,
            profiles: vec![sample_profile.clone()],
            ..Default::default()
        };
        assert_eq!(
            validate_provider_store_config(&dangling_profile)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        let ghost_model = ProviderStoreConfig {
            active_profile_id: Some("ant-sample".into()),
            active_model: Some("nonexistent-model".into()),
            profiles: vec![sample_profile],
            ..Default::default()
        };
        assert_eq!(
            validate_provider_store_config(&ghost_model)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // 多配置原子落盘与重读：写入与读出相等，且预设配置落盘 JSON 不含 protocol / baseUrl 键。
        let multi = ProviderStoreConfig {
            active_profile_id: Some("chat-relay".into()),
            active_model: Some("deepseek-chat".into()),
            favorite_models: vec![ModelRefConfig {
                profile_id: "ant-main".into(),
                model: "claude-opus-4-1".into(),
            }],
            recent_models: vec![ModelRefConfig {
                profile_id: "chat-relay".into(),
                model: "deepseek-chat".into(),
            }],
            profiles: vec![
                ProviderProfileConfig {
                    id: "ant-main".into(),
                    name: "Anthropic 主账号".into(),
                    preset: ProviderPresetIdDto::Anthropic,
                    custom: None,
                    max_output_tokens: Some(8192),
                    synced_models: vec!["claude-sonnet-4-5".into()],
                    custom_models: vec!["claude-opus-4-1".into()],
                    reasoning_efforts: BTreeMap::from([(
                        "claude-sonnet-4-5".into(),
                        ReasoningEffortDto::High,
                    )]),
                },
                ProviderProfileConfig {
                    id: "chat-relay".into(),
                    name: "DeepSeek 中转".into(),
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionConfig {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: "https://relay.example.com".into(),
                        auth_mode: None,
                        include_usage: Some(false),
                    }),
                    max_output_tokens: None,
                    synced_models: vec!["deepseek-chat".into()],
                    custom_models: Vec::new(),
                    reasoning_efforts: BTreeMap::from([(
                        "deepseek-chat".into(),
                        ReasoningEffortDto::Off,
                    )]),
                },
            ],
        };
        save_provider_store_atomic(&path, &multi).unwrap();
        let disk_val: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(disk_val.get("maxSteps").is_none());
        let preset_obj = disk_val["profiles"][0].as_object().unwrap();
        assert!(
            !preset_obj.contains_key("protocol") && !preset_obj.contains_key("baseUrl"),
            "预设配置落盘 JSON 不得包含 protocol 或 baseUrl 键：{preset_obj:?}"
        );
        assert!(!preset_obj.contains_key("custom"));
        assert_eq!(load_provider_store_or_default(&path), multi);

        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["providers.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_invalid_efforts_and_out_of_range_anthropic_max_output_tokens_without_fallback() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-config-sanitize-{}", std::process::id()));
        let path = dir.join("providers.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            &path,
            r#"{
              "activeProfileId": "p2",
              "activeModel": "gpt-5",
              "profiles": [
                {
                  "id": "p1",
                  "name": "Anthropic 保留",
                  "preset": "anthropic",
                  "maxOutputTokens": 0,
                  "syncedModels": ["claude-sonnet-4-5"],
                  "customModels": ["claude-opus-4-7"],
                  "reasoningEfforts": {
                    "claude-sonnet-4-5": "none",
                    "claude-opus-4-7": "xhigh",
                    "deleted-model": "high"
                  }
                },
                {
                  "id": "p2",
                  "name": "OpenAI 保留",
                  "preset": "openai",
                  "syncedModels": ["gpt-5"],
                  "customModels": [],
                  "reasoningEfforts": {
                    "gpt-5": "none",
                    "ghost": "max"
                  }
                }
              ]
            }"#,
        )
        .unwrap();
        let loaded = load_provider_store_or_default(&path);
        assert_eq!(loaded.active_profile_id.as_deref(), Some("p2"));
        assert_eq!(loaded.active_model.as_deref(), Some("gpt-5"));
        assert_eq!(loaded.profiles.len(), 2);
        assert_eq!(loaded.profiles[0].name, "Anthropic 保留");
        assert_eq!(loaded.profiles[0].max_output_tokens, None);
        assert_eq!(
            loaded.profiles[0].reasoning_efforts,
            BTreeMap::from([("claude-opus-4-7".into(), ReasoningEffortDto::XHigh)])
        );
        assert_eq!(
            loaded.profiles[1].reasoning_efforts,
            BTreeMap::from([("gpt-5".into(), ReasoningEffortDto::Off)])
        );

        assert_eq!(validate_max_output_tokens(None).unwrap(), None);
        assert_eq!(validate_max_output_tokens(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_max_output_tokens(Some(8192)).unwrap(), Some(8192));
        assert_eq!(
            validate_max_output_tokens(Some(1_000_000)).unwrap(),
            Some(1_000_000)
        );
        assert_eq!(
            validate_max_output_tokens(Some(0)).unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_max_output_tokens(Some(1_000_001))
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_and_converges_dirty_favorite_and_recent_model_refs_without_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-config-dirty-refs-{}",
            std::process::id()
        ));
        let path = dir.join("providers.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let models: Vec<String> = (1..=25).map(|i| format!("m-{i:02}")).collect();
        let profile = ProviderProfileConfig {
            id: "p1".into(),
            name: "测试服务商".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: models.clone(),
            custom_models: vec!["custom-1".into()],
            reasoning_efforts: BTreeMap::new(),
        };

        // 1. 直接验证 converge_model_refs 的悬空剪除、保序去重与上限截断分支。
        let mut raw_refs = vec![
            ModelRefConfig {
                profile_id: "ghost-profile".into(),
                model: "m-01".into(),
            },
            ModelRefConfig {
                profile_id: "p1".into(),
                model: "m-01".into(),
            },
            ModelRefConfig {
                profile_id: "p1".into(),
                model: "m-01".into(),
            },
            ModelRefConfig {
                profile_id: "p1".into(),
                model: "removed-model".into(),
            },
        ];
        for model in &models[1..] {
            raw_refs.push(ModelRefConfig {
                profile_id: "p1".into(),
                model: model.clone(),
            });
        }
        let converged_unlimited =
            converge_model_refs(std::slice::from_ref(&profile), &raw_refs, None);
        assert_eq!(converged_unlimited.len(), 25);
        assert_eq!(converged_unlimited[0].model, "m-01");
        assert_eq!(converged_unlimited[1].model, "m-02");

        let converged_capped = converge_model_refs(&[profile], &raw_refs, Some(MAX_RECENT_MODELS));
        assert_eq!(converged_capped.len(), MAX_RECENT_MODELS);
        assert_eq!(converged_capped[0].model, "m-01");
        assert_eq!(converged_capped[MAX_RECENT_MODELS - 1].model, "m-20");

        // 2. 磁盘 providers.json 含悬空/重复/超限 favoriteModels 与 recentModels 时加载期自动收敛且不触发整文件回退。
        let mut recent_json: Vec<serde_json::Value> = vec![
            serde_json::json!({ "profileId": "deleted-prof", "model": "m-01" }),
            serde_json::json!({ "profileId": "p1", "model": "custom-1" }),
            serde_json::json!({ "profileId": "p1", "model": "custom-1" }),
            serde_json::json!({ "profileId": "p1", "model": "ghost-model" }),
        ];
        for model in &models {
            recent_json.push(serde_json::json!({ "profileId": "p1", "model": model }));
        }
        fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "activeProfileId": "p1",
                "activeModel": "m-01",
                "favoriteModels": [
                    { "profileId": "deleted-prof", "model": "m-01" },
                    { "profileId": "p1", "model": "custom-1" },
                    { "profileId": "p1", "model": "custom-1" },
                    { "profileId": "p1", "model": "ghost-model" },
                    { "profileId": "p1", "model": "m-02" }
                ],
                "recentModels": recent_json,
                "profiles": [
                    {
                        "id": "p1",
                        "name": "测试服务商",
                        "preset": "openai",
                        "syncedModels": models,
                        "customModels": ["custom-1"]
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let loaded = load_provider_store_or_default(&path);
        assert_eq!(loaded.profiles.len(), 1);
        assert_eq!(loaded.active_profile_id.as_deref(), Some("p1"));
        assert_eq!(
            loaded.favorite_models,
            vec![
                ModelRefConfig {
                    profile_id: "p1".into(),
                    model: "custom-1".into(),
                },
                ModelRefConfig {
                    profile_id: "p1".into(),
                    model: "m-02".into(),
                },
            ]
        );
        assert_eq!(loaded.recent_models.len(), MAX_RECENT_MODELS);
        assert_eq!(loaded.recent_models[0].model, "custom-1");
        assert_eq!(loaded.recent_models[1].model, "m-01");
        assert_eq!(loaded.recent_models[MAX_RECENT_MODELS - 1].model, "m-19");

        let _ = fs::remove_dir_all(&dir);
    }
}
