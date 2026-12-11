use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_runtime::{
    AuthModeDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, ChatRuntime, IpcErrorCode,
    ProviderPresetIdDto, SaveSecurityPolicyInput, SetMaxStepsInput, profile_credential_key,
};
use serde_json::{Value, json};

use crate::common::{
    FaultDriver, MemoryDriver, MockCredDriver, MockCredError, TestCredentialStore, no_proxy_client,
};

use super::support::{
    custom_anthropic_profile_input, make_runtime, preset_profile_input, temp_dir,
};

#[tokio::test]
async fn empty_dir_and_legacy_connection_json_are_ignored_and_settings_isolated() {
    // 1. 空目录启动：默认无任何服务商配置、maxSteps == null，且三个文件都不被创建。
    let empty_tmp = temp_dir("t057-empty");
    let (empty_runtime, _) = make_runtime(&empty_tmp, "zach-agent-t057-empty");
    let empty_status = empty_runtime.get_runtime_status().await;
    assert_eq!(empty_status.active_profile_id, None);
    assert_eq!(empty_status.active_model, None);
    assert!(empty_status.profiles.is_empty());
    assert_eq!(empty_status.provider_presets.len(), 7);
    assert_eq!(empty_status.max_steps, None);
    assert!(!empty_tmp.providers_path().exists());
    assert!(!empty_tmp.settings_path().exists());
    assert!(!empty_tmp.policy_path().exists());

    // 2. 只有旧 connection.json：忽略它且内容与修改时间保持不变。
    let legacy_tmp = temp_dir("t057-legacy");
    fs::create_dir_all(legacy_tmp.config_dir()).unwrap();
    let legacy_content = json!({
        "activeProfileId": "relay-old",
        "activeModel": "gpt-5",
        "maxSteps": 25,
        "profiles": [{
            "id": "relay-old",
            "name": "旧中转",
            "protocol": "openai_responses",
            "baseUrl": "https://openai-relay.invalid",
            "syncedModels": ["gpt-5"],
            "customModels": []
        }]
    })
    .to_string();
    fs::write(legacy_tmp.legacy_connection_path(), &legacy_content).unwrap();
    let legacy_mtime = fs::metadata(legacy_tmp.legacy_connection_path())
        .unwrap()
        .modified()
        .unwrap();

    let (legacy_runtime, _) = make_runtime(&legacy_tmp, "zach-agent-t057-legacy");
    let legacy_status = legacy_runtime.get_runtime_status().await;
    assert_eq!(legacy_status.active_profile_id, None);
    assert_eq!(legacy_status.active_model, None);
    assert!(legacy_status.profiles.is_empty());
    assert_eq!(legacy_status.max_steps, None);
    assert_eq!(
        fs::read_to_string(legacy_tmp.legacy_connection_path()).unwrap(),
        legacy_content
    );
    assert_eq!(
        fs::metadata(legacy_tmp.legacy_connection_path())
            .unwrap()
            .modified()
            .unwrap(),
        legacy_mtime
    );

    // 3. set_max_steps 只写 settings.json，不创建 providers.json 且重启后生效。
    let after_steps = legacy_runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(40),
        })
        .await
        .unwrap();
    assert_eq!(after_steps.max_steps, Some(40));
    assert!(!legacy_tmp.providers_path().exists());
    let settings_val: Value =
        serde_json::from_str(&fs::read_to_string(legacy_tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(
        settings_val,
        json!({
            "maxSteps": 40,
            "reasoningEffort": null,
            "terminalShell": null,
            "autoCompactEnabled": true,
            "autoCompactThresholdPercent": 85
        })
    );
    let mut legacy_dir_names: Vec<String> = fs::read_dir(legacy_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    legacy_dir_names.sort();
    assert_eq!(legacy_dir_names, vec!["connection.json", "settings.json"]);

    let (reloaded_steps, _) = make_runtime(&legacy_tmp, "zach-agent-t057-legacy-reload");
    assert_eq!(
        reloaded_steps.get_runtime_status().await.max_steps,
        Some(40)
    );

    // 4. save_provider_profile 只写 providers.json（不含 maxSteps），不创建也不触碰 settings.json。
    let settings_text = fs::read_to_string(legacy_tmp.settings_path()).unwrap();
    let settings_mtime = fs::metadata(legacy_tmp.settings_path())
        .unwrap()
        .modified()
        .unwrap();
    let mut p_with_settings = preset_profile_input(
        "p-with-settings",
        "保留已有 settings",
        ProviderPresetIdDto::Openai,
        &["gpt-5"],
        &[],
        Some("sk-with-settings-1"),
    );
    p_with_settings.activate = Some(true);
    p_with_settings.preferred_model = Some("gpt-5".into());
    legacy_runtime
        .save_provider_profile(p_with_settings)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(legacy_tmp.settings_path()).unwrap(),
        settings_text
    );
    assert_eq!(
        fs::metadata(legacy_tmp.settings_path())
            .unwrap()
            .modified()
            .unwrap(),
        settings_mtime
    );

    let providers_only_tmp = temp_dir("t057-providers-only");
    let (providers_only_rt, _) =
        make_runtime(&providers_only_tmp, "zach-agent-t057-providers-only");
    let mut p_only = preset_profile_input(
        "p-only",
        "仅服务商配置",
        ProviderPresetIdDto::Openai,
        &["gpt-5"],
        &[],
        Some("sk-only-1"),
    );
    p_only.activate = Some(true);
    p_only.preferred_model = Some("gpt-5".into());
    providers_only_rt
        .save_provider_profile(p_only)
        .await
        .unwrap();
    assert!(providers_only_tmp.providers_path().exists());
    assert!(!providers_only_tmp.settings_path().exists());
    let providers_json: Value =
        serde_json::from_str(&fs::read_to_string(providers_only_tmp.providers_path()).unwrap())
            .unwrap();
    assert!(providers_json.get("maxSteps").is_none());
    let only_dir_names: Vec<String> = fs::read_dir(providers_only_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(only_dir_names, vec!["providers.json"]);
}

#[tokio::test]
async fn with_policy_path_replaces_only_policy_file_without_touching_default_dir() {
    let paths_tmp = temp_dir("t057-paths");
    fs::create_dir_all(paths_tmp.config_dir()).unwrap();
    fs::write(paths_tmp.settings_path(), r#"{ "maxSteps": 25 }"#).unwrap();
    fs::write(
        paths_tmp.policy_path(),
        json!({
            "builtinDefaults": {
                "fileRead": "allow",
                "fileList": "allow",
                "fileWrite": "deny",
                "fileEdit": "ask",
                "terminalExec": "ask",
                "terminalList": "allow",
                "terminalRead": "allow",
                "terminalReadUser": "ask",
                "terminalInterrupt": "allow"
            },
            "customRules": [],
            "deniedPathPatterns": ["**/.env"]
        })
        .to_string(),
    )
    .unwrap();

    let (default_paths_rt, _) = make_runtime(&paths_tmp, "zach-agent-t057-paths-default");
    assert_eq!(
        default_paths_rt
            .get_security_policy()
            .builtin_defaults
            .file_write,
        BuiltinToolPolicyActionDto::Deny
    );
    let default_policy_before = fs::read_to_string(paths_tmp.policy_path()).unwrap();

    let custom_policy_path = paths_tmp.path.join("alt-policy").join("policy.json");
    let (base_rt, _) = make_runtime(&paths_tmp, "zach-agent-t057-paths");
    let custom_policy_rt = base_rt.with_policy_path(custom_policy_path.clone());
    assert_eq!(
        custom_policy_rt.get_runtime_status().await.max_steps,
        Some(25)
    );
    assert_eq!(
        custom_policy_rt
            .get_security_policy()
            .builtin_defaults
            .file_write,
        BuiltinToolPolicyActionDto::Allow
    );
    custom_policy_rt
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                file_read: BuiltinToolPolicyActionDto::Allow,
                file_list: BuiltinToolPolicyActionDto::Allow,
                file_write: BuiltinToolPolicyActionDto::Allow,
                file_edit: BuiltinToolPolicyActionDto::Deny,
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: vec!["**/.env".into()],
        })
        .await
        .unwrap();
    assert!(custom_policy_path.exists());
    assert_eq!(
        fs::read_to_string(paths_tmp.policy_path()).unwrap(),
        default_policy_before
    );
}

#[tokio::test]
async fn corrupt_settings_or_providers_json_stays_isolated_and_concurrent_writes_succeed() {
    let isolate_tmp = temp_dir("t057-isolate");
    let (iso_rt, iso_driver) = make_runtime(&isolate_tmp, "zach-agent-t057-iso");
    let mut keep_in = preset_profile_input(
        "p-keep",
        "保留服务商",
        ProviderPresetIdDto::Openai,
        &["gpt-5"],
        &[],
        Some("sk-keep-1"),
    );
    keep_in.activate = Some(true);
    keep_in.preferred_model = Some("gpt-5".into());
    iso_rt.save_provider_profile(keep_in).await.unwrap();
    let valid_providers_raw = fs::read_to_string(isolate_tmp.providers_path()).unwrap();

    for bad_settings in [
        r#"{ "maxSteps": 5000 }"#,
        "{ corrupt",
        r#"{ "maxSteps": 25, "unknown": 1 }"#,
        "[]",
    ] {
        fs::write(isolate_tmp.settings_path(), bad_settings).unwrap();
        let rt = ChatRuntime::with_components(
            isolate_tmp.config_dir(),
            Arc::new(TestCredentialStore::with_driver(
                "zach-agent-t057-iso",
                Arc::clone(&iso_driver) as Arc<dyn MockCredDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap();
        let st = rt.get_runtime_status().await;
        assert_eq!(st.max_steps, None);
        assert_eq!(st.active_profile_id.as_deref(), Some("p-keep"));
    }

    fs::write(isolate_tmp.settings_path(), r#"{ "maxSteps": 25 }"#).unwrap();
    let providers_with_max_steps = json!({
        "activeProfileId": "p-keep",
        "activeModel": "gpt-5",
        "maxSteps": 10,
        "profiles": [{
            "id": "p-keep",
            "name": "含旧字段",
            "protocol": "openai_responses",
            "baseUrl": "https://api.openai.com",
            "syncedModels": ["gpt-5"],
            "customModels": []
        }]
    })
    .to_string();
    for bad_providers in ["{ broken providers", &providers_with_max_steps] {
        fs::write(isolate_tmp.providers_path(), bad_providers).unwrap();
        let rt = ChatRuntime::with_components(
            isolate_tmp.config_dir(),
            Arc::new(TestCredentialStore::with_driver(
                "zach-agent-t057-iso",
                Arc::clone(&iso_driver) as Arc<dyn MockCredDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap();
        let st = rt.get_runtime_status().await;
        assert_eq!(st.active_profile_id, None);
        assert_eq!(st.active_model, None);
        assert!(st.profiles.is_empty());
        assert_eq!(st.max_steps, Some(25));
    }
    fs::write(isolate_tmp.providers_path(), valid_providers_raw).unwrap();

    // 并发写 set_max_steps 与 save_provider_profile：各自落盘最终值且无临时文件残留。
    let conc_tmp = temp_dir("t057-concurrent");
    let (conc_rt_raw, conc_driver) = make_runtime(&conc_tmp, "zach-agent-t057-conc");
    let conc_rt = Arc::new(conc_rt_raw);
    let (rt_a, rt_b) = (Arc::clone(&conc_rt), Arc::clone(&conc_rt));
    let (res_steps, res_profile) = tokio::join!(
        async move {
            for step in [12u32, 24, 36] {
                rt_a.set_max_steps(SetMaxStepsInput {
                    max_steps: Some(step),
                })
                .await?;
            }
            Ok::<_, agent_runtime::IpcError>(())
        },
        async move {
            for idx in 1..=3 {
                let mut input = preset_profile_input(
                    &format!("conc-{idx}"),
                    &format!("并发配置 {idx}"),
                    ProviderPresetIdDto::Openai,
                    &["gpt-5"],
                    &[],
                    Some(&format!("sk-conc-{idx}")),
                );
                input.activate = Some(true);
                input.preferred_model = Some("gpt-5".into());
                rt_b.save_provider_profile(input).await?;
            }
            Ok::<_, agent_runtime::IpcError>(())
        }
    );
    res_steps.unwrap();
    res_profile.unwrap();

    let conc_reloaded = ChatRuntime::with_components(
        conc_tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-t057-conc",
            conc_driver,
        )),
        no_proxy_client(),
    )
    .unwrap();
    let conc_status = conc_reloaded.get_runtime_status().await;
    assert_eq!(conc_status.max_steps, Some(36));
    assert_eq!(conc_status.active_profile_id.as_deref(), Some("conc-3"));
    for pid in ["conc-1", "conc-2", "conc-3"] {
        assert!(conc_status.profiles.iter().any(|p| p.id == pid));
    }
    let mut conc_files: Vec<String> = fs::read_dir(conc_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    conc_files.sort();
    assert_eq!(conc_files, vec!["providers.json", "settings.json"]);
}

#[tokio::test]
async fn legacy_keychain_orphans_are_blocked_on_startup_and_cleared_on_new_profile() {
    let service = "zach-agent-t057-keychain-1";
    let tmp = temp_dir("t057-keychain-orphans");
    fs::create_dir_all(tmp.config_dir()).unwrap();
    fs::write(
        tmp.legacy_connection_path(),
        r#"{"activeProfileId":"anthropic-default","activeModel":"claude-sonnet-4-5","profiles":[]}"#,
    )
    .unwrap();

    let driver = Arc::new(MemoryDriver::default());
    for (id, val) in [
        ("anthropic-default", "sk-legacy-default-relay"),
        ("anthropic", "sk-legacy-anthropic-orphan"),
        ("anthropic-1", "sk-legacy-orphan-1"),
    ] {
        driver
            .set_password(service, &profile_credential_key(id), val)
            .unwrap();
    }
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            service,
            Arc::clone(&driver) as Arc<dyn MockCredDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();

    let initial = runtime.get_runtime_status().await;
    assert_eq!(initial.active_profile_id, None);
    assert!(initial.profiles.is_empty());
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-default"))
            .unwrap(),
        "sk-legacy-default-relay"
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic"))
            .unwrap(),
        "sk-legacy-anthropic-orphan"
    );

    // 校验失败不得先删钥匙串条目或落盘。
    assert_eq!(
        runtime
            .save_provider_profile(custom_anthropic_profile_input(
                "anthropic-1",
                "非法 URL",
                "ftp://invalid.example.com".into(),
                AuthModeDto::ApiKey,
                &["claude-sonnet-4-5"],
                &[],
                None,
            ))
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-1"))
            .unwrap(),
        "sk-legacy-orphan-1"
    );
    assert!(!tmp.providers_path().exists());

    // 新建不存在的 anthropic-1 且不传 apiKey：先删旧孤儿条目再落盘。
    let saved_no_key = runtime
        .save_provider_profile(preset_profile_input(
            "anthropic-1",
            "新建无密钥",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        !saved_no_key
            .profiles
            .iter()
            .find(|p| p.id == "anthropic-1")
            .unwrap()
            .api_key_configured
    );
    assert!(matches!(
        driver.get_password(service, &profile_credential_key("anthropic-1")),
        Err(MockCredError::NoEntry)
    ));
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 1);

    // 无旧孤儿条目时新建不传 apiKey 走幂等删除成功落盘。
    let saved_fresh = runtime
        .save_provider_profile(preset_profile_input(
            "anthropic-fresh",
            "无旧条目新建",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        !saved_fresh
            .profiles
            .iter()
            .find(|p| p.id == "anthropic-fresh")
            .unwrap()
            .api_key_configured
    );
}

#[tokio::test]
async fn profile_save_keychain_overwrite_retain_and_fault_rollback_rules() {
    let service = "zach-agent-t057-keychain-2";
    let tmp = temp_dir("t057-keychain-write");
    let driver = Arc::new(MemoryDriver::default());
    driver
        .set_password(
            service,
            &profile_credential_key("anthropic-2"),
            "sk-legacy-orphan-2",
        )
        .unwrap();
    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            service,
            Arc::clone(&driver) as Arc<dyn MockCredDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();

    // 1. 新建且传 apiKey：直接覆盖写入，不先执行 delete_secret。
    let deletes_before = driver.delete_calls.load(Ordering::SeqCst);
    let saved_with_key = runtime
        .save_provider_profile(preset_profile_input(
            "anthropic-2",
            "新建带密钥",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-fresh-key-2"),
        ))
        .await
        .unwrap();
    assert!(
        saved_with_key
            .profiles
            .iter()
            .find(|p| p.id == "anthropic-2")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), deletes_before);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-2"))
            .unwrap(),
        "sk-fresh-key-2"
    );

    // 2. 编辑已存在配置不传 apiKey 且不传 clearApiKey：钥匙串保持不变。
    let sets_before = driver.set_calls.load(Ordering::SeqCst);
    let deletes_before = driver.delete_calls.load(Ordering::SeqCst);
    let edited = runtime
        .save_provider_profile(preset_profile_input(
            "anthropic-2",
            "已改名保留密钥",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        edited
            .profiles
            .iter()
            .find(|p| p.id == "anthropic-2")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), sets_before);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), deletes_before);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-2"))
            .unwrap(),
        "sk-fresh-key-2"
    );

    // 3. 新建不传 apiKey 但钥匙串删除失败：返回 CREDENTIAL_ERROR，不落盘不改内存。
    let fault_tmp = temp_dir("t057-keychain-fault");
    let fault_runtime = ChatRuntime::with_components(
        fault_tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-t057-fault",
            Arc::new(FaultDriver::platform_failure()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let err = fault_runtime
        .save_provider_profile(preset_profile_input(
            "anthropic-1",
            "删除失败不得落盘",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(!fault_tmp.providers_path().exists());
    assert!(
        !fault_runtime
            .get_runtime_status()
            .await
            .profiles
            .iter()
            .any(|p| p.id == "anthropic-1")
    );
}
