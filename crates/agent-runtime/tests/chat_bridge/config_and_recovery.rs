use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_core::SecretString;
use agent_runtime::{
    AuthModeDto, ChatRuntime, CustomConnectionDto, IpcErrorCode, PlatformDto, ProtocolKindDto,
    ProviderPresetIdDto, ProviderStoreConfig, SendMessageInput, profile_credential_key,
};
use serde_json::json;

use crate::common::http_mock::capture_channel;
use crate::common::{MockCredDriver, MockCredError, TestCredentialStore, no_proxy_client};

use super::support::{
    TEST_CUSTOM_PROFILE_ID, TEST_MODEL, anthropic_profile_input, make_runtime, temp_dir,
};

#[tokio::test]
async fn first_run_status_returns_platform_defaults_and_unconfigured_key() {
    let tmp = temp_dir("first-run");
    let (runtime, driver) = make_runtime(&tmp);

    let status = runtime.get_runtime_status().await;
    assert_eq!(status.platform, PlatformDto::current());
    assert_eq!(status.active_profile_id, None);
    assert_eq!(status.active_model, None);
    assert!(status.profiles.is_empty());
    assert_eq!(status.max_steps, None);
    assert_eq!(status.provider_presets.len(), 7);
    assert_eq!(
        status.provider_presets[0].id,
        ProviderPresetIdDto::Anthropic
    );
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);
    assert!(!tmp.providers_path().exists());

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "未配置任何服务商时发送".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect_err("未配置服务商时发送应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);

    let json_text = serde_json::to_string(&status).unwrap();
    assert!(!json_text.contains("apiKey\""));
    assert!(!json_text.contains("secret"));
}

#[tokio::test]
async fn save_provider_profile_persists_atomically_without_secrets_and_supports_retain_and_clear() {
    let tmp = temp_dir("config-persist");
    let (runtime, driver) = make_runtime(&tmp);

    let input = anthropic_profile_input(
        "claude-opus-4-1",
        "https://gateway.example.com/anthropic/",
        AuthModeDto::Bearer,
        Some(SecretString::new("sk-ant-secret-1")),
        false,
    );
    let debug_text = format!("{input:?}");
    assert!(!debug_text.contains("sk-ant-secret-1"));
    assert!(debug_text.contains("[REDACTED]"));

    let saved = runtime.save_provider_profile(input).await.unwrap();
    assert_eq!(
        saved.active_profile_id.as_deref(),
        Some(TEST_CUSTOM_PROFILE_ID)
    );
    assert_eq!(saved.active_model.as_deref(), Some("claude-opus-4-1"));
    let saved_mock = saved
        .profiles
        .iter()
        .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
        .expect("应包含已保存的自定义配置");
    assert_eq!(saved_mock.preset, ProviderPresetIdDto::Custom);
    assert_eq!(saved_mock.base_url, "https://gateway.example.com/anthropic");
    assert_eq!(
        saved_mock.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert!(saved_mock.api_key_configured);

    let disk_text = std::fs::read_to_string(tmp.providers_path()).expect("应写入 providers.json");
    assert!(!disk_text.contains("sk-ant-secret-1"));
    assert!(!disk_text.contains("apiKey"));
    assert!(!disk_text.contains("maxSteps"));
    let parsed_disk: ProviderStoreConfig = serde_json::from_str(&disk_text).unwrap();
    assert_eq!(parsed_disk.active_model.as_deref(), Some("claude-opus-4-1"));
    let parent_files: Vec<String> = std::fs::read_dir(tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(parent_files, vec!["providers.json"]);

    let reloaded = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-bridge-test",
            driver.clone(),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let reloaded_status = reloaded.get_runtime_status().await;
    assert_eq!(
        reloaded_status.active_model.as_deref(),
        Some("claude-opus-4-1")
    );
    let reloaded_mock = reloaded_status
        .profiles
        .iter()
        .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
        .unwrap();
    assert_eq!(
        reloaded_mock.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert!(reloaded_mock.api_key_configured);

    // 仅改 model 且省略 apiKey 时保留既有密钥
    let updated = runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://gateway.example.com/anthropic",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    assert_eq!(updated.active_model.as_deref(), Some("claude-sonnet-4-5"));
    assert!(
        updated
            .profiles
            .iter()
            .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
            .unwrap()
            .api_key_configured
    );
    let cred_key = profile_credential_key(TEST_CUSTOM_PROFILE_ID);
    assert_eq!(
        driver
            .get_password("zach-agent-bridge-test", &cred_key)
            .unwrap(),
        "sk-ant-secret-1"
    );

    // 传入 clearApiKey: true 后密钥删除且 apiKeyConfigured == false
    let cleared = runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://gateway.example.com/anthropic",
            AuthModeDto::ApiKey,
            None,
            true,
        ))
        .await
        .unwrap();
    assert!(
        !cleared
            .profiles
            .iter()
            .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
            .unwrap()
            .api_key_configured
    );
    assert!(matches!(
        driver.get_password("zach-agent-bridge-test", &cred_key),
        Err(MockCredError::NoEntry)
    ));
}

#[tokio::test]
async fn save_provider_profile_rejects_invalid_inputs_without_side_effects() {
    let tmp = temp_dir("config-invalid");
    let (runtime, driver) = make_runtime(&tmp);

    runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-baseline-1")),
            false,
        ))
        .await
        .unwrap();
    let baseline_disk = std::fs::read_to_string(tmp.providers_path()).unwrap();
    let calls_before = driver.calls.load(Ordering::SeqCst);

    let invalid_cases = vec![
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("")),
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("   \t\n ")),
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-new-2")),
            true,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "file:///etc/passwd",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "ftp://api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https:///v1",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "http://",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://user:pass@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://user@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://:pass@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "   ",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
    ];

    for bad in invalid_cases {
        let err = runtime
            .save_provider_profile(bad)
            .await
            .expect_err("非法配置必须被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput, "错误详情：{err:?}");
        assert!(!err.retryable);
    }

    assert_eq!(driver.calls.load(Ordering::SeqCst), calls_before);
    assert_eq!(
        std::fs::read_to_string(tmp.providers_path()).unwrap(),
        baseline_disk
    );
    assert_eq!(
        driver
            .get_password(
                "zach-agent-bridge-test",
                &profile_credential_key(TEST_CUSTOM_PROFILE_ID)
            )
            .unwrap(),
        "sk-ant-baseline-1"
    );
}

#[tokio::test]
async fn corrupt_providers_json_falls_back_to_defaults_and_subsequent_save_recovers() {
    let tmp = temp_dir("corrupt-config");
    let providers_path = tmp.providers_path();
    std::fs::create_dir_all(providers_path.parent().unwrap()).unwrap();

    std::fs::write(&providers_path, "{ not valid json").unwrap();
    let (runtime, driver) = make_runtime(&tmp);
    let status = runtime.get_runtime_status().await;
    assert_eq!(status.active_profile_id, None);
    assert_eq!(status.active_model, None);
    assert!(status.profiles.is_empty());
    assert_eq!(status.max_steps, None);
    assert_eq!(status.provider_presets.len(), 7);
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);

    for invalid_json in [
        json!({
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "baseUrl": "file:///etc/passwd",
            "authMode": "api_key"
        }),
        json!({
            "activeProfileId": "missing-id",
            "activeModel": "claude-sonnet-4-5",
            "profiles": []
        }),
        json!({
            "activeProfileId": "p1",
            "activeModel": "claude-sonnet-4-5",
            "profiles": [{
                "id": "p1",
                "name": "P1",
                "protocol": "anthropic_messages",
                "baseUrl": "https://user:pass@api.example.com",
                "anthropic": { "authMode": "api_key" },
                "syncedModels": [],
                "customModels": ["claude-sonnet-4-5"]
            }]
        }),
    ] {
        std::fs::write(&providers_path, invalid_json.to_string()).unwrap();
        let (reloaded, reloaded_driver) = make_runtime(&tmp);
        let reloaded_status = reloaded.get_runtime_status().await;
        assert_eq!(reloaded_status.active_profile_id, None);
        assert_eq!(reloaded_status.active_model, None);
        assert!(reloaded_status.profiles.is_empty());
        assert_eq!(reloaded_driver.calls.load(Ordering::SeqCst), 0);
    }

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    let recovered: ProviderStoreConfig =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        recovered.active_profile_id.as_deref(),
        Some(TEST_CUSTOM_PROFILE_ID)
    );
    assert_eq!(recovered.active_model.as_deref(), Some(TEST_MODEL));
    assert_eq!(recovered.profiles.len(), 1);
}
