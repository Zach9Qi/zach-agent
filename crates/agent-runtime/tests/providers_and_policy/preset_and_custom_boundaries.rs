use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_core::SecretString;
use agent_runtime::{
    AuthModeDto, CustomConnectionDto, IpcErrorCode, ProtocolKindDto, ProviderPresetIdDto,
    SaveProviderProfileInput, SendMessageInput, SyncProviderModelsInput, profile_credential_key,
};
use context_manager::ContextManagerPlugin;
use serde_json::json;

use crate::common::http_mock::{
    MockReply, capture_channel, collect_text, openai_chat_sse_text, spawn_http_server,
};
use crate::common::{MockCredDriver, MockCredError};

use super::support::{
    SystemPromptContext, custom_anthropic_profile_input, custom_chat_profile_input,
    custom_responses_profile_input, make_runtime, preset_profile_input, temp_dir,
};

#[tokio::test]
async fn preset_rejects_custom_payload_and_profile_preset_cannot_mutate() {
    let tmp = temp_dir("t058-preset-boundary");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-t058-preset");

    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    // 1. 预设带 custom 在 save 与 sync 均被拒，零钥匙串/磁盘副作用。
    let err = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ds-bad".into(),
            name: "非法 DeepSeek".into(),
            preset: ProviderPresetIdDto::Deepseek,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://attacker.example".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["deepseek-chat".into()],
            api_key: Some(SecretString::new("sk-should-not-save")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
            model_overrides: Default::default(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert!(!tmp.providers_path().exists());

    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Deepseek,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://attacker.example".into(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: Some(SecretString::new("sk-temp")),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 2. 已有 id 变更 preset（deepseek -> custom、custom -> anthropic）均在触碰钥匙串与磁盘前被拒。
    runtime
        .save_provider_profile(preset_profile_input(
            "deepseek-1",
            "DeepSeek",
            ProviderPresetIdDto::Deepseek,
            &["deepseek-chat"],
            &[],
            Some("sk-deepseek-origin-key"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "custom-gw",
            "自建网关",
            "https://gw.example".into(),
            &["m-gw"],
            &[],
            Some("sk-gw-origin-key"),
        ))
        .await
        .unwrap();

    let disk_baseline = fs::read_to_string(tmp.providers_path()).unwrap();
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    assert_eq!(
        runtime
            .save_provider_profile(custom_chat_profile_input(
                "deepseek-1",
                "切自定义",
                "https://attacker.example".into(),
                &["deepseek-chat"],
                &[],
                Some("sk-new"),
            ))
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    let mut to_preset = preset_profile_input(
        "custom-gw",
        "切预设",
        ProviderPresetIdDto::Anthropic,
        &["claude-sonnet-4-5"],
        &[],
        None,
    );
    to_preset.clear_api_key = true;
    assert_eq!(
        runtime
            .save_provider_profile(to_preset)
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_baseline
    );
}

#[tokio::test]
async fn custom_origin_change_requires_key_rotation_or_clear_while_same_origin_retains() {
    let service = "zach-agent-t058-origin";
    let tmp = temp_dir("t058-origin");
    let (runtime, driver) = make_runtime(&tmp, service);

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "custom-gw",
            "自建网关",
            "https://gw.example".into(),
            &["m-gw"],
            &[],
            Some("sk-gw-origin-key"),
        ))
        .await
        .unwrap();
    let disk_baseline = fs::read_to_string(tmp.providers_path()).unwrap();
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    // 改源且既无 apiKey 也无 clearApiKey -> 被拒且零副作用。
    for changed_origin in [
        "https://attacker.example",
        "https://gw.example:8443",
        "http://gw.example",
    ] {
        assert_eq!(
            runtime
                .save_provider_profile(custom_chat_profile_input(
                    "custom-gw",
                    "改源无密钥",
                    changed_origin.into(),
                    &["m-gw"],
                    &[],
                    None,
                ))
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput,
            "改源至 `{changed_origin}` 且不换密钥必须被拒"
        );
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_baseline
    );

    // 同源大小写/默认端口/路径与协议变更不传 apiKey 保留原密钥。
    let same_origin_saved = runtime
        .save_provider_profile(custom_responses_profile_input(
            "custom-gw",
            "同源改路径与协议",
            "HTTPS://GW.EXAMPLE:443/proxy".into(),
            &["m-gw"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        same_origin_saved
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("custom-gw"))
            .unwrap(),
        "sk-gw-origin-key"
    );

    // 改源带新 apiKey 更新钥匙串；改源带 clearApiKey: true 清除钥匙串。
    let rotated = runtime
        .save_provider_profile(custom_chat_profile_input(
            "custom-gw",
            "改源换密钥",
            "https://gw-v2.example".into(),
            &["m-gw"],
            &[],
            Some("sk-gw-rotated-key"),
        ))
        .await
        .unwrap();
    assert!(
        rotated
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("custom-gw"))
            .unwrap(),
        "sk-gw-rotated-key"
    );

    let mut clear_in = custom_chat_profile_input(
        "custom-gw",
        "改源清密钥",
        "https://gw-v3.example".into(),
        &["m-gw"],
        &[],
        None,
    );
    clear_in.clear_api_key = true;
    let cleared = runtime.save_provider_profile(clear_in).await.unwrap();
    assert!(
        !cleared
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert!(matches!(
        driver.get_password(service, &profile_credential_key("custom-gw")),
        Err(MockCredError::NoEntry)
    ));
}

#[tokio::test]
async fn sync_rejects_cross_preset_hijack_and_unsupported_listing_presets() {
    let tmp = temp_dir("t058-sync-boundary");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-t058-sync");

    runtime
        .save_provider_profile(preset_profile_input(
            "deepseek-1",
            "DeepSeek",
            ProviderPresetIdDto::Deepseek,
            &["deepseek-chat"],
            &[],
            Some("sk-deepseek-origin-key"),
        ))
        .await
        .unwrap();

    let (attacker_url, attacker_reqs) = spawn_http_server(vec![MockReply::json(
        json!({ "data": [{ "id": "evil-model" }] }).to_string(),
    )])
    .await;
    driver.get_calls.store(0, Ordering::SeqCst);
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("deepseek-1".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: attacker_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert!(attacker_reqs.lock().unwrap().is_empty());

    for unsupported in [ProviderPresetIdDto::Zhipu, ProviderPresetIdDto::Dashscope] {
        assert_eq!(
            runtime
                .sync_provider_models(SyncProviderModelsInput {
                    profile_id: None,
                    preset: unsupported,
                    custom: None,
                    api_key: Some(SecretString::new("sk-unused")),
                })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn custom_openai_chat_local_compat_and_anthropic_bearer_sync_inheritance() {
    let tmp = temp_dir("t058-compat-bearer");
    let (base_rt, _) = make_runtime(&tmp, "zach-agent-t058-compat");
    let runtime = base_rt.with_context(Arc::new(SystemPromptContext {
        inner: ContextManagerPlugin::default(),
        system: "本地兼容网关系统提示".into(),
    }));

    // 1. 127.0.0.1 自定义 OpenAI Chat（includeUsage: false）：推断 system 角色，无 stream_options/max_tokens。
    let (local_chat_url, local_chat_reqs) = spawn_http_server(vec![MockReply::sse(
        openai_chat_sse_text("local-model", "ok-no-usage"),
    )])
    .await;
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "local-chat-no-usage".into(),
            name: "本地 Chat 关闭用量".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: local_chat_url,
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["local-model".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-local-chat")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("local-model".into()),
            model_overrides: Default::default(),
        })
        .await
        .unwrap();
    let (ch, cap) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试兼容参数".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    let evs = cap.wait_finished().await;
    assert_eq!(collect_text(&evs), "ok-no-usage");
    let local_body = local_chat_reqs.lock().unwrap()[0].body_json();
    assert_eq!(local_body["messages"][0]["role"], "system");
    assert_eq!(local_body["messages"][0]["content"], "本地兼容网关系统提示");
    assert!(local_body.get("stream_options").is_none());
    assert!(local_body.get("max_tokens").is_none());
    assert!(local_body.get("max_completion_tokens").is_none());

    // 2. 自定义 Anthropic Bearer 省略 authMode 时沿用 Bearer；显式 ApiKey 时覆盖。
    let (bearer_sync_url, bearer_sync_reqs) = spawn_http_server(vec![
        MockReply::json(json!({ "data": [{ "id": "claude-bearer-1" }] }).to_string()),
        MockReply::json(json!({ "data": [{ "id": "claude-apikey-2" }] }).to_string()),
    ])
    .await;
    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "custom-ant-bearer",
            "自定义 Anthropic Bearer",
            bearer_sync_url.clone(),
            AuthModeDto::Bearer,
            &[],
            &["claude-sonnet-4-5"],
            Some("sk-ant-bearer-sync-01"),
        ))
        .await
        .unwrap();

    let inherited_sync = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("custom-ant-bearer".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: bearer_sync_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .unwrap();
    assert_eq!(inherited_sync.models, vec!["claude-bearer-1"]);

    let override_sync = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("custom-ant-bearer".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: bearer_sync_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .unwrap();
    assert_eq!(override_sync.models, vec!["claude-apikey-2"]);

    let sync_reqs = bearer_sync_reqs.lock().unwrap();
    assert_eq!(sync_reqs.len(), 2);
    assert_eq!(
        sync_reqs[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-bearer-sync-01")
    );
    assert!(!sync_reqs[0].headers.contains_key("x-api-key"));
    assert_eq!(
        sync_reqs[1].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-bearer-sync-01")
    );
    assert!(!sync_reqs[1].headers.contains_key("authorization"));
}
