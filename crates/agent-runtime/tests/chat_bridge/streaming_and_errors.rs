use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_core::{NoopRetrySleeper, SecretString, TraceAttemptStatus};
use agent_runtime::{
    AuthModeDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, IpcErrorCode,
    RunFinishedOutcomeDto, SendMessageInput, SessionIdInput, StreamSink, profile_credential_key,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, anthropic_sse_thinking_and_text, anthropic_sse_tool_use,
    capture_channel, spawn_http_server,
};
use crate::common::{
    CallbackSink, FaultDriver, MemoryDriver, MockCredDriver, TestCredentialStore, no_proxy_client,
};

use super::support::{
    TEST_CUSTOM_PROFILE_ID, TEST_MODEL, TEST_PROFILE_NAME, anthropic_profile_input, gated_text_sse,
    make_runtime, temp_dir,
};

fn assert_turn1_stream_events_and_opaque_isolation(
    envs: &[ChatStreamEnvelope],
    raw_joined: &str,
    session_id: &str,
    run_id: &str,
) -> (String, i64, i64) {
    let seqs: Vec<u64> = envs.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..envs.len() as u64).collect::<Vec<_>>());
    assert!(
        envs.iter()
            .all(|e| e.session_id == session_id && e.run_id == run_id)
    );
    assert!(matches!(envs[0].event, ChatStreamEvent::RunStarted));
    let (committed_msg_id, committed_created_at) = match &envs[1].event {
        ChatStreamEvent::UserMessageCommitted {
            message_id,
            turn_seq,
            created_at_ms,
        } => {
            assert_eq!(*turn_seq, 0);
            assert!(*created_at_ms > 0);
            (message_id.clone(), *created_at_ms)
        }
        other => panic!("第 2 条流事件应为 UserMessageCommitted，实际：{other:?}"),
    };
    assert!(matches!(
        &envs[2].event,
        ChatStreamEvent::StepStarted {
            step_index: 0,
            model: Some(model),
        } if !model.is_empty()
    ));
    let live_finished_at = envs
        .iter()
        .find_map(|e| match e.event {
            ChatStreamEvent::RunFinished { finished_at_ms, .. } => Some(finished_at_ms),
            _ => None,
        })
        .expect("应发出 RunFinished");
    assert!(envs.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: Some(model),
            usage,
            ..
        } if !model.is_empty() && usage.input_tokens == 15
    )));
    assert!(envs.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ThinkingDelta { delta, .. } if delta == "推理过程文本"
    )));
    assert!(envs.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::TextDelta { delta, .. } if delta == "第一轮回复"
    )));
    assert!(envs.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::StepFinished { step_index: 0, usage, .. } if usage.input_tokens == 15
    )));
    let redacted: Vec<&ChatStreamEnvelope> = envs
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::RedactedThinking { .. }))
        .collect();
    assert_eq!(redacted.len(), 1);
    assert!(matches!(
        redacted[0].event,
        ChatStreamEvent::RedactedThinking {
            step_index: 0,
            block_index: 1
        }
    ));
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().expect("应存在终止事件").event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            error: None,
            ..
        }
    ));
    assert!(raw_joined.contains("\"type\":\"redacted_thinking\""));
    for forbidden in [
        "sig_opaque_must_not_leak_001",
        "redacted_opaque_must_not_leak_002",
        "signature",
        "model_completed",
        "\"opaque\"",
        "\"payload\"",
        "\"item_id\"",
        "\"data\"",
    ] {
        assert!(
            !raw_joined.contains(forbidden),
            "流式 DTO 泄露了禁止字段 `{forbidden}`：{raw_joined}"
        );
    }
    (committed_msg_id, committed_created_at, live_finished_at)
}

#[tokio::test]
async fn send_message_streams_ordered_events_and_isolates_thinking_opaque_across_turns() {
    let tmp = temp_dir("multi-turn-opaque");
    let (runtime, _) = make_runtime(&tmp);

    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_thinking_and_text(
            "推理过程文本",
            "sig_opaque_must_not_leak_001",
            "redacted_opaque_must_not_leak_002",
            "第一轮回复",
        )),
        MockReply::sse(anthropic_sse_text("第二轮回复")),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-key-001")),
            false,
        ))
        .await
        .unwrap();

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好，第一句".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();
    let envs1 = cap1.wait_finished().await;
    assert!(
        !cap1.lock_active_at_finish.load(Ordering::SeqCst),
        "run_finished 到达前必须已释放会话锁"
    );
    let raw1 = cap1.raw_jsons.lock().unwrap().join("\n");
    let (committed_id, committed_at, live_finished_at) =
        assert_turn1_stream_events_and_opaque_isolation(
            &envs1,
            &raw1,
            &ack1.session_id,
            &ack1.run_id,
        );

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .expect("读取首轮会话详情失败");
    assert_eq!(detail.messages[0].id, committed_id);
    assert_eq!(detail.messages[0].created_at_ms, committed_at);
    assert_eq!(
        detail.messages[1].created_at_ms, live_finished_at,
        "实时 RunFinished.finished_at_ms 必须与历史投影助手时间毫秒级一致"
    );

    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "继续第二句".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    assert_eq!(ack2.session_id, ack1.session_id);
    assert_ne!(ack2.run_id, ack1.run_id);
    cap2.wait_finished().await;

    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-valid-key-001")
    );
    let body2 = reqs[1].body_json();
    let messages2 = body2["messages"].as_array().unwrap();
    assert_eq!(messages2.len(), 3);
    assert_eq!(messages2[0]["role"], "user");
    assert_eq!(messages2[1]["role"], "assistant");
    let assistant_blocks = messages2[1]["content"].as_array().unwrap();
    assert!(
        assistant_blocks.iter().any(|b| b["type"] == "thinking"
            && b["thinking"] == "推理过程文本"
            && b["signature"] == "sig_opaque_must_not_leak_001"),
        "第 2 轮必须向模型回传带签名的 thinking 块：{assistant_blocks:?}"
    );
    assert!(
        assistant_blocks
            .iter()
            .any(|b| b["type"] == "redacted_thinking"
                && b["data"] == "redacted_opaque_must_not_leak_002"),
        "第 2 轮必须回传 redacted_thinking 块：{assistant_blocks:?}"
    );
}

#[tokio::test]
async fn send_message_allows_immediate_continuation_on_finish_and_supports_bearer_auth() {
    let tmp = temp_dir("immediate-cont-bearer");
    let (runtime, _) = make_runtime(&tmp);

    let (base_url, _recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("第一轮回复")),
        MockReply::sse(anthropic_sse_text("第二轮回复")),
        MockReply::sse(anthropic_sse_text("第三轮立刻续聊")),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-key-001")),
            false,
        ))
        .await
        .unwrap();

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一句".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();
    cap1.wait_finished().await;

    // 收到第 2 轮 run_finished 瞬间立刻唤醒第 3 轮，绝不报 RUN_ALREADY_ACTIVE。
    let turn3_ready = Arc::new(Notify::new());
    let turn3_ready_cb = Arc::clone(&turn3_ready);
    let runtime_cb = Arc::clone(&runtime);
    let lock_leaked_turn2 = Arc::new(AtomicBool::new(false));
    let lock_leaked_turn2_cb = Arc::clone(&lock_leaked_turn2);

    let ch2: Arc<dyn StreamSink> = Arc::new(CallbackSink(move |parsed: ChatStreamEnvelope| {
        if matches!(parsed.event, ChatStreamEvent::RunFinished { .. }) {
            if runtime_cb.is_session_active(&parsed.session_id) {
                lock_leaked_turn2_cb.store(true, Ordering::SeqCst);
            }
            turn3_ready_cb.notify_one();
        }
        Ok(())
    }));

    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "继续第二句".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), turn3_ready.notified())
        .await
        .expect("等待第 2 轮完成超时");
    assert!(!lock_leaked_turn2.load(Ordering::SeqCst));

    let (ch3, cap3) = capture_channel(Some(Arc::clone(&runtime)));
    let ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "立刻第三句".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch3,
        )
        .await
        .expect("收到 run_finished 后立刻续聊不应误报 RUN_ALREADY_ACTIVE");
    assert_eq!(ack3.session_id, ack1.session_id);
    cap3.wait_finished().await;

    // 切换为 Bearer 模式指向新本地端口：发送 Authorization: Bearer 头而非 x-api-key。
    let (bearer_url, bearer_recorded) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("bearer ok"))]).await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            bearer_url,
            AuthModeDto::Bearer,
            Some(SecretString::new("sk-ant-valid-key-001")),
            false,
        ))
        .await
        .unwrap();
    let (ch_bearer, cap_bearer) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证 bearer".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_bearer,
        )
        .await
        .unwrap();
    cap_bearer.wait_finished().await;
    let bearer_reqs = bearer_recorded.lock().unwrap().clone();
    assert_eq!(bearer_reqs.len(), 1);
    assert_eq!(
        bearer_reqs[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-valid-key-001")
    );
    assert!(!bearer_reqs[0].headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn send_message_synchronously_rejects_blank_missing_key_and_credential_faults() {
    let tmp = temp_dir("sync-reject-precheck");
    let (runtime, _) = make_runtime(&tmp);

    // 1. 空消息同步拒绝且无 Channel 事件、不建会话。
    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "   \n ".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect_err("空白消息应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());

    // 2. 已保存服务商但缺失密钥返回 MISSING_API_KEY。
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
    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect_err("缺失密钥应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::MissingApiKey);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());

    // 2b. 钥匙串内仅存纯空白字符串时同步返回 MISSING_API_KEY 且状态视作未配置。
    let blank_driver = Arc::new(MemoryDriver::default());
    let blank_creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-blank",
        Arc::clone(&blank_driver) as Arc<dyn MockCredDriver>,
    ));
    let blank_runtime = Arc::new(
        ChatRuntime::with_components(tmp.path.join("blank-cfg"), blank_creds, no_proxy_client())
            .unwrap(),
    );
    blank_runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    blank_driver
        .set_password(
            "zach-agent-blank",
            &profile_credential_key(TEST_CUSTOM_PROFILE_ID),
            "   \t\n ",
        )
        .unwrap();
    assert!(!blank_runtime.get_runtime_status().await.profiles[0].api_key_configured);
    let (ch_blank, cap_blank) = capture_channel(Some(Arc::clone(&blank_runtime)));
    let err_blank = blank_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_blank,
        )
        .await
        .expect_err("空白密钥条目应同步返回 MISSING_API_KEY");
    assert_eq!(err_blank.code, IpcErrorCode::MissingApiKey);
    assert!(cap_blank.envelopes.lock().unwrap().is_empty());
    assert!(
        blank_runtime
            .storage()
            .list_sessions()
            .await
            .unwrap()
            .is_empty()
    );

    // 3. 钥匙串故障返回 CREDENTIAL_ERROR，不建空会话、不发 run_finished。
    let fault_cfg_dir = tmp.path.join("fault-cfg");
    std::fs::create_dir_all(&fault_cfg_dir).unwrap();
    std::fs::write(
        fault_cfg_dir.join("providers.json"),
        json!({
            "activeProfileId": TEST_CUSTOM_PROFILE_ID,
            "activeModel": TEST_MODEL,
            "profiles": [{
                "id": TEST_CUSTOM_PROFILE_ID,
                "name": TEST_PROFILE_NAME,
                "preset": "anthropic",
                "syncedModels": [],
                "customModels": [TEST_MODEL]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let fault_creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-fault",
        Arc::new(FaultDriver::locked()),
    ));
    let fault_runtime = Arc::new(
        ChatRuntime::with_components(fault_cfg_dir, fault_creds, no_proxy_client()).unwrap(),
    );
    let (ch, cap) = capture_channel(Some(Arc::clone(&fault_runtime)));
    let err = fault_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect_err("钥匙串报错应返回 CREDENTIAL_ERROR");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(
        fault_runtime
            .storage()
            .list_sessions()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn send_message_rejects_missing_session_and_reentry_while_allowing_parallel_sessions() {
    let tmp = temp_dir("sync-reject-reentry");
    let (runtime, _) = make_runtime(&tmp);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![
        gated_text_sse("m1", "半句", Arc::clone(&entered), Arc::clone(&release)),
        MockReply::sse(anthropic_sse_text("独立会话不阻塞")),
    ])
    .await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-reentry")),
            false,
        ))
        .await
        .unwrap();

    // 不存在的 sessionId 返回 INVALID_INPUT。
    let (ch_missing, _) = capture_channel(Some(Arc::clone(&runtime)));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some("nonexistent-session".into()),
                content: "你好".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_missing,
        )
        .await
        .expect_err("不存在的 sessionId 应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    // 同会话并发重入报 RUN_ALREADY_ACTIVE；不同会话互不阻塞。
    let (ch_active, cap_active) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_active = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "慢请求".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_active,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("应已进入挂起流");

    let (ch_reentry, cap_reentry) = capture_channel(Some(Arc::clone(&runtime)));
    let reentry_err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack_active.session_id.clone()),
                content: "重入消息".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_reentry,
        )
        .await
        .expect_err("同会话并发应被拒绝");
    assert_eq!(reentry_err.code, IpcErrorCode::RunAlreadyActive);
    assert!(cap_reentry.envelopes.lock().unwrap().is_empty());

    let (ch_other, cap_other) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_other = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "另一个会话".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_other,
        )
        .await
        .expect("不同会话不应被阻塞");
    assert_ne!(ack_other.session_id, ack_active.session_id);
    cap_other.wait_finished().await;

    release.notify_one();
    cap_active.wait_finished().await;
}

#[tokio::test]
async fn provider_401_and_midstream_drop_emit_single_redacted_failed_terminal() {
    let tmp = temp_dir("provider-errors");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-provider-errors",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_retry_sleeper(Arc::new(NoopRetrySleeper)),
    );

    let midstream_drop_body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_drop\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"截断前\"}}\n\n",
    );
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::error(
            401,
            json!({
                "type": "error",
                "error": {
                    "type": "authentication_error",
                    "message": "bad key sk-ant-leaked-401-99999 Bearer gw_tok_401 x-api-key: raw_401 authorization: auth_401"
                }
            })
            .to_string(),
        ),
        MockReply::MidStreamDrop(midstream_drop_body.into()),
        MockReply::MidStreamDrop(midstream_drop_body.into()),
        MockReply::MidStreamDrop(midstream_drop_body.into()),
        MockReply::MidStreamDrop(midstream_drop_body.into()),
        MockReply::MidStreamDrop(midstream_drop_body.into()),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-leaked-401-99999")),
            false,
        ))
        .await
        .unwrap();

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 401".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();
    let envs1 = cap1.wait_finished().await;
    assert!(!cap1.lock_active_at_finish.load(Ordering::SeqCst));
    assert_eq!(
        envs1
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    let ChatStreamEvent::RunFinished {
        outcome: RunFinishedOutcomeDto::Failed,
        error: Some(err1),
        ..
    } = &envs1.last().unwrap().event
    else {
        panic!("期望 RunFinished(Failed)，实际：{:?}", envs1.last());
    };
    assert_eq!(err1.code, IpcErrorCode::ProviderError);
    assert!(!err1.retryable);
    for leak in [
        "sk-ant-leaked-401-99999",
        "gw_tok_401",
        "raw_401",
        "auth_401",
    ] {
        assert!(
            !err1.message.contains(leak),
            "401 错误泄露 `{leak}`：{err1:?}"
        );
    }

    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发断连".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    let envs2 = cap2.wait_finished().await;
    assert!(!cap2.lock_active_at_finish.load(Ordering::SeqCst));
    assert_eq!(
        envs2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    let ChatStreamEvent::RunFinished {
        outcome: RunFinishedOutcomeDto::Failed,
        error: Some(err2),
        ..
    } = &envs2.last().unwrap().event
    else {
        panic!("期望断连 RunFinished(Failed)，实际：{:?}", envs2.last());
    };
    assert_eq!(err2.code, IpcErrorCode::ProviderError);
    // 401 为 Fatal（1 次请求零重试），中途断流按默认 RetryPolicy 共尝试 5 次（首试 + 4 次重试）并隔离全部残字尝试。
    assert_eq!(recorded.lock().unwrap().len(), 6);
    let msgs2 = runtime
        .storage()
        .load_messages(&ack2.session_id)
        .await
        .unwrap();
    assert_eq!(msgs2.len(), 1, "断流残字不得落盘为持久化 Assistant 消息");
    let traces2 = runtime
        .storage()
        .load_traces(&ack2.session_id)
        .await
        .unwrap();
    assert_eq!(traces2.len(), 1);
    assert_eq!(traces2[0].attempts.len(), 5);
    assert!(
        traces2[0]
            .attempts
            .iter()
            .all(|a| a.status == TraceAttemptStatus::Failed && a.had_partial_output),
        "5 次中途断流尝试均应记录 Failed + had_partial_output=true：{:?}",
        traces2[0].attempts
    );
}

#[tokio::test]
async fn max_steps_exceeded_unlocks_before_single_terminal_event() {
    let tmp = temp_dir("max-steps");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-max-steps",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_max_steps(2),
    );

    let (base_url, _) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_tool_use("toolu_1", "demo_tool", json!({}))),
        MockReply::sse(anthropic_sse_tool_use("toolu_2", "demo_tool", json!({}))),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-max-steps")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "循环工具调用".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    let envs = cap.wait_finished().await;
    assert!(!cap.lock_active_at_finish.load(Ordering::SeqCst));
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().expect("应存在终止事件").event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::MaxStepsExceeded,
            error: None,
            ..
        }
    ));
}
