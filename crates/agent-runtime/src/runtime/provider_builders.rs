//! 协议适配器配置唯一构造器（ADR-0021 第 3、4 节，ADR-0029 第 1 节）。
//!
//! 将无网络依赖的 `runtime_config::ResolvedConnection` 映射为三协议适配器配置，
//! 完成 `AuthModeDto -> provider_anthropic::AuthMode` 与
//! `OpenAiChatSystemRole -> provider_openai_chat::SystemRole` 转换；
//! 全仓 `runtime/` 中严禁直接构造 `*Config { ... }` 字面量（由 `src-tauri/tests/layering.rs` 守卫）。

use provider_anthropic::AnthropicConfig;
use provider_openai_chat::OpenAiChatConfig;
use provider_openai_responses::OpenAiResponsesConfig;
use runtime_config::ResolvedConnection;
use runtime_dto::ProtocolKindDto;

use crate::dto_convert::{auth_mode_from_dto, system_role_from_config};

/// 构造 Anthropic Messages 适配器配置（全仓唯一构造口）。
#[must_use]
pub fn to_anthropic_config(
    resolved: &ResolvedConnection,
    provider_id: Option<&str>,
    credential_key: String,
) -> Option<AnthropicConfig> {
    if resolved.protocol != ProtocolKindDto::AnthropicMessages {
        return None;
    }
    let mut config = AnthropicConfig {
        base_url: resolved.base_url.clone(),
        credential_key,
        auth_mode: auth_mode_from_dto(resolved.auth_mode),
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
    resolved: &ResolvedConnection,
    provider_id: Option<&str>,
    credential_key: String,
) -> Option<OpenAiChatConfig> {
    if resolved.protocol != ProtocolKindDto::OpenAiChatCompletions {
        return None;
    }
    let mut config = OpenAiChatConfig {
        base_url: resolved.base_url.clone(),
        api_path_prefix: resolved.api_path_prefix.clone(),
        credential_key,
        system_role: system_role_from_config(resolved.system_role),
        include_usage: resolved.include_usage,
        supports_prompt_cache_params: resolved.supports_openai_cache_params,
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
    resolved: &ResolvedConnection,
    provider_id: Option<&str>,
    credential_key: String,
) -> Option<OpenAiResponsesConfig> {
    if resolved.protocol != ProtocolKindDto::OpenAiResponses {
        return None;
    }
    let mut config = OpenAiResponsesConfig {
        base_url: resolved.base_url.clone(),
        credential_key,
        store: None,
        previous_response_id: None,
        supports_prompt_cache_retention: resolved.supports_openai_cache_params,
        ..OpenAiResponsesConfig::default()
    };
    if let Some(id) = provider_id {
        config.provider_id = id.to_owned();
    }
    Some(config)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use provider_anthropic::AuthMode;
    use provider_openai_chat::{MaxTokensParam, SystemRole};
    use runtime_config::{CustomConnectionConfig, ProviderProfileConfig};
    use runtime_dto::{AuthModeDto, ProtocolKindDto, ProviderPresetIdDto};

    use super::{to_anthropic_config, to_openai_chat_config, to_openai_responses_config};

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
            model_overrides: BTreeMap::new(),
        };
        let ds_resolved = deepseek.resolve().expect("应解析 DeepSeek 连接");
        let ds_cfg =
            to_openai_chat_config(&ds_resolved, Some(&deepseek.id), deepseek.credential_key())
                .expect("应构造 OpenAI Chat 配置");
        assert_eq!(ds_cfg.provider_id, "ds-1");
        assert_eq!(ds_cfg.credential_key, deepseek.credential_key());
        assert_eq!(ds_cfg.base_url, "https://api.deepseek.com");
        assert_eq!(ds_cfg.api_path_prefix, "");
        assert_eq!(ds_cfg.system_role, SystemRole::System);
        assert!(ds_cfg.include_usage);
        assert!(!ds_cfg.supports_prompt_cache_params);
        assert_eq!(ds_cfg.max_tokens_param, MaxTokensParam::default());
        assert!(
            to_anthropic_config(&ds_resolved, Some(&deepseek.id), deepseek.credential_key())
                .is_none()
        );
        assert!(
            to_openai_responses_config(&ds_resolved, Some(&deepseek.id), deepseek.credential_key())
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
            model_overrides: BTreeMap::new(),
        };
        let zp_cfg = to_openai_chat_config(
            &zhipu.resolve().unwrap(),
            Some(&zhipu.id),
            zhipu.credential_key(),
        )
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
            model_overrides: BTreeMap::new(),
        };
        let oa_cfg = to_openai_responses_config(
            &openai_preset.resolve().unwrap(),
            Some(&openai_preset.id),
            openai_preset.credential_key(),
        )
        .expect("应构造 Responses 配置");
        assert_eq!(oa_cfg.provider_id, "oa-1");
        assert_eq!(oa_cfg.base_url, "https://api.openai.com");
        assert_eq!(oa_cfg.store, None);
        assert!(oa_cfg.supports_prompt_cache_retention);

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
            model_overrides: BTreeMap::new(),
        };
        let custom_oa_cfg = to_openai_chat_config(
            &custom_openai.resolve().unwrap(),
            Some(&custom_openai.id),
            custom_openai.credential_key(),
        )
        .unwrap();
        assert_eq!(custom_oa_cfg.api_path_prefix, "/v1");
        assert_eq!(custom_oa_cfg.system_role, SystemRole::Developer);
        assert!(custom_oa_cfg.supports_prompt_cache_params);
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
            model_overrides: BTreeMap::new(),
        };
        assert_eq!(
            to_anthropic_config(
                &custom_ant_default.resolve().unwrap(),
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
            to_anthropic_config(
                &custom_ant_bearer.resolve().unwrap(),
                Some(&custom_ant_bearer.id),
                custom_ant_bearer.credential_key(),
            )
            .unwrap()
            .auth_mode,
            AuthMode::Bearer
        );
    }
}
