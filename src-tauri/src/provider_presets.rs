//! 宿主静态服务商预设注册表与统一连接解析（唯一真相源，ADR-0021 第 2～4 节）。
//!
//! 约束：
//! - 全部官方预设端点、路径前缀、兼容开关与默认模型均只在本模块维护，经 `RuntimeStatusDto.providerPresets` 下发给前端；
//! - 适配器构建、`send_message` 运行前快照与 `sync_provider_models` 一律只读本模块产出的 [`ResolvedConnection`]。

use provider_anthropic::{AnthropicConfig, AuthMode};
use provider_openai_chat::{DEFAULT_API_PATH_PREFIX, OpenAiChatConfig, SystemRole};
use provider_openai_responses::OpenAiResponsesConfig;

use crate::dto::{AuthModeDto, IpcError, ProtocolKindDto, ProviderPresetDto, ProviderPresetIdDto};
use crate::provider_config::{
    CustomConnectionConfig, infer_openai_chat_system_role, validate_custom_connection,
};

/// 静态服务商预设条目（不含 `custom`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPresetSpec {
    pub id: ProviderPresetIdDto,
    pub name: &'static str,
    pub protocol: ProtocolKindDto,
    pub base_url: &'static str,
    pub api_path_prefix: &'static str,
    pub supports_model_listing: bool,
    pub default_models: &'static [&'static str],
    pub system_role: Option<SystemRole>,
    pub include_usage: Option<bool>,
    pub auth_mode: Option<AuthMode>,
}

impl ProviderPresetSpec {
    /// 投影为面向前端只读下发的 `ProviderPresetDto`。
    #[must_use]
    pub fn to_dto(&self) -> ProviderPresetDto {
        ProviderPresetDto {
            id: self.id,
            name: self.name.to_owned(),
            protocol: self.protocol,
            base_url: self.base_url.to_owned(),
            supports_model_listing: self.supports_model_listing,
            default_models: self
                .default_models
                .iter()
                .map(|model| (*model).to_owned())
                .collect(),
        }
    }

    /// 解析为运行期统一的 [`ResolvedConnection`]。
    #[must_use]
    pub fn to_resolved_connection(&self) -> ResolvedConnection {
        ResolvedConnection {
            preset: self.id,
            protocol: self.protocol,
            base_url: self.base_url.to_owned(),
            api_path_prefix: self.api_path_prefix.to_owned(),
            auth_mode: self.auth_mode.unwrap_or(AuthMode::ApiKey),
            system_role: self.system_role.unwrap_or(SystemRole::System),
            include_usage: self.include_usage.unwrap_or(true),
            supports_model_listing: self.supports_model_listing,
        }
    }
}

/// 首批 7 个官方服务商预设（固定表序，取值见 ADR-0021 第 2 节）。
pub const PROVIDER_PRESETS: &[ProviderPresetSpec] = &[
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Anthropic,
        name: "Anthropic",
        protocol: ProtocolKindDto::AnthropicMessages,
        base_url: "https://api.anthropic.com",
        api_path_prefix: DEFAULT_API_PATH_PREFIX,
        supports_model_listing: true,
        default_models: &[],
        system_role: None,
        include_usage: None,
        auth_mode: Some(AuthMode::ApiKey),
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Openai,
        name: "OpenAI",
        protocol: ProtocolKindDto::OpenAiResponses,
        base_url: "https://api.openai.com",
        api_path_prefix: DEFAULT_API_PATH_PREFIX,
        supports_model_listing: true,
        default_models: &[],
        system_role: None,
        include_usage: None,
        auth_mode: None,
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Deepseek,
        name: "DeepSeek",
        protocol: ProtocolKindDto::OpenAiChatCompletions,
        base_url: "https://api.deepseek.com",
        api_path_prefix: "",
        supports_model_listing: true,
        default_models: &[],
        system_role: Some(SystemRole::System),
        include_usage: Some(true),
        auth_mode: None,
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Openrouter,
        name: "OpenRouter",
        protocol: ProtocolKindDto::OpenAiChatCompletions,
        base_url: "https://openrouter.ai/api",
        api_path_prefix: DEFAULT_API_PATH_PREFIX,
        supports_model_listing: true,
        default_models: &[],
        system_role: Some(SystemRole::System),
        include_usage: Some(false),
        auth_mode: None,
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Moonshot,
        name: "Moonshot（Kimi）",
        protocol: ProtocolKindDto::OpenAiChatCompletions,
        base_url: "https://api.moonshot.cn",
        api_path_prefix: DEFAULT_API_PATH_PREFIX,
        supports_model_listing: true,
        default_models: &[],
        system_role: Some(SystemRole::System),
        include_usage: Some(true),
        auth_mode: None,
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Zhipu,
        name: "智谱",
        protocol: ProtocolKindDto::OpenAiChatCompletions,
        base_url: "https://open.bigmodel.cn/api/paas",
        api_path_prefix: "/v4",
        supports_model_listing: false,
        default_models: &["glm-5.4"],
        system_role: Some(SystemRole::System),
        include_usage: Some(false),
        auth_mode: None,
    },
    ProviderPresetSpec {
        id: ProviderPresetIdDto::Dashscope,
        name: "通义（DashScope）",
        protocol: ProtocolKindDto::OpenAiChatCompletions,
        base_url: "https://dashscope.aliyuncs.com/compatible-mode",
        api_path_prefix: DEFAULT_API_PATH_PREFIX,
        supports_model_listing: false,
        default_models: &["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"],
        system_role: Some(SystemRole::System),
        include_usage: Some(true),
        auth_mode: None,
    },
];

/// 解析后的统一连接参数（预设与自定义两种形态均收敛至本结构，ADR-0021 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConnection {
    pub preset: ProviderPresetIdDto,
    pub protocol: ProtocolKindDto,
    pub base_url: String,
    pub api_path_prefix: String,
    pub auth_mode: AuthMode,
    pub system_role: SystemRole,
    pub include_usage: bool,
    pub supports_model_listing: bool,
}

impl ResolvedConnection {
    /// 返回 `sync_provider_models` 密钥边界与并发冲突校验使用的连接四元组。
    #[must_use]
    pub fn identity_tuple(&self) -> (ProviderPresetIdDto, ProtocolKindDto, &str, &str) {
        (
            self.preset,
            self.protocol,
            self.base_url.as_str(),
            self.api_path_prefix.as_str(),
        )
    }

    /// 构造 Anthropic Messages 适配器配置（全仓唯一构造口）。
    #[must_use]
    pub fn to_anthropic_config(
        &self,
        provider_id: Option<&str>,
        credential_key: String,
    ) -> Option<AnthropicConfig> {
        if self.protocol != ProtocolKindDto::AnthropicMessages {
            return None;
        }
        let mut config = AnthropicConfig {
            base_url: self.base_url.clone(),
            credential_key,
            auth_mode: self.auth_mode,
            ..AnthropicConfig::default()
        };
        if let Some(id) = provider_id {
            config.provider_id = id.to_owned();
        }
        Some(config)
    }

    /// 构造 OpenAI Chat Completions 适配器配置（全仓唯一构造口；宿主不再设置 `max_tokens_param`）。
    #[must_use]
    pub fn to_openai_chat_config(
        &self,
        provider_id: Option<&str>,
        credential_key: String,
    ) -> Option<OpenAiChatConfig> {
        if self.protocol != ProtocolKindDto::OpenAiChatCompletions {
            return None;
        }
        let mut config = OpenAiChatConfig {
            base_url: self.base_url.clone(),
            api_path_prefix: self.api_path_prefix.clone(),
            credential_key,
            system_role: self.system_role,
            include_usage: self.include_usage,
            ..OpenAiChatConfig::default()
        };
        if let Some(id) = provider_id {
            config.provider_id = id.to_owned();
        }
        Some(config)
    }

    /// 构造 OpenAI Responses 适配器配置（全仓唯一构造口；固定无状态 `store: None`）。
    #[must_use]
    pub fn to_openai_responses_config(
        &self,
        provider_id: Option<&str>,
        credential_key: String,
    ) -> Option<OpenAiResponsesConfig> {
        if self.protocol != ProtocolKindDto::OpenAiResponses {
            return None;
        }
        let mut config = OpenAiResponsesConfig {
            base_url: self.base_url.clone(),
            credential_key,
            store: None,
            previous_response_id: None,
            ..OpenAiResponsesConfig::default()
        };
        if let Some(id) = provider_id {
            config.provider_id = id.to_owned();
        }
        Some(config)
    }
}

/// 按预设 ID 查找静态注册表条目；`ProviderPresetIdDto::Custom` 返回 `None`。
#[must_use]
pub fn find_provider_preset(id: ProviderPresetIdDto) -> Option<&'static ProviderPresetSpec> {
    PROVIDER_PRESETS.iter().find(|preset| preset.id == id)
}

/// 按注册表固定顺序返回下发给前端的 7 项服务商预设 DTO（不含 `custom`）。
#[must_use]
pub fn list_provider_preset_dtos() -> Vec<ProviderPresetDto> {
    PROVIDER_PRESETS
        .iter()
        .map(ProviderPresetSpec::to_dto)
        .collect()
}

/// 校验 `(preset, custom)` 互斥与字段合法性，并解析为 [`ResolvedConnection`] 及归一化后的可选 `CustomConnectionConfig`。
pub fn resolve_connection_spec(
    preset: ProviderPresetIdDto,
    custom: Option<&CustomConnectionConfig>,
) -> Result<(ResolvedConnection, Option<CustomConnectionConfig>), IpcError> {
    match preset {
        ProviderPresetIdDto::Custom => {
            let Some(raw_custom) = custom else {
                return Err(IpcError::invalid_input(
                    "preset 为 custom 时必须提供 custom 连接配置",
                ));
            };
            let normalized = validate_custom_connection(raw_custom)?;
            let system_role = if normalized.protocol == ProtocolKindDto::OpenAiChatCompletions {
                infer_openai_chat_system_role(&normalized.base_url)
            } else {
                SystemRole::System
            };
            let resolved = ResolvedConnection {
                preset: ProviderPresetIdDto::Custom,
                protocol: normalized.protocol,
                base_url: normalized.base_url.clone(),
                api_path_prefix: DEFAULT_API_PATH_PREFIX.to_owned(),
                auth_mode: normalized.auth_mode.unwrap_or(AuthModeDto::ApiKey).into(),
                system_role,
                include_usage: normalized.include_usage.unwrap_or(true),
                supports_model_listing: true,
            };
            Ok((resolved, Some(normalized)))
        }
        other => {
            if custom.is_some() {
                return Err(IpcError::invalid_input(
                    "使用内置服务商预设时不能传入 custom 连接配置",
                ));
            }
            let Some(spec) = find_provider_preset(other) else {
                return Err(IpcError::invalid_input("未知的服务商预设"));
            };
            Ok((spec.to_resolved_connection(), None))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::provider_config::{validate_base_url, validate_model, validate_profile_name};

    #[test]
    fn registry_order_fields_and_invariants_match_adr_0021() {
        assert_eq!(PROVIDER_PRESETS.len(), 7);

        let expected_ids = [
            ProviderPresetIdDto::Anthropic,
            ProviderPresetIdDto::Openai,
            ProviderPresetIdDto::Deepseek,
            ProviderPresetIdDto::Openrouter,
            ProviderPresetIdDto::Moonshot,
            ProviderPresetIdDto::Zhipu,
            ProviderPresetIdDto::Dashscope,
        ];
        let actual_ids: Vec<ProviderPresetIdDto> = PROVIDER_PRESETS.iter().map(|p| p.id).collect();
        assert_eq!(actual_ids, expected_ids);

        let mut seen = HashSet::new();
        for spec in PROVIDER_PRESETS {
            assert_ne!(
                spec.id,
                ProviderPresetIdDto::Custom,
                "注册表不得包含 custom"
            );
            assert!(seen.insert(spec.id), "预设 id 重复：{:?}", spec.id);

            let normalized_url = validate_base_url(spec.base_url).expect("预设 base_url 必须合法");
            assert_eq!(
                normalized_url, spec.base_url,
                "预设 {:?} 的 base_url 归一化后必须不变",
                spec.id
            );

            let normalized_name =
                validate_profile_name(spec.name).expect("预设展示名必须通过 validate_profile_name");
            assert_eq!(
                normalized_name, spec.name,
                "预设 {:?} 的展示名不应含首尾空白",
                spec.id
            );

            for model in spec.default_models {
                let normalized_model = validate_model(model).expect("默认模型必须合法");
                assert_eq!(normalized_model, *model);
            }

            assert_eq!(
                !spec.supports_model_listing,
                !spec.default_models.is_empty(),
                "预设 {:?} 必须满足 supports_model_listing == false 当且仅当 default_models 非空",
                spec.id
            );

            if spec.protocol != ProtocolKindDto::OpenAiChatCompletions {
                assert_eq!(
                    spec.api_path_prefix, DEFAULT_API_PATH_PREFIX,
                    "非 OpenAI Chat 预设 {:?} 路径前缀必须恒为 /v1",
                    spec.id
                );
            }
        }

        let dtos = list_provider_preset_dtos();
        assert_eq!(dtos.len(), 7);
        assert_eq!(
            dtos,
            vec![
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Anthropic,
                    name: "Anthropic".into(),
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: "https://api.anthropic.com".into(),
                    supports_model_listing: true,
                    default_models: vec![],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Openai,
                    name: "OpenAI".into(),
                    protocol: ProtocolKindDto::OpenAiResponses,
                    base_url: "https://api.openai.com".into(),
                    supports_model_listing: true,
                    default_models: vec![],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Deepseek,
                    name: "DeepSeek".into(),
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://api.deepseek.com".into(),
                    supports_model_listing: true,
                    default_models: vec![],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Openrouter,
                    name: "OpenRouter".into(),
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://openrouter.ai/api".into(),
                    supports_model_listing: true,
                    default_models: vec![],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Moonshot,
                    name: "Moonshot（Kimi）".into(),
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://api.moonshot.cn".into(),
                    supports_model_listing: true,
                    default_models: vec![],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Zhipu,
                    name: "智谱".into(),
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://open.bigmodel.cn/api/paas".into(),
                    supports_model_listing: false,
                    default_models: vec!["glm-5.4".into()],
                },
                ProviderPresetDto {
                    id: ProviderPresetIdDto::Dashscope,
                    name: "通义（DashScope）".into(),
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://dashscope.aliyuncs.com/compatible-mode".into(),
                    supports_model_listing: false,
                    default_models: vec![
                        "qwen4-max".into(),
                        "qwen3.7-plus".into(),
                        "qwen3.8-flash".into(),
                    ],
                },
            ]
        );
    }

    #[test]
    fn resolves_preset_connections_with_expected_prefixes_and_compat_flags() {
        let (anthropic, custom) =
            resolve_connection_spec(ProviderPresetIdDto::Anthropic, None).unwrap();
        assert!(custom.is_none());
        assert_eq!(anthropic.protocol, ProtocolKindDto::AnthropicMessages);
        assert_eq!(anthropic.base_url, "https://api.anthropic.com");
        assert_eq!(anthropic.api_path_prefix, "/v1");
        assert_eq!(anthropic.auth_mode, AuthMode::ApiKey);
        assert!(anthropic.supports_model_listing);

        let (openai, _) = resolve_connection_spec(ProviderPresetIdDto::Openai, None).unwrap();
        assert_eq!(openai.protocol, ProtocolKindDto::OpenAiResponses);
        assert_eq!(openai.base_url, "https://api.openai.com");
        assert_eq!(openai.api_path_prefix, "/v1");
        assert!(openai.supports_model_listing);

        let (deepseek, _) = resolve_connection_spec(ProviderPresetIdDto::Deepseek, None).unwrap();
        assert_eq!(deepseek.protocol, ProtocolKindDto::OpenAiChatCompletions);
        assert_eq!(deepseek.base_url, "https://api.deepseek.com");
        assert_eq!(deepseek.api_path_prefix, "");
        assert_eq!(deepseek.system_role, SystemRole::System);
        assert!(deepseek.include_usage);
        assert!(deepseek.supports_model_listing);

        let (openrouter, _) =
            resolve_connection_spec(ProviderPresetIdDto::Openrouter, None).unwrap();
        assert_eq!(openrouter.base_url, "https://openrouter.ai/api");
        assert_eq!(openrouter.api_path_prefix, "/v1");
        assert_eq!(openrouter.system_role, SystemRole::System);
        assert!(!openrouter.include_usage);
        assert!(openrouter.supports_model_listing);

        let (moonshot, _) = resolve_connection_spec(ProviderPresetIdDto::Moonshot, None).unwrap();
        assert_eq!(moonshot.base_url, "https://api.moonshot.cn");
        assert_eq!(moonshot.api_path_prefix, "/v1");
        assert_eq!(moonshot.system_role, SystemRole::System);
        assert!(moonshot.include_usage);
        assert!(moonshot.supports_model_listing);

        let (zhipu, _) = resolve_connection_spec(ProviderPresetIdDto::Zhipu, None).unwrap();
        assert_eq!(zhipu.base_url, "https://open.bigmodel.cn/api/paas");
        assert_eq!(zhipu.api_path_prefix, "/v4");
        assert_eq!(zhipu.system_role, SystemRole::System);
        assert!(!zhipu.include_usage);
        assert!(!zhipu.supports_model_listing);

        let (dashscope, _) = resolve_connection_spec(ProviderPresetIdDto::Dashscope, None).unwrap();
        assert_eq!(
            dashscope.base_url,
            "https://dashscope.aliyuncs.com/compatible-mode"
        );
        assert_eq!(dashscope.api_path_prefix, "/v1");
        assert_eq!(dashscope.system_role, SystemRole::System);
        assert!(dashscope.include_usage);
        assert!(!dashscope.supports_model_listing);

        assert!(find_provider_preset(ProviderPresetIdDto::Custom).is_none());
    }
}
