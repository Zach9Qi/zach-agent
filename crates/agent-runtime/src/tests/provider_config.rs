#![cfg(test)]
#![allow(clippy::too_many_lines)]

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
        model_overrides: BTreeMap::new(),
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
        model_overrides: BTreeMap::new(),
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
        validate_max_output_tokens_for_protocol(ProtocolKindDto::OpenAiChatCompletions, Some(1024))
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
        model_overrides: BTreeMap::new(),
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
        model_overrides: BTreeMap::new(),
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
        model_overrides: BTreeMap::new(),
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
        model_overrides: BTreeMap::new(),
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
        model_overrides: BTreeMap::new(),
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
    let dir = std::env::temp_dir().join(format!("zach-agent-config-unit-{}", std::process::id()));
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
        model_overrides: BTreeMap::new(),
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
                model_overrides: BTreeMap::new(),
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
                model_overrides: BTreeMap::new(),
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
    assert!(!preset_obj.contains_key("modelOverrides"));
    assert_eq!(load_provider_store_or_default(&path), multi);

    let names: Vec<String> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["providers.json"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sanitizes_out_of_range_anthropic_max_output_tokens_without_fallback() {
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
              "customModels": ["claude-opus-4-7"]
            },
            {
              "id": "p2",
              "name": "OpenAI 保留",
              "preset": "openai",
              "syncedModels": ["gpt-5"],
              "customModels": []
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
        model_overrides: BTreeMap::new(),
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
    let converged_unlimited = converge_model_refs(std::slice::from_ref(&profile), &raw_refs, None);
    assert_eq!(converged_unlimited.len(), 25);
    assert_eq!(converged_unlimited[0].model, "m-01");
    assert_eq!(converged_unlimited[1].model, "m-02");

    let converged_capped = converge_model_refs(&[profile], &raw_refs, Some(MAX_RECENT_MODELS));
    assert_eq!(converged_capped.len(), MAX_RECENT_MODELS);
    assert_eq!(MAX_RECENT_MODELS, 10);
    assert_eq!(converged_capped[0].model, "m-01");
    assert_eq!(converged_capped[MAX_RECENT_MODELS - 1].model, "m-10");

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
    assert_eq!(loaded.recent_models[MAX_RECENT_MODELS - 1].model, "m-09");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validates_and_roundtrips_model_overrides() {
    use crate::model_overrides::{
        FlatModelPricingConfig, MAX_MODEL_MAX_OUTPUT_TOKENS, MIN_MODEL_MAX_OUTPUT_TOKENS,
        ModelOverrideConfig, validate_model_overrides,
    };

    let dir = std::env::temp_dir().join(format!(
        "zach-agent-config-model-overrides-{}",
        std::process::id()
    ));
    let path = dir.join("providers.json");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. 合法边界值、展示名与单价归一化读写往返，空覆写条目自动剔除，空 map 序列化省略。
    let valid_overrides = BTreeMap::from([
        (
            "  custom-min  ".into(),
            ModelOverrideConfig {
                context_window: Some(MIN_MODEL_CONTEXT_WINDOW),
                max_output_tokens: Some(MIN_MODEL_MAX_OUTPUT_TOKENS),
                ..ModelOverrideConfig::default()
            },
        ),
        (
            "custom-max".into(),
            ModelOverrideConfig {
                display_name: Some("  企业定制版  ".into()),
                context_window: Some(MAX_MODEL_CONTEXT_WINDOW),
                max_output_tokens: Some(MAX_MODEL_MAX_OUTPUT_TOKENS),
                pricing: Some(FlatModelPricingConfig {
                    input_per_million: 2.5,
                    output_per_million: 10.0,
                    cache_read_per_million: Some(0.25),
                    cache_write_per_million: Some(3.125),
                }),
            },
        ),
        (
            "custom-llm".into(),
            ModelOverrideConfig {
                context_window: Some(131_072),
                ..ModelOverrideConfig::default()
            },
        ),
        ("empty-entry".into(), ModelOverrideConfig::default()),
    ]);
    let normalized = validate_model_overrides(&valid_overrides).unwrap();
    assert_eq!(
        normalized,
        BTreeMap::from([
            (
                "custom-min".into(),
                ModelOverrideConfig {
                    context_window: Some(1_024),
                    max_output_tokens: Some(1),
                    ..ModelOverrideConfig::default()
                }
            ),
            (
                "custom-max".into(),
                ModelOverrideConfig {
                    display_name: Some("企业定制版".into()),
                    context_window: Some(10_000_000),
                    max_output_tokens: Some(2_000_000),
                    pricing: Some(FlatModelPricingConfig {
                        input_per_million: 2.5,
                        output_per_million: 10.0,
                        cache_read_per_million: Some(0.25),
                        cache_write_per_million: Some(3.125),
                    }),
                }
            ),
            (
                "custom-llm".into(),
                ModelOverrideConfig {
                    context_window: Some(131_072),
                    ..ModelOverrideConfig::default()
                }
            ),
        ])
    );

    let store = ProviderStoreConfig {
        active_profile_id: Some("p-win".into()),
        active_model: Some("custom-llm".into()),
        profiles: vec![
            ProviderProfileConfig {
                id: "p-win".into(),
                name: "带覆写".into(),
                preset: ProviderPresetIdDto::Openai,
                custom: None,
                max_output_tokens: None,
                synced_models: vec!["custom-llm".into()],
                custom_models: vec![],
                model_overrides: valid_overrides,
            },
            ProviderProfileConfig {
                id: "p-empty".into(),
                name: "无覆写".into(),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                max_output_tokens: None,
                synced_models: vec![],
                custom_models: vec![],
                model_overrides: BTreeMap::new(),
            },
        ],
        ..Default::default()
    };
    save_provider_store_atomic(&path, &store).unwrap();
    let disk_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        disk_val["profiles"][0]["modelOverrides"]["custom-llm"],
        serde_json::json!({ "contextWindow": 131_072 })
    );
    assert!(
        disk_val["profiles"][0]["modelOverrides"]
            .as_object()
            .unwrap()
            .get("empty-entry")
            .is_none(),
        "空覆写条目不应落盘"
    );
    assert!(
        disk_val["profiles"][1]
            .as_object()
            .unwrap()
            .get("modelOverrides")
            .is_none(),
        "空 modelOverrides 序列化必须省略"
    );

    let loaded = load_provider_store_or_default(&path);
    assert_eq!(loaded.profiles[0].model_overrides, normalized);
    assert!(loaded.profiles[1].model_overrides.is_empty());

    // 2. 越界窗口、越界输出上限、负价/NaN/空白展示名一律拒绝写盘且不覆盖既有文件。
    for bad_override in [
        ModelOverrideConfig {
            context_window: Some(1_023),
            ..ModelOverrideConfig::default()
        },
        ModelOverrideConfig {
            context_window: Some(10_000_001),
            ..ModelOverrideConfig::default()
        },
        ModelOverrideConfig {
            max_output_tokens: Some(0),
            ..ModelOverrideConfig::default()
        },
        ModelOverrideConfig {
            display_name: Some("   ".into()),
            ..ModelOverrideConfig::default()
        },
        ModelOverrideConfig {
            pricing: Some(FlatModelPricingConfig {
                input_per_million: -1.0,
                output_per_million: 1.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
            ..ModelOverrideConfig::default()
        },
        ModelOverrideConfig {
            pricing: Some(FlatModelPricingConfig {
                input_per_million: f64::NAN,
                output_per_million: 1.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
            ..ModelOverrideConfig::default()
        },
    ] {
        let mut bad_store = store.clone();
        bad_store.profiles[0].model_overrides =
            BTreeMap::from([("custom-llm".into(), bad_override)]);
        let err = save_provider_store_atomic(&path, &bad_store).expect_err("非法覆写必须拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    // 3. 非法模型键与归一化重复键冲突一律拒绝。
    let overlong_model = "m".repeat(MAX_MODEL_ID_CHARS + 1);
    for bad_key in ["", "   ", "bad\nmodel", overlong_model.as_str()] {
        let bad_map = BTreeMap::from([(
            bad_key.to_owned(),
            ModelOverrideConfig {
                context_window: Some(32_768),
                ..ModelOverrideConfig::default()
            },
        )]);
        assert_eq!(
            validate_model_overrides(&bad_map).unwrap_err().code,
            IpcErrorCode::InvalidInput,
            "非法模型键 {bad_key:?} 必须拒绝"
        );
    }
    let dup_after_norm = BTreeMap::from([
        (
            "gpt-5".into(),
            ModelOverrideConfig {
                context_window: Some(128_000),
                ..ModelOverrideConfig::default()
            },
        ),
        (
            "  gpt-5  ".into(),
            ModelOverrideConfig {
                context_window: Some(200_000),
                ..ModelOverrideConfig::default()
            },
        ),
    ]);
    assert_eq!(
        validate_model_overrides(&dup_after_norm).unwrap_err().code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        load_provider_store_or_default(&path).profiles[0].model_overrides,
        normalized
    );

    // 4. 磁盘含越界值、非法键、负单价或旧 modelContextWindows 字段时加载回退默认。
    for bad_json in [
        r#"{"activeProfileId":null,"activeModel":null,"profiles":[{"id":"p1","name":"P1","preset":"openai","syncedModels":[],"customModels":[],"modelOverrides":{"m":{"contextWindow":1023}}}]}"#,
        r#"{"activeProfileId":null,"activeModel":null,"profiles":[{"id":"p1","name":"P1","preset":"openai","syncedModels":[],"customModels":[],"modelOverrides":{"m":{"pricing":{"inputPerMillion":-1,"outputPerMillion":1}}}}]}"#,
        r#"{"activeProfileId":null,"activeModel":null,"profiles":[{"id":"p1","name":"P1","preset":"openai","syncedModels":[],"customModels":[],"modelOverrides":{"   ":{"contextWindow":8192}}}]}"#,
        r#"{"activeProfileId":null,"activeModel":null,"profiles":[{"id":"p1","name":"P1","preset":"openai","syncedModels":[],"customModels":[],"modelContextWindows":{"m":8192}}]}"#,
    ] {
        fs::write(&path, bad_json).unwrap();
        assert_eq!(
            load_provider_store_or_default(&path),
            ProviderStoreConfig::default(),
            "磁盘含非法或旧字段配置应回退默认：{bad_json}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
