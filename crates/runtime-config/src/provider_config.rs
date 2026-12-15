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

use runtime_dto::{
    AuthModeDto, CustomConnectionDto, DefaultModelModeDto, IpcError, ModelOverrideDto,
    ProtocolKindDto, ProviderPresetIdDto, ProviderProfileDto,
};
use serde::{Deserialize, Serialize};

use crate::config_store::{PROVIDERS_CONFIG_FILENAME, write_json_atomic};
use crate::default_model::{sanitize_loaded_default_model, validate_default_model_in_store};
use crate::model_catalog::resolve_models;
use crate::model_overrides::{ModelOverrideConfig, validate_model_overrides};
pub use crate::model_refs::{
    MAX_RECENT_MODELS, ModelRefConfig, converge_model_refs, record_recent_model,
};
use crate::provider_presets::{
    OpenAiChatSystemRole, PROVIDER_PRESETS, ResolvedConnection, resolve_connection_spec,
};

/// 模型标识最大字符数（复用 `agent-core` 唯一真相源，与三协议 `list_models` 归一化口径完全一致）。
pub use agent_core::MAX_MODEL_ID_CHARS;

/// Profile ID 最大字节数（ASCII `[a-zA-Z0-9_-]`）。
pub const MAX_PROFILE_ID_BYTES: usize = 64;

/// Profile 展示名称最大字符数。
pub const MAX_PROFILE_NAME_CHARS: usize = 80;

/// Anthropic 单次输出上限允许最小值（ADR-0014 决策 8）。
pub const MIN_MAX_OUTPUT_TOKENS: u32 = 1;

/// Anthropic 单次输出上限允许最大值（ADR-0014 决策 8）。
pub const MAX_MAX_OUTPUT_TOKENS: u32 = 1_000_000;

/// 单模型自定义上下文窗口允许最小值（ADR-0025 第 1 节）。
pub const MIN_MODEL_CONTEXT_WINDOW: u64 = 1_024;

/// 单模型自定义上下文窗口允许最大值（ADR-0025 第 1 节）。
pub const MAX_MODEL_CONTEXT_WINDOW: u64 = 10_000_000;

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

/// 落盘至 `providers.json` 的单条非敏感连接配置（ADR-0021 第 4 节、ADR-0027）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_overrides: BTreeMap<String, ModelOverrideConfig>,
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

    /// 转换为前端展示 DTO（附加只读解析字段与钥匙串配置状态，不含密钥明文）。
    #[must_use]
    pub fn to_dto(&self, api_key_configured: bool) -> ProviderProfileDto {
        let resolved = match self.resolve() {
            Ok(resolved) => resolved,
            Err(_) => {
                debug_assert!(false, "已校验的 ProviderProfileConfig 不应解析失败");
                PROVIDER_PRESETS[0].to_resolved_connection()
            }
        };
        let model_overrides = self
            .model_overrides
            .iter()
            .map(|(k, v)| (k.clone(), ModelOverrideDto::from(v)))
            .collect();
        let resolved_models = resolve_models(
            self.synced_models
                .iter()
                .chain(self.custom_models.iter())
                .map(String::as_str),
            &self.model_overrides,
        );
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
            supports_model_listing: resolved.supports_model_listing,
            api_key_configured,
            model_overrides,
            resolved_models,
        }
    }
}

/// 落盘至 `providers.json` 的多配置服务商存储根结构。
///
/// 未配置服务商或 `providers.json` 不存在/损坏回退时默认为空，不预置任何默认服务商或模型。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderStoreConfig {
    pub active_profile_id: Option<String>,
    pub active_model: Option<String>,
    #[serde(default)]
    pub default_model_mode: DefaultModelModeDto,
    #[serde(default)]
    pub default_model: Option<ModelRefConfig>,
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

/// 判断 `baseUrl` 的主机名小写是否全等 OpenAI 官方主机 `api.openai.com`。
#[must_use]
pub fn is_openai_official_host(base_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(base_url.trim()) else {
        return false;
    };
    parsed
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case(OPENAI_OFFICIAL_HOST))
}

/// 按自定义 OpenAI Chat 的 `baseUrl` 主机名推断系统提示词角色（ADR-0021 第 3 节）。
///
/// 仅当解析出的主机名小写全等 `api.openai.com` 时返回 `OpenAiChatSystemRole::Developer`，其余一律返回 `OpenAiChatSystemRole::System`。
#[must_use]
pub fn infer_openai_chat_system_role(base_url: &str) -> OpenAiChatSystemRole {
    if is_openai_official_host(base_url) {
        OpenAiChatSystemRole::Developer
    } else {
        OpenAiChatSystemRole::System
    }
}

/// 提取 `baseUrl` 的归一化源三元组（`scheme` 与 `host` 小写，`port` 缺省时 `http` 取 80、`https` 取 443）。
pub fn extract_normalized_origin(base_url: &str) -> Result<NormalizedOrigin, IpcError> {
    let normalized = validate_base_url(base_url)?;
    let parsed =
        url::Url::parse(&normalized).map_err(|_| IpcError::invalid_input("Base URL 格式不合法"))?;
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
    if let Some(normalized) = agent_core::normalize_model_id(raw) {
        return Ok(normalized);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("模型名称不能为空"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("模型名称不能包含控制字符"));
    }
    Err(IpcError::invalid_input(format!(
        "模型名称不能超过 {MAX_MODEL_ID_CHARS} 个字符"
    )))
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
        url::Url::parse(trimmed).map_err(|_| IpcError::invalid_input("Base URL 格式不合法"))?;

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

/// 校验并归一化单条 `ProviderProfileConfig`。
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
    let model_overrides = validate_model_overrides(&profile.model_overrides)?;
    Ok(ProviderProfileConfig {
        id,
        name,
        preset: profile.preset,
        custom,
        max_output_tokens,
        synced_models,
        custom_models,
        model_overrides,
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

    let default_model = validate_default_model_in_store(
        config.default_model_mode,
        config.default_model.as_ref(),
        &profiles,
    )?;
    let favorite_models = converge_model_refs(&profiles, &config.favorite_models, None);
    let recent_models =
        converge_model_refs(&profiles, &config.recent_models, Some(MAX_RECENT_MODELS));

    Ok(ProviderStoreConfig {
        active_profile_id,
        active_model,
        default_model_mode: config.default_model_mode,
        default_model,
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
    sanitize_loaded_default_model(store);
}

/// 从磁盘加载 `providers.json`；文件不存在、损坏、含旧形状/未知字段或不符合核心跨字段不变量时回退默认配置。
///
/// Anthropic 越界的 `maxOutputTokens` 在内存中重置为 `None`，
/// 不触发整文件回退（ADR-0021 第 4 节）。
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
#[path = "tests/provider_config.rs"]
mod tests;
