use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_core::SecretString;
use agent_runtime::{
    AuthModeDto, ChatStreamEvent, CustomConnectionDto, DeleteProviderProfileInput, IpcErrorCode,
    ProtocolKindDto, ProviderPresetIdDto, RunFinishedOutcomeDto, SendMessageInput,
    SetActiveModelInput, SyncProviderModelsInput, profile_credential_key,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, capture_channel, collect_text, openai_chat_sse_text,
    openai_responses_sse_text, spawn_http_server,
};
use crate::common::{MockCredDriver, MockCredError};

use super::support::{
    custom_anthropic_profile_input, custom_chat_profile_input, custom_responses_profile_input,
    make_runtime, temp_dir,
};

async fn switch_and_send(
    runtime: &agent_runtime::ChatRuntime,
    profile_id: &str,
    model: &str,
    session_id: Option<String>,
    content: &str,
) -> (Vec<agent_runtime::ChatStreamEnvelope>, String) {
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: profile_id.into(),
            model: model.into(),
        })
        .await
        .expect("切换激活模型失败");
    let (ch, cap) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id,
                content: content.into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("发送消息失败");
    (cap.wait_finished().await, ack.session_id)
}

async fn save_four_protocol_profiles(
    runtime: &agent_runtime::ChatRuntime,
    ant1_url: String,
    ant2_url: String,
    chat_url: String,
    resp_url: String,
) {
    let ant1 = custom_anthropic_profile_input(
        "ant-1",
        "Anthropic 官方",
        ant1_url,
        AuthModeDto::ApiKey,
        &["claude-sonnet-4-5"],
        &["claude-custom-1"],
        Some("sk-ant-key-one"),
    );
    runtime
        .save_provider_profile(ant1)
        .await
        .expect("保存 ant-1 失败");
    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "ant-2",
            "Anthropic 公司中转",
            ant2_url,
            AuthModeDto::Bearer,
            &["claude-opus-4-1"],
            &[],
            Some("gw-ant-key-two"),
        ))
        .await
        .expect("保存 ant-2 失败");
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "chat-gw",
            "DeepSeek Chat",
            chat_url,
            &["deepseek-chat"],
            &[],
            Some("sk-chat-key-three"),
        ))
        .await
        .expect("保存 chat-gw 失败");
    runtime
        .save_provider_profile(custom_responses_profile_input(
            "resp-official",
            "OpenAI Responses",
            resp_url,
            &["gpt-5"],
            &[],
            Some("sk-resp-key-four"),
        ))
        .await
        .expect("保存 resp-official 失败");
}

#[tokio::test]
async fn multi_profile_three_protocol_routing_and_mid_run_snapshot_isolation() {
    let tmp = temp_dir("three-protocols");
    let service = "zach-agent-t024-multi";
    let (runtime, driver) = make_runtime(&tmp, service);

    let slow_gate = Arc::new(Notify::new());
    let (ant1_url, ant1_reqs) = spawn_http_server(vec![MockReply::sse_gated(
        anthropic_sse_text("来自 Anthropic 1"),
        Arc::clone(&slow_gate),
    )])
    .await;
    let (ant2_url, ant2_reqs) = spawn_http_server(vec![MockReply::sse(anthropic_sse_text(
        "来自 Anthropic 2 中转",
    ))])
    .await;
    let (chat_url, chat_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "来自 OpenAI Chat",
    ))])
    .await;
    let (resp_url, resp_reqs) = spawn_http_server(vec![MockReply::sse(openai_responses_sse_text(
        "gpt-5",
        "来自 OpenAI Responses",
    ))])
    .await;

    save_four_protocol_profiles(&runtime, ant1_url, ant2_url, chat_url, resp_url).await;

    for (id, expected_key) in [
        ("ant-1", "sk-ant-key-one"),
        ("ant-2", "gw-ant-key-two"),
        ("chat-gw", "sk-chat-key-three"),
        ("resp-official", "sk-resp-key-four"),
    ] {
        assert_eq!(
            driver
                .get_password(service, &profile_credential_key(id))
                .unwrap(),
            expected_key
        );
    }

    // 1. 启动 ant-1 慢请求，运行中途切到 chat-gw 并向新会话发消息，验证旧运行不受切换影响。
    let (ch1, cap1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮走 ant-1".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();

    let (events2, _) = switch_and_send(
        &runtime,
        "chat-gw",
        "deepseek-chat",
        None,
        "并行走 OpenAI Chat",
    )
    .await;
    assert_eq!(collect_text(&events2), "来自 OpenAI Chat");
    assert!(matches!(
        events2.last().map(|e| &e.event),
        Some(ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        })
    ));

    slow_gate.notify_waiters();
    let events1 = cap1.wait_finished().await;
    assert_eq!(collect_text(&events1), "来自 Anthropic 1");
    assert_eq!(
        ant1_reqs.lock().unwrap()[0]
            .headers
            .get("x-api-key")
            .map(String::as_str),
        Some("sk-ant-key-one")
    );

    // 2. 同会话跨协议切至 ant-2（Bearer）与 resp-official 续聊。
    let (events3, _) = switch_and_send(
        &runtime,
        "ant-2",
        "claude-opus-4-1",
        Some(ack1.session_id.clone()),
        "续聊切 ant-2",
    )
    .await;
    assert_eq!(collect_text(&events3), "来自 Anthropic 2 中转");
    assert_eq!(
        ant2_reqs.lock().unwrap()[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer gw-ant-key-two")
    );

    let (events4, _) = switch_and_send(
        &runtime,
        "resp-official",
        "gpt-5",
        Some(ack1.session_id),
        "续聊切 Responses",
    )
    .await;
    assert_eq!(collect_text(&events4), "来自 OpenAI Responses");

    let chat_req = &chat_reqs.lock().unwrap()[0];
    assert_eq!(chat_req.request_line, "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(
        chat_req.headers.get("authorization").map(String::as_str),
        Some("Bearer sk-chat-key-three")
    );
    let chat_body = chat_req.body_json();
    assert!(
        chat_body.get("max_tokens").is_none() && chat_body.get("max_completion_tokens").is_none(),
        "OpenAI Chat 请求体不得含输出上限字段：{chat_body}"
    );
    assert_eq!(
        chat_body["stream_options"],
        json!({ "include_usage": true })
    );

    let resp_req = &resp_reqs.lock().unwrap()[0];
    assert_eq!(resp_req.request_line, "POST /v1/responses HTTP/1.1");
    assert_eq!(
        resp_req.body_json()["store"],
        false,
        "OpenAI Responses 必须保持无状态"
    );
}

#[tokio::test]
async fn provider_profile_model_removal_and_delete_converge_active_state() {
    let tmp = temp_dir("profile-state-machine");
    let service = "zach-agent-t024-state";
    let (runtime, driver) = make_runtime(&tmp, service);

    let ant1 = custom_anthropic_profile_input(
        "ant-1",
        "Anthropic 官方",
        "https://ant1.example".into(),
        AuthModeDto::ApiKey,
        &["claude-sonnet-4-5"],
        &[],
        Some("sk-ant-1"),
    );
    runtime.save_provider_profile(ant1).await.unwrap();

    let resp = custom_responses_profile_input(
        "resp-official",
        "OpenAI Responses",
        "https://resp.example".into(),
        &["gpt-5"],
        &[],
        Some("sk-resp-4"),
    );
    runtime.save_provider_profile(resp).await.unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "resp-official".into(),
            model: "gpt-5".into(),
        })
        .await
        .unwrap();

    // set_active_model 拒绝不属于目标 Profile 的模型。
    assert_eq!(
        runtime
            .set_active_model(SetActiveModelInput {
                profile_id: "resp-official".into(),
                model: "claude-sonnet-4-5".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 编辑移除当前激活模型时，自动顺延到剩余首个模型。
    let edit_o4 = custom_responses_profile_input(
        "resp-official",
        "OpenAI Responses",
        "https://resp.example".into(),
        &[],
        &["o4-mini"],
        None,
    );
    let edited = runtime.save_provider_profile(edit_o4).await.unwrap();
    assert_eq!(edited.active_profile_id.as_deref(), Some("resp-official"));
    assert_eq!(edited.active_model.as_deref(), Some("o4-mini"));

    // 清空 resp-official 全部模型时（recent 模式）回退至 ant-1；全部服务商均无模型时收敛 None 且 send_message 拒建会话。
    let clear_models = custom_responses_profile_input(
        "resp-official",
        "OpenAI Responses",
        "https://resp.example".into(),
        &[],
        &[],
        None,
    );
    let fallback_status = runtime.save_provider_profile(clear_models).await.unwrap();
    assert_eq!(fallback_status.active_profile_id.as_deref(), Some("ant-1"));
    assert_eq!(
        fallback_status.active_model.as_deref(),
        Some("claude-sonnet-4-5")
    );

    let clear_ant = custom_anthropic_profile_input(
        "ant-1",
        "Anthropic 官方",
        "https://ant1.example".into(),
        AuthModeDto::ApiKey,
        &[],
        &[],
        None,
    );
    let no_model_status = runtime.save_provider_profile(clear_ant).await.unwrap();
    assert_eq!(no_model_status.active_profile_id, None);
    assert_eq!(no_model_status.active_model, None);

    let sessions_before = runtime.list_sessions().await.unwrap().len();
    let (ch_fail, _) = capture_channel(None);
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "无模型不应建会话".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch_fail,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        runtime.list_sessions().await.unwrap().len(),
        sessions_before
    );

    // 恢复 ant-1 模型并重激活 resp-official，再测试删除顺延。
    let restore_ant = custom_anthropic_profile_input(
        "ant-1",
        "Anthropic 官方",
        "https://ant1.example".into(),
        AuthModeDto::ApiKey,
        &["claude-sonnet-4-5"],
        &[],
        None,
    );
    runtime.save_provider_profile(restore_ant).await.unwrap();
    let restore_resp = custom_responses_profile_input(
        "resp-official",
        "OpenAI Responses",
        "https://resp.example".into(),
        &["gpt-5"],
        &[],
        None,
    );
    runtime.save_provider_profile(restore_resp).await.unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "resp-official".into(),
            model: "gpt-5".into(),
        })
        .await
        .unwrap();

    // 删除不存在 Profile 报错；删除真实 Profile 清钥匙串并顺延激活项。
    assert_eq!(
        runtime
            .delete_provider_profile(DeleteProviderProfileInput {
                profile_id: "not-found".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    let after_del = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "resp-official".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        driver.get_password(service, &profile_credential_key("resp-official")),
        Err(MockCredError::NoEntry)
    ));
    assert_eq!(after_del.active_profile_id.as_deref(), Some("ant-1"));

    // 删除全部剩余 Profile 后收敛 None，send_message 报 INVALID_INPUT。
    runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "ant-1".into(),
        })
        .await
        .unwrap();
    let empty_status = runtime.get_runtime_status().await;
    assert_eq!(empty_status.active_profile_id, None);
    assert_eq!(empty_status.active_model, None);
    assert!(empty_status.profiles.is_empty());
    let (ch_empty, _) = capture_channel(None);
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "无配置不应建会话".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch_empty,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn sync_provider_models_ephemeral_key_and_missing_or_blank_key_errors() {
    let tmp = temp_dir("sync-ephemeral");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-t024-sync-1");

    let models_json = json!({
        "object": "list",
        "data": [
            { "id": "  gpt-5  " },
            { "id": "o4-mini" },
            { "id": "gpt-5" }
        ]
    })
    .to_string();
    let (server_url, _) = spawn_http_server(vec![MockReply::json(models_json)]).await;

    // 1. 未保存草稿带临时 apiKey 同步成功，且绝不写入钥匙串或磁盘。
    let draft_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some(SecretString::new("sk-ephemeral-draft-key")),
        })
        .await
        .unwrap();
    assert_eq!(draft_res.models, vec!["gpt-5", "o4-mini"]);
    assert!(driver.entries.lock().unwrap().is_empty());
    assert!(!tmp.providers_path().exists());

    // 2. 纯空白 apiKey 必须报 INVALID_INPUT。
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("anthropic".into()),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                api_key: Some(SecretString::new("   ")),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 3. 保存未配密钥的配置，未传 apiKey 同步返回 MISSING_API_KEY。
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "chat-no-key",
            "无密钥配置",
            server_url.clone(),
            &[],
            &["manual-keep"],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-no-key".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: server_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );
}

#[tokio::test]
async fn sync_provider_models_prevents_url_or_protocol_hijack_and_reuses_matching_key() {
    let tmp = temp_dir("sync-hijack");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-t024-sync-2");

    let models_json = json!({
        "object": "list",
        "data": [
            { "id": "  gpt-5  " },
            { "id": "o4-mini" },
            { "id": "gpt-5" }
        ]
    })
    .to_string();
    let (server_url, reqs) = spawn_http_server(vec![MockReply::json(models_json)]).await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "chat-keyed",
            "有密钥配置",
            server_url.clone(),
            &[],
            &["manual-keep"],
            Some("sk-saved-chat-key"),
        ))
        .await
        .unwrap();

    let gets_before_hijack = driver.get_calls.load(Ordering::SeqCst);
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-keyed".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "http://127.0.0.1:9".into(),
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
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-keyed".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiResponses,
                    base_url: server_url.clone(),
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
    assert_eq!(
        driver.get_calls.load(Ordering::SeqCst),
        gets_before_hijack,
        "四元组不一致被拒时不得读取钥匙串"
    );

    let saved_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("chat-keyed".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url,
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .unwrap();
    assert_eq!(saved_res.models, vec!["gpt-5", "o4-mini"]);
    assert_eq!(reqs.lock().unwrap().len(), 1);
    assert_eq!(
        reqs.lock().unwrap()[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-saved-chat-key")
    );
}
