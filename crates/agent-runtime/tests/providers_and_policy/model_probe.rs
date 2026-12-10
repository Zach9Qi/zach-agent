use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use agent_core::{CredentialStore, SecretString};
use agent_runtime::{
    AuthModeDto, ChatRuntime, CustomConnectionDto, DeleteProviderProfileInput, IpcErrorCode,
    ProtocolKindDto, ProviderPresetIdDto, SetActiveModelInput, TestProviderModelInput,
    profile_credential_key,
};
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, openai_chat_sse_text, openai_responses_sse_text,
    spawn_http_server,
};
use crate::common::{FaultDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    GatedCredentialStore, custom_anthropic_profile_input, custom_chat_profile_input,
    custom_responses_profile_input, make_runtime, preset_profile_input, temp_dir,
};

fn custom_probe_input(
    profile_id: Option<&str>,
    protocol: ProtocolKindDto,
    base_url: String,
    auth_mode: Option<AuthModeDto>,
    api_key: Option<&str>,
    model: &str,
) -> TestProviderModelInput {
    TestProviderModelInput {
        profile_id: profile_id.map(str::to_owned),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol,
            base_url,
            auth_mode,
            include_usage: None,
        }),
        api_key: api_key.map(SecretString::new),
        model: model.into(),
    }
}

#[tokio::test]
async fn test_provider_model_probes_three_protocols_and_ephemeral_key_without_side_effects() {
    let tmp = temp_dir("t061-probe-3proto");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-test-probe");

    let (ant_url, ant_reqs) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("OK")),
        MockReply::sse(anthropic_sse_text("OK")),
    ])
    .await;
    let (chat_url, chat_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "OK",
    ))])
    .await;
    let (resp_url, resp_reqs) = spawn_http_server(vec![MockReply::sse(openai_responses_sse_text(
        "gpt-5", "OK",
    ))])
    .await;

    let mut ant_in = custom_anthropic_profile_input(
        "ant-custom",
        "Anthropic 网关",
        ant_url.clone(),
        AuthModeDto::Bearer,
        &["claude-sonnet-4-5"],
        &[],
        Some("sk-ant-saved-111"),
    );
    ant_in.activate = Some(true);
    ant_in.preferred_model = Some("claude-sonnet-4-5".into());
    runtime.save_provider_profile(ant_in).await.unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "chat-custom",
            "Chat 网关",
            chat_url.clone(),
            &["deepseek-chat"],
            &[],
            Some("sk-chat-saved-222"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_responses_profile_input(
            "resp-custom",
            "Responses 网关",
            resp_url.clone(),
            &["gpt-5"],
            &[],
            Some("sk-resp-saved-333"),
        ))
        .await
        .unwrap();

    let providers_before = fs::read_to_string(tmp.providers_path()).unwrap();
    let set_calls_before = driver.set_calls.load(Ordering::SeqCst);

    // 1. Anthropic（省略 custom.authMode 沿用已存 Bearer）
    let ant_res = runtime
        .test_provider_model(custom_probe_input(
            Some("ant-custom"),
            ProtocolKindDto::AnthropicMessages,
            ant_url.clone(),
            None,
            None,
            "  claude-sonnet-4-5  ",
        ))
        .await
        .unwrap();
    assert_eq!(ant_res.model, "claude-sonnet-4-5");
    {
        let reqs = ant_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/messages"));
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-ant-saved-111")
        );
        let body = reqs[0].body_json();
        assert_eq!(body["model"], "claude-sonnet-4-5");
        assert_eq!(body["max_tokens"], 16);
        assert_eq!(body["stream"], true);
        assert!(body.get("thinking").is_none());
    }

    // 2. OpenAI Chat Completions
    let chat_res = runtime
        .test_provider_model(custom_probe_input(
            Some("chat-custom"),
            ProtocolKindDto::OpenAiChatCompletions,
            chat_url,
            None,
            None,
            "deepseek-chat",
        ))
        .await
        .unwrap();
    assert_eq!(chat_res.model, "deepseek-chat");
    {
        let reqs = chat_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/chat/completions"));
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-chat-saved-222")
        );
        let body = reqs[0].body_json();
        assert_eq!(body["model"], "deepseek-chat");
        assert!(body.get("max_completion_tokens").is_none());
        assert!(body.get("max_tokens").is_none());
    }

    // 3. OpenAI Responses
    let resp_res = runtime
        .test_provider_model(custom_probe_input(
            Some("resp-custom"),
            ProtocolKindDto::OpenAiResponses,
            resp_url,
            None,
            None,
            "gpt-5",
        ))
        .await
        .unwrap();
    assert_eq!(resp_res.model, "gpt-5");
    {
        let reqs = resp_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/responses"));
        let body = reqs[0].body_json();
        assert_eq!(body["model"], "gpt-5");
        assert!(body.get("max_output_tokens").is_none());
    }

    // 4. 临时 apiKey（无 profileId）：绝不写入钥匙串或磁盘。
    let ephemeral_res = runtime
        .test_provider_model(custom_probe_input(
            None,
            ProtocolKindDto::AnthropicMessages,
            ant_url,
            Some(AuthModeDto::ApiKey),
            Some("sk-ephemeral-probe-999"),
            "claude-opus-4-1",
        ))
        .await
        .unwrap();
    assert_eq!(ephemeral_res.model, "claude-opus-4-1");
    assert_eq!(
        ant_reqs.lock().unwrap()[1]
            .headers
            .get("x-api-key")
            .map(String::as_str),
        Some("sk-ephemeral-probe-999")
    );
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), set_calls_before);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before
    );
}

fn invalid_probe_cases(
    ant_url: &str,
    chat_url: &str,
) -> Vec<(&'static str, TestProviderModelInput)> {
    let ant_custom = |url: &str| {
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: url.into(),
            auth_mode: None,
            include_usage: None,
        })
    };
    vec![
        (
            "空白模型名",
            TestProviderModelInput {
                profile_id: Some("ant-custom".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: ant_custom(ant_url),
                api_key: None,
                model: "   ".into(),
            },
        ),
        (
            "跨源复用已存密钥",
            TestProviderModelInput {
                profile_id: Some("ant-custom".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: ant_custom(chat_url),
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "纯空白临时密钥",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: ant_custom(ant_url),
                api_key: Some(SecretString::new("   ")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "非空含控制字符密钥",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: ant_custom(ant_url),
                api_key: Some(SecretString::new("sk-probe\nctrl")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "未传 apiKey 且缺少 profileId",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "不存在的 profileId",
            TestProviderModelInput {
                profile_id: Some("missing-profile-id".into()),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "内置预设误带 custom",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Anthropic,
                custom: ant_custom(ant_url),
                api_key: Some(SecretString::new("sk-ant-preset-bad")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "custom 预设缺少 custom 配置",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: None,
                api_key: Some(SecretString::new("sk-ant-custom-missing")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
    ]
}

#[tokio::test]
async fn test_provider_model_validates_inputs_cred_fault_and_non_listing_preset() {
    let tmp = temp_dir("t061-probe-validate");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-test-probe-val");
    let ant_url = "http://127.0.0.1:9".to_owned();
    let chat_url = "http://127.0.0.1:10".to_owned();

    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "ant-custom",
            "Anthropic 网关",
            ant_url.clone(),
            AuthModeDto::Bearer,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-ant-saved-111"),
        ))
        .await
        .unwrap();

    let gets_before = driver.get_calls.load(Ordering::SeqCst);
    for (label, bad_input) in invalid_probe_cases(&ant_url, &chat_url) {
        let err = runtime
            .test_provider_model(bad_input)
            .await
            .expect_err(&format!("前置非法用例「{label}」必须被拒"));
        assert_eq!(err.code, IpcErrorCode::InvalidInput, "{label}");
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), gets_before);

    // 钥匙串读取故障 -> CREDENTIAL_ERROR。
    let fault_creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-test-probe-fault",
        Arc::new(FaultDriver::platform_failure()),
    ));
    let fault_runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        fault_creds as Arc<dyn CredentialStore>,
        no_proxy_client(),
    )
    .unwrap();
    assert_eq!(
        fault_runtime
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("ant-custom".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: ant_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::CredentialError
    );

    // 不支持列模型的预设（智谱）仍允许进入密钥检查并返回 MISSING_API_KEY。
    runtime
        .save_provider_profile(preset_profile_input(
            "zhipu-1",
            "智谱",
            ProviderPresetIdDto::Zhipu,
            &[],
            &["glm-5.4"],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        runtime
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("zhipu-1".into()),
                preset: ProviderPresetIdDto::Zhipu,
                custom: None,
                api_key: None,
                model: "glm-5.4".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );
}

#[tokio::test]
async fn test_provider_model_redacts_401_and_sse_errors_and_handles_empty_or_timeout() {
    let tmp = temp_dir("t061-probe-errors");
    let (rt_raw, _) = make_runtime(&tmp, "zach-agent-test-probe-err");
    let runtime = Arc::new(rt_raw);

    let err_secret = "sk-ant-leak-check-1234567890abcdef";
    let err_body = format!("{{\"error\":{{\"message\":\"invalid key {err_secret}\"}}}}");
    let raw_401 = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err_body}",
        err_body.len()
    );
    let plain_gw_secret = "gw-plain-probe-secret-999";
    let sse_err_body = format!(
        "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"upstream rejected {plain_gw_secret}\"}}}}\n\n"
    );
    let raw_sse_err = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse_err_body}",
        sse_err_body.len()
    );
    let raw_empty_sse = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    let (err_url, _) = spawn_http_server(vec![
        MockReply::raw(raw_401),
        MockReply::raw(raw_sse_err),
        MockReply::raw(raw_empty_sse),
    ])
    .await;

    let probe_input = |key: &str| TestProviderModelInput {
        profile_id: None,
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: err_url.clone(),
            auth_mode: Some(AuthModeDto::ApiKey),
            include_usage: None,
        }),
        api_key: Some(SecretString::new(key)),
        model: "claude-sonnet-4-5".into(),
    };

    let auth_fail = runtime
        .test_provider_model(probe_input(err_secret))
        .await
        .unwrap_err();
    assert_eq!(auth_fail.code, IpcErrorCode::ProviderError);
    assert!(!auth_fail.message.contains(err_secret));

    let sse_fail = runtime
        .test_provider_model(probe_input(plain_gw_secret))
        .await
        .unwrap_err();
    assert_eq!(sse_fail.code, IpcErrorCode::ProviderError);
    assert!(!sse_fail.message.contains(plain_gw_secret));
    assert!(sse_fail.message.contains("[REDACTED]"));

    let empty_err = runtime
        .test_provider_model(probe_input("sk-ant-empty-stream"))
        .await
        .unwrap_err();
    assert_eq!(empty_err.code, IpcErrorCode::ProviderError);

    // 超时自动取消并返回 retryable: true 的 PROVIDER_ERROR；挂起期间不阻塞其他写命令。
    runtime
        .save_provider_profile(preset_profile_input(
            "chat-other",
            "其他配置",
            ProviderPresetIdDto::Deepseek,
            &["deepseek-chat"],
            &[],
            None,
        ))
        .await
        .unwrap();
    let hang_gate = Arc::new(Notify::new());
    let (hang_url, _) = spawn_http_server(vec![MockReply::sse_gated(
        openai_chat_sse_text("deepseek-chat", "late"),
        Arc::clone(&hang_gate),
    )])
    .await;
    let rt_hang = Arc::clone(&runtime);
    let probe_task = tokio::spawn(async move {
        rt_hang
            .test_provider_model_with_timeout(
                TestProviderModelInput {
                    profile_id: None,
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionDto {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: hang_url,
                        auth_mode: None,
                        include_usage: None,
                    }),
                    api_key: Some(SecretString::new("sk-hang-test")),
                    model: "deepseek-chat".into(),
                },
                Duration::from_millis(120),
            )
            .await
    });
    tokio::time::timeout(
        Duration::from_secs(1),
        runtime.set_active_model(SetActiveModelInput {
            profile_id: "chat-other".into(),
            model: "deepseek-chat".into(),
        }),
    )
    .await
    .expect("连通测试网络挂起期间不得阻塞 set_active_model")
    .unwrap();

    let timeout_err = probe_task.await.unwrap().unwrap_err();
    assert_eq!(timeout_err.code, IpcErrorCode::ProviderError);
    assert!(timeout_err.retryable);
    hang_gate.notify_waiters();
}

#[tokio::test]
async fn test_provider_model_write_lock_barrier_blocks_keychain_toctou() {
    let tmp = temp_dir("t061-probe-toctou-1");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "should-not-hit",
    ))])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![]).await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "probe-toctou",
            "探针并发测试",
            old_url.clone(),
            &["deepseek-chat"],
            &[],
            Some("sk-old-1"),
        ))
        .await
        .unwrap();

    let race_key = profile_credential_key("probe-toctou");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let save_task = tokio::spawn(async move {
        rt_save
            .save_provider_profile(custom_chat_profile_input(
                "probe-toctou",
                "探针并发测试",
                new_url,
                &["deepseek-chat"],
                &[],
                Some("sk-new-secret"),
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .unwrap();

    let rt_probe = Arc::clone(&runtime);
    let probe_task = tokio::spawn(async move {
        rt_probe
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("probe-toctou".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: old_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "deepseek-chat".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!probe_task.is_finished());
    assert!(old_reqs.lock().unwrap().is_empty());

    set_release.notify_waiters();
    save_task.await.unwrap().unwrap();
    let err = probe_task.await.unwrap().unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(err.message, "连接配置在测试期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn test_provider_model_blocks_mid_read_delete_and_auth_mode_change() {
    let tmp = temp_dir("t061-probe-toctou-2");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "should-not-hit",
    ))])
    .await;

    for (idx, read_before_wait) in [false, true].into_iter().enumerate() {
        let pid = format!("probe-del-{idx}");
        runtime
            .save_provider_profile(custom_chat_profile_input(
                &pid,
                "探针读密钥期删除",
                old_url.clone(),
                &["deepseek-chat"],
                &[],
                Some("sk-probe-del-key"),
            ))
            .await
            .unwrap();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        creds.arm_get_block(
            &profile_credential_key(&pid),
            read_before_wait,
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let rt_del = Arc::clone(&runtime);
        let pid_task = pid.clone();
        let old_url_del = old_url.clone();
        let del_task = tokio::spawn(async move {
            rt_del
                .test_provider_model(TestProviderModelInput {
                    profile_id: Some(pid_task),
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionDto {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: old_url_del,
                        auth_mode: None,
                        include_usage: None,
                    }),
                    api_key: None,
                    model: "deepseek-chat".into(),
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        runtime
            .delete_provider_profile(DeleteProviderProfileInput { profile_id: pid })
            .await
            .unwrap();
        release.notify_waiters();
        let del_err = del_task.await.unwrap().unwrap_err();
        assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
        assert_eq!(del_err.message, "连接配置在测试期间已变更，请重试");
        assert!(old_reqs.lock().unwrap().is_empty());
    }

    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "probe-auth-mut",
            "探针同源改认证模式",
            old_url.clone(),
            AuthModeDto::ApiKey,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-ant-probe-auth"),
        ))
        .await
        .unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    creds.arm_get_block(
        &profile_credential_key("probe-auth-mut"),
        true,
        Arc::clone(&entered),
        Arc::clone(&release),
    );
    let rt_auth = Arc::clone(&runtime);
    let old_url_auth = old_url.clone();
    let auth_task = tokio::spawn(async move {
        rt_auth
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("probe-auth-mut".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: old_url_auth,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "probe-auth-mut",
            "探针同源改认证模式",
            old_url,
            AuthModeDto::Bearer,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    release.notify_waiters();
    let auth_err = auth_task.await.unwrap().unwrap_err();
    assert_eq!(auth_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(auth_err.message, "连接配置在测试期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
}
