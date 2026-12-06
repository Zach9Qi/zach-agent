//! 非敏感多配置连接管理与原子落盘（`connection.json`，契约见 ADR-0013 第 2 节）。
//!
//! 约束：
//! - 本模块结构体与落盘 JSON 严禁包含任何 API 密钥或凭据字段；
//! - 首个正式版本前不做旧单配置格式迁移或兼容层：解析或一致性校验失败直接回退默认配置；
//! - 写入时在同一父目录创建唯一临时文件、刷盘后关闭句柄再 `rename` 原子替换（兼容 Windows 文件锁）。

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::{ProtocolKind, ReasoningEffort};
use provider_anthropic::AnthropicConfig;
use provider_openai_chat::OpenAiChatConfig;
use provider_openai_responses::OpenAiResponsesConfig;
use serde::{Deserialize, Serialize};

use crate::dto::{
    AnthropicProfileOptionsDto, IpcError, OpenAiChatProfileOptionsDto, ProtocolKindDto,
    ProviderProfileDto, ReasoningEffortDto,
};

/// 默认连接配置 ID。
pub const DEFAULT_PROFILE_ID: &str = "anthropic-default";

/// 默认连接配置名称。
pub const DEFAULT_PROFILE_NAME: &str = "Anthropic";

/// 默认模型名称。
pub const DEFAULT_MODEL: &str = "claude-sonnet-4-5";

/// 模型标识最大字符数（复用 `provider-common` 唯一真相源，与三协议 `list_models` 归一化口径完全一致）。
pub use provider_common::MAX_MODEL_ID_CHARS;

/// Profile ID 最大字节数（ASCII `[a-zA-Z0-9_-]`）。
pub const MAX_PROFILE_ID_BYTES: usize = 64;

/// Profile 展示名称最大字符数。
pub const MAX_PROFILE_NAME_CHARS: usize = 80;

/// 单轮最大执行步数允许最小值（ADR-0014 决策 7）。
pub const MIN_MAX_STEPS: u32 = 1;

/// 单轮最大执行步数允许最大值（ADR-0014 决策 7）。
pub const MAX_MAX_STEPS: u32 = 1_000;

/// Anthropic 单次输出上限允许最小值（ADR-0014 决策 8）。
pub const MIN_MAX_OUTPUT_TOKENS: u32 = 1;

/// Anthropic 单次输出上限允许最大值（ADR-0014 决策 8）。
pub const MAX_MAX_OUTPUT_TOKENS: u32 = 1_000_000;

/// 非敏感连接配置文件名（存放于 `app_config_dir` 下）。
pub const CONNECTION_CONFIG_FILENAME: &str = "connection.json";

/// 返回指定 Profile 在系统钥匙串中使用的隔离账户名（`provider-profile:<id>`）。
#[must_use]
pub fn profile_credential_key(profile_id: &str) -> String {
    format!("provider-profile:{profile_id}")
}

/// 落盘至 `connection.json` 的单条非敏感连接配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProfileConfig {
    pub id: String,
    pub name: String,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anthropic: Option<AnthropicProfileOptionsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_chat: Option<OpenAiChatProfileOptionsDto>,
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

    /// 转换为前端展示 DTO（附加钥匙串配置状态与按协议派生的可选档位，不含密钥明文）。
    #[must_use]
    pub fn to_dto(&self, api_key_configured: bool) -> ProviderProfileDto {
        let supported_reasoning_efforts = ProtocolKind::from(self.protocol)
            .supported_reasoning_efforts()
            .iter()
            .copied()
            .map(ReasoningEffortDto::from)
            .collect();
        ProviderProfileDto {
            id: self.id.clone(),
            name: self.name.clone(),
            protocol: self.protocol,
            base_url: self.base_url.clone(),
            anthropic: self.anthropic,
            openai_chat: self.openai_chat,
            synced_models: self.synced_models.clone(),
            custom_models: self.custom_models.clone(),
            reasoning_efforts: self.reasoning_efforts.clone(),
            supported_reasoning_efforts,
            api_key_configured,
        }
    }

    /// 构造 Anthropic Messages 适配器配置。
    #[must_use]
    pub fn to_anthropic_config(&self) -> Option<AnthropicConfig> {
        if self.protocol != ProtocolKindDto::AnthropicMessages {
            return None;
        }
        let options = self.anthropic.unwrap_or_default();
        Some(AnthropicConfig {
            provider_id: self.id.clone(),
            base_url: self.base_url.clone(),
            credential_key: self.credential_key(),
            auth_mode: options.auth_mode.into(),
            ..AnthropicConfig::default()
        })
    }

    /// 构造 OpenAI Chat Completions 适配器配置。
    #[must_use]
    pub fn to_openai_chat_config(&self) -> Option<OpenAiChatConfig> {
        if self.protocol != ProtocolKindDto::OpenAiChatCompletions {
            return None;
        }
        let options = self.openai_chat.unwrap_or_default();
        Some(OpenAiChatConfig {
            provider_id: self.id.clone(),
            base_url: self.base_url.clone(),
            credential_key: self.credential_key(),
            system_role: options.system_role.into(),
            max_tokens_param: options.max_tokens_param.into(),
            include_usage: options.include_usage,
            ..OpenAiChatConfig::default()
        })
    }

    /// 构造 OpenAI Responses 适配器配置（固定无状态 `store: None`，保障跨配置切换历史兼容）。
    #[must_use]
    pub fn to_openai_responses_config(&self) -> Option<OpenAiResponsesConfig> {
        if self.protocol != ProtocolKindDto::OpenAiResponses {
            return None;
        }
        Some(OpenAiResponsesConfig {
            provider_id: self.id.clone(),
            base_url: self.base_url.clone(),
            credential_key: self.credential_key(),
            store: None,
            previous_response_id: None,
            ..OpenAiResponsesConfig::default()
        })
    }
}

/// 落盘至 `connection.json` 的多配置存储根结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionStoreConfig {
    pub active_profile_id: Option<String>,
    pub active_model: Option<String>,
    pub profiles: Vec<ProviderProfileConfig>,
    #[serde(default)]
    pub max_steps: Option<u32>,
}

impl Default for ConnectionStoreConfig {
    fn default() -> Self {
        let default_profile = ProviderProfileConfig {
            id: DEFAULT_PROFILE_ID.to_owned(),
            name: DEFAULT_PROFILE_NAME.to_owned(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: provider_anthropic::DEFAULT_BASE_URL.to_owned(),
            anthropic: Some(AnthropicProfileOptionsDto::default()),
            openai_chat: None,
            synced_models: Vec::new(),
            custom_models: vec![DEFAULT_MODEL.to_owned()],
            reasoning_efforts: BTreeMap::new(),
        };
        Self {
            active_profile_id: Some(DEFAULT_PROFILE_ID.to_owned()),
            active_model: Some(DEFAULT_MODEL.to_owned()),
            profiles: vec![default_profile],
            max_steps: None,
        }
    }
}

impl ConnectionStoreConfig {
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

/// 校验全局单轮最大执行步数：`None` 表示不设上限，非空时必须在 `1..=1000` 内（ADR-0014 决策 7）。
pub fn validate_max_steps(raw: Option<u32>) -> Result<Option<u32>, IpcError> {
    match raw {
        None => Ok(None),
        Some(v) if (MIN_MAX_STEPS..=MAX_MAX_STEPS).contains(&v) => Ok(Some(v)),
        Some(v) => Err(IpcError::invalid_input(format!(
            "单轮最大步数须在 {MIN_MAX_STEPS} 到 {MAX_MAX_STEPS} 之间，当前为 {v}"
        ))),
    }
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

/// 校验协议专属选项互斥关系与取值范围，并为当前协议补全默认选项。
pub fn validate_protocol_options(
    protocol: ProtocolKindDto,
    anthropic: Option<AnthropicProfileOptionsDto>,
    openai_chat: Option<OpenAiChatProfileOptionsDto>,
) -> Result<
    (
        Option<AnthropicProfileOptionsDto>,
        Option<OpenAiChatProfileOptionsDto>,
    ),
    IpcError,
> {
    match protocol {
        ProtocolKindDto::AnthropicMessages => {
            if openai_chat.is_some() {
                return Err(IpcError::invalid_input(
                    "anthropic_messages 协议不能传入 openaiChat 专属选项",
                ));
            }
            let mut opts = anthropic.unwrap_or_default();
            opts.max_output_tokens = validate_max_output_tokens(opts.max_output_tokens)?;
            Ok((Some(opts), None))
        }
        ProtocolKindDto::OpenAiChatCompletions => {
            if anthropic.is_some() {
                return Err(IpcError::invalid_input(
                    "openai_chat_completions 协议不能传入 anthropic 专属选项",
                ));
            }
            Ok((None, Some(openai_chat.unwrap_or_default())))
        }
        ProtocolKindDto::OpenAiResponses => {
            if anthropic.is_some() || openai_chat.is_some() {
                return Err(IpcError::invalid_input(
                    "openai_responses 协议不能传入 anthropic 或 openaiChat 专属选项",
                ));
            }
            Ok((None, None))
        }
    }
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
    let base_url = validate_base_url(&profile.base_url)?;
    let (anthropic, openai_chat) =
        validate_protocol_options(profile.protocol, profile.anthropic, profile.openai_chat)?;
    let synced_models = validate_model_list(&profile.synced_models)?;
    let custom_models = validate_model_list(&profile.custom_models)?;
    let reasoning_efforts = converge_profile_reasoning_efforts(
        profile.protocol,
        &synced_models,
        &custom_models,
        &profile.reasoning_efforts,
    );
    Ok(ProviderProfileConfig {
        id,
        name,
        protocol: profile.protocol,
        base_url,
        anthropic,
        openai_chat,
        synced_models,
        custom_models,
        reasoning_efforts,
    })
}

/// 校验完整 `ConnectionStoreConfig` 跨字段不变量并返回归一化副本。
pub fn validate_connection_store_config(
    config: &ConnectionStoreConfig,
) -> Result<ConnectionStoreConfig, IpcError> {
    let max_steps = validate_max_steps(config.max_steps)?;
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

    Ok(ConnectionStoreConfig {
        active_profile_id,
        active_model,
        profiles,
        max_steps,
    })
}

/// 在磁盘加载路径清理越界的可选上限字段（重置为 `None`），防止仅因取值越界触发整文件回退（ADR-0014 决策 6）。
fn sanitize_loaded_store_bounds(store: &mut ConnectionStoreConfig) {
    if let Some(steps) = store.max_steps
        && !(MIN_MAX_STEPS..=MAX_MAX_STEPS).contains(&steps)
    {
        store.max_steps = None;
    }
    for profile in &mut store.profiles {
        if let Some(ref mut anthropic) = profile.anthropic
            && let Some(limit) = anthropic.max_output_tokens
            && !(MIN_MAX_OUTPUT_TOKENS..=MAX_MAX_OUTPUT_TOKENS).contains(&limit)
        {
            anthropic.max_output_tokens = None;
        }
    }
}

/// 从磁盘加载 `connection.json`；文件不存在、损坏或不符合核心跨字段不变量时回退默认配置。
///
/// 无效的 `reasoningEfforts` 条目在内存中丢弃，越界的 `maxSteps`/`maxOutputTokens` 重置为 `None`，
/// 不触发整文件回退（ADR-0014 决策 6）。
#[must_use]
pub fn load_connection_store_or_default(path: &Path) -> ConnectionStoreConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return ConnectionStoreConfig::default();
    };
    let Ok(mut parsed) = serde_json::from_str::<ConnectionStoreConfig>(&text) else {
        return ConnectionStoreConfig::default();
    };
    sanitize_loaded_store_bounds(&mut parsed);
    validate_connection_store_config(&parsed).unwrap_or_default()
}

/// 在目标文件同一父目录下写临时文件、刷盘后 `rename` 原子替换 `connection.json`。
pub fn save_connection_store_atomic(
    path: &Path,
    config: &ConnectionStoreConfig,
) -> Result<(), IpcError> {
    let validated = validate_connection_store_config(config)?;
    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化连接配置失败：{err}")))?;
    write_json_atomic(path, CONNECTION_CONFIG_FILENAME, &payload)
}

/// 通用的同目录临时文件写 + `sync_all` + 关闭句柄 + `rename` 原子替换写入。
pub(crate) fn write_json_atomic(
    path: &Path,
    file_label: &str,
    payload: &[u8],
) -> Result<(), IpcError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        IpcError::storage_error(format!("创建配置目录 `{}` 失败：{err}", parent.display()))
    })?;

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent, file_label)?;
    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(payload)?;
        tmp_file.write_all(b"\n")?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    // Windows 上 rename 目标前必须先关闭临时文件句柄，否则会触发共享冲突。
    drop(tmp_file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(IpcError::storage_error(format!(
            "写入 {file_label} 临时文件失败：{err}"
        )));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(IpcError::storage_error(format!(
            "原子替换 {file_label} 失败：{err}"
        )));
    }
    Ok(())
}

fn create_unique_temp_file(
    parent: &Path,
    file_label: &str,
) -> Result<(PathBuf, fs::File), IpcError> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_label}.tmp.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(IpcError::storage_error(format!(
                    "创建 {file_label} 临时文件失败：{err}"
                )));
            }
        }
    }
    Err(IpcError::storage_error(format!(
        "创建 {file_label} 临时文件重试次数超限"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{AuthModeDto, IpcErrorCode, OpenAiMaxTokensParamDto, OpenAiSystemRoleDto};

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
    fn validates_profile_id_name_models_and_mutually_exclusive_protocol_options() {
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
            validate_model_list(&["  gpt-5  ".into(), "gpt-5".into(), "o4-mini".into(),]).unwrap(),
            vec!["gpt-5".to_owned(), "o4-mini".to_owned()]
        );
        assert_eq!(
            validate_model(&"m".repeat(MAX_MODEL_ID_CHARS + 1))
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // 互斥协议选项校验与默认值补全
        let (ant, chat) =
            validate_protocol_options(ProtocolKindDto::AnthropicMessages, None, None).unwrap();
        assert_eq!(ant, Some(AnthropicProfileOptionsDto::default()));
        assert_eq!(chat, None);

        assert_eq!(
            validate_protocol_options(
                ProtocolKindDto::AnthropicMessages,
                None,
                Some(OpenAiChatProfileOptionsDto::default()),
            )
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_protocol_options(
                ProtocolKindDto::OpenAiChatCompletions,
                Some(AnthropicProfileOptionsDto::default()),
                None,
            )
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_protocol_options(
                ProtocolKindDto::OpenAiResponses,
                Some(AnthropicProfileOptionsDto::default()),
                None,
            )
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
    }

    #[test]
    fn enforces_store_cross_field_invariants_and_falls_back_on_legacy_or_corrupt_json() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-config-unit-{}", std::process::id()));
        let path = dir.join("deep").join("connection.json");
        let _ = fs::remove_dir_all(&dir);

        // 旧单配置 JSON 解析不匹配，自动回退默认配置（不做兼容迁移）。
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"provider":"anthropic","model":"claude-sonnet-4-5","baseUrl":"https://api.anthropic.com","authMode":"api_key"}"#,
        )
        .unwrap();
        assert_eq!(
            load_connection_store_or_default(&path),
            ConnectionStoreConfig::default()
        );

        // 跨字段不变量：悬空 activeProfileId、activeProfileId=None 但 activeModel!=None、模型不属于该配置均应拒登。
        let bad_store = ConnectionStoreConfig {
            active_profile_id: None,
            ..Default::default()
        };
        assert_eq!(
            validate_connection_store_config(&bad_store)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        let ghost_model = ConnectionStoreConfig {
            active_model: Some("nonexistent-model".into()),
            ..Default::default()
        };
        assert_eq!(
            validate_connection_store_config(&ghost_model)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );

        // 多配置原子落盘与重读。
        let multi = ConnectionStoreConfig {
            active_profile_id: Some("chat-relay".into()),
            active_model: Some("deepseek-chat".into()),
            profiles: vec![
                ProviderProfileConfig {
                    id: "ant-main".into(),
                    name: "Anthropic 主账号".into(),
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: "https://api.anthropic.com".into(),
                    anthropic: Some(AnthropicProfileOptionsDto {
                        auth_mode: AuthModeDto::ApiKey,
                        max_output_tokens: Some(8192),
                    }),
                    openai_chat: None,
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
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://relay.example.com".into(),
                    anthropic: None,
                    openai_chat: Some(OpenAiChatProfileOptionsDto {
                        system_role: OpenAiSystemRoleDto::System,
                        max_tokens_param: OpenAiMaxTokensParamDto::MaxTokens,
                        include_usage: false,
                    }),
                    synced_models: vec!["deepseek-chat".into()],
                    custom_models: Vec::new(),
                    reasoning_efforts: BTreeMap::from([(
                        "deepseek-chat".into(),
                        ReasoningEffortDto::Off,
                    )]),
                },
            ],
            max_steps: Some(25),
        };
        save_connection_store_atomic(&path, &multi).unwrap();
        assert_eq!(load_connection_store_or_default(&path), multi);

        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["connection.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_missing_new_fields_and_sanitizes_invalid_efforts_and_out_of_range_limits_without_fallback()
     {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-config-sanitize-{}", std::process::id()));
        let path = dir.join("connection.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. 缺少 reasoningEfforts / maxSteps / maxOutputTokens 的旧多配置 JSON 正常读入为空表与 null。
        fs::write(
            &path,
            r#"{
              "activeProfileId": "p1",
              "activeModel": "claude-sonnet-4-5",
              "profiles": [
                {
                  "id": "p1",
                  "name": "旧多配置",
                  "protocol": "anthropic_messages",
                  "baseUrl": "https://api.anthropic.com",
                  "anthropic": { "authMode": "api_key" },
                  "syncedModels": ["claude-sonnet-4-5"],
                  "customModels": []
                }
              ]
            }"#,
        )
        .unwrap();
        let loaded_old = load_connection_store_or_default(&path);
        assert_eq!(loaded_old.active_profile_id.as_deref(), Some("p1"));
        assert_eq!(loaded_old.max_steps, None);
        assert!(loaded_old.profiles[0].reasoning_efforts.is_empty());
        assert_eq!(
            loaded_old.profiles[0].anthropic.unwrap().max_output_tokens,
            None
        );

        // 2. 含不可用模型、协议不支持档位及越界 maxSteps(5000)/maxOutputTokens(0)：仅丢弃/重置非法项，不整文件回退。
        fs::write(
            &path,
            r#"{
              "activeProfileId": "p2",
              "activeModel": "gpt-5",
              "maxSteps": 5000,
              "profiles": [
                {
                  "id": "p1",
                  "name": "Anthropic 保留",
                  "protocol": "anthropic_messages",
                  "baseUrl": "https://api.anthropic.com",
                  "anthropic": { "authMode": "bearer", "maxOutputTokens": 0 },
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
                  "protocol": "openai_responses",
                  "baseUrl": "https://api.openai.com",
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
        let loaded_sanitized = load_connection_store_or_default(&path);
        assert_eq!(loaded_sanitized.active_profile_id.as_deref(), Some("p2"));
        assert_eq!(loaded_sanitized.active_model.as_deref(), Some("gpt-5"));
        assert_eq!(loaded_sanitized.max_steps, None);
        assert_eq!(loaded_sanitized.profiles.len(), 2);
        assert_eq!(loaded_sanitized.profiles[0].name, "Anthropic 保留");
        assert_eq!(
            loaded_sanitized.profiles[0].anthropic,
            Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::Bearer,
                max_output_tokens: None,
            })
        );
        assert_eq!(
            loaded_sanitized.profiles[0].reasoning_efforts,
            BTreeMap::from([("claude-opus-4-7".into(), ReasoningEffortDto::XHigh)])
        );
        assert_eq!(
            loaded_sanitized.profiles[1].reasoning_efforts,
            BTreeMap::from([("gpt-5".into(), ReasoningEffortDto::Off)])
        );

        // 3. 写入校验函数对边界与越界值的精确判定。
        assert_eq!(validate_max_steps(None).unwrap(), None);
        assert_eq!(validate_max_steps(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_max_steps(Some(1000)).unwrap(), Some(1000));
        assert_eq!(
            validate_max_steps(Some(0)).unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_max_steps(Some(1001)).unwrap_err().code,
            IpcErrorCode::InvalidInput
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
}
