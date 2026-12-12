use std::fs;
use std::sync::Arc;
use std::time::Duration;

use agent_runtime::{
    ApprovalMode, AuthModeDto, ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode,
    ProtocolKindDto, ProviderPresetIdDto, ReasoningEffortDto, RunFinishedOutcomeDto,
    SendMessageInput, SetActiveModelInput, SetMaxStepsInput, SetReasoningEffortInput,
    SyncProviderModelsInput,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_http_server,
};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    EchoTool, custom_anthropic_profile_input, custom_chat_profile_input, make_runtime, temp_dir,
};

#[tokio::test]
async fn reasoning_effort_max_output_tokens_and_cross_protocol_persistence_rules() {
    let tmp = temp_dir("t030-effort-persist");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t030-persist");
    let (sync_url, _) = spawn_http_server(vec![MockReply::json(
        json!({ "data": [{ "id": "m2" }], "has_more": false, "last_id": "m2" }).to_string(),
    )])
    .await;

    let make_p1 = |name: &str, max_out: Option<u32>, key: Option<&str>| {
        let mut input = custom_anthropic_profile_input(
            "p1",
            name,
            sync_url.clone(),
            AuthModeDto::ApiKey,
            &["m1", "m2"],
            &[],
            key,
        );
        input.max_output_tokens = max_out;
        input.activate = Some(true);
        input.preferred_model = Some("m1".into());
        input
    };

    // 1. 校验 Anthropic maxOutputTokens 边界（0 / 1_000_001 拒绝；None / 1 / 8192 成功）。
    for bad_limit in [0u32, 1_000_001] {
        let input = make_p1("Anthropic 1", Some(bad_limit), Some("sk-ant-t030-1"));
        assert_eq!(
            runtime.save_provider_profile(input).await.unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
    }
    assert!(!tmp.providers_path().exists(), "非法保存不得产生磁盘副作用");

    for good_limit in [None, Some(1), Some(8192)] {
        let st = runtime
            .save_provider_profile(make_p1("Anthropic 1", good_limit, Some("sk-ant-t030-1")))
            .await
            .unwrap();
        assert_eq!(
            st.profiles
                .iter()
                .find(|p| p.id == "p1")
                .unwrap()
                .max_output_tokens,
            good_limit
        );
        assert_eq!(
            st.supported_reasoning_efforts,
            vec![
                ReasoningEffortDto::Low,
                ReasoningEffortDto::Medium,
                ReasoningEffortDto::High,
                ReasoningEffortDto::XHigh,
                ReasoningEffortDto::Max,
            ]
        );
    }

    // 2. 全局推理强度只写 settings.json（不碰 providers.json），拒绝 Off / Minimal。
    let providers_before = fs::read_to_string(tmp.providers_path()).unwrap();
    assert!(!tmp.settings_path().exists());
    let st = runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .unwrap();
    assert_eq!(st.reasoning_effort, Some(ReasoningEffortDto::XHigh));
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before
    );

    let settings_before_invalid = fs::read_to_string(tmp.settings_path()).unwrap();
    for bad_effort in [ReasoningEffortDto::Off, ReasoningEffortDto::Minimal] {
        assert_eq!(
            runtime
                .set_reasoning_effort(SetReasoningEffortInput {
                    effort: Some(bad_effort),
                })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_before_invalid
    );

    // 3. 改名、同步模型或切换协议均不重置全局思考档位；传 None 关闭。
    assert_eq!(
        runtime
            .save_provider_profile(make_p1("Anthropic 改名", Some(8192), None))
            .await
            .unwrap()
            .reasoning_effort,
        Some(ReasoningEffortDto::XHigh)
    );

    let disk_before_sync = fs::read_to_string(tmp.providers_path()).unwrap();
    let synced = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("p1".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: sync_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .unwrap();
    assert_eq!(synced.models, vec!["m2".to_owned()]);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before_sync
    );

    let mut switch_in = custom_chat_profile_input(
        "p-switch",
        "协议切换测试",
        "https://chat.example.com".into(),
        &["m1", "m2"],
        &[],
        Some("sk-switch-1"),
    );
    switch_in.activate = Some(true);
    switch_in.preferred_model = Some("m1".into());
    assert_eq!(
        runtime
            .save_provider_profile(switch_in)
            .await
            .unwrap()
            .reasoning_effort,
        Some(ReasoningEffortDto::XHigh)
    );

    let cleared = runtime
        .set_reasoning_effort(SetReasoningEffortInput { effort: None })
        .await
        .unwrap();
    assert_eq!(cleared.reasoning_effort, None);
}

#[tokio::test]
async fn set_max_steps_enforces_bounds_and_isolates_settings_from_providers() {
    let tmp = temp_dir("t030-max-steps");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t030-steps");

    let mut p1 = custom_anthropic_profile_input(
        "p1",
        "Anthropic 1",
        "https://api.anthropic.com".into(),
        AuthModeDto::ApiKey,
        &["m1"],
        &[],
        Some("sk-ant-steps"),
    );
    p1.activate = Some(true);
    p1.preferred_model = Some("m1".into());
    runtime.save_provider_profile(p1).await.unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput { effort: None })
        .await
        .unwrap();

    let providers_before = fs::read_to_string(tmp.providers_path()).unwrap();
    let settings_before = fs::read_to_string(tmp.settings_path()).unwrap();
    for bad_steps in [0u32, 1001] {
        assert_eq!(
            runtime
                .set_max_steps(SetMaxStepsInput {
                    max_steps: Some(bad_steps),
                })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_before
    );
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before
    );

    for good_steps in [Some(1), Some(1000), None] {
        let st = runtime
            .set_max_steps(SetMaxStepsInput {
                max_steps: good_steps,
            })
            .await
            .unwrap();
        assert_eq!(st.max_steps, good_steps);
        let settings_json: Value =
            serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
        assert_eq!(
            settings_json,
            json!({
                "maxSteps": good_steps,
                "reasoningEffort": null,
                "terminalShell": null,
                "autoCompactEnabled": true,
                "autoCompactThresholdPercent": 85,
                "attachmentRetentionDays": 30
            })
        );
    }
    let settings_after_valid = fs::read_to_string(tmp.settings_path()).unwrap();
    assert_eq!(
        runtime
            .set_max_steps(SetMaxStepsInput {
                max_steps: Some(1001),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_after_valid
    );
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before
    );
}

fn make_echo_runtime(tmp: &crate::common::TempDir, service: &str) -> ChatRuntime {
    let creds = Arc::new(TestCredentialStore::with_driver(
        service,
        Arc::new(MemoryDriver::default()),
    ));
    ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_tools(vec![Arc::new(EchoTool)])
}

#[tokio::test]
async fn send_message_snapshots_effort_and_max_steps_across_mid_run_mutations() {
    let tmp = temp_dir("t030-snap");
    let step1_gate = Arc::new(Notify::new());
    let (snap_url, snap_reqs) = spawn_http_server(vec![
        MockReply::sse_gated(
            anthropic_sse_tool_use("tu_snap_1", "echo_step", json!({})),
            Arc::clone(&step1_gate),
        ),
        MockReply::sse(anthropic_sse_text("旧快照两步完成")),
        MockReply::sse(anthropic_sse_tool_use("tu_limit_1", "echo_step", json!({}))),
    ])
    .await;

    let runtime = make_echo_runtime(&tmp, "zach-agent-t030-snap");
    let mut prof = custom_anthropic_profile_input(
        "ant-snap",
        "Anthropic 快照测试",
        snap_url,
        AuthModeDto::ApiKey,
        &["m1", "m2"],
        &[],
        Some("sk-ant-snap-secret-999"),
    );
    prof.activate = Some(true);
    prof.preferred_model = Some("m1".into());
    runtime.save_provider_profile(prof).await.unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: Some(5) })
        .await
        .unwrap();

    let (ch1, ev1) = capture_channel(None);
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "运行中修改配置".into(),
                workspace_root: None,
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();

    for _ in 0..50 {
        if !snap_reqs.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(snap_reqs.lock().unwrap().len(), 1);
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Max),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: Some(1) })
        .await
        .unwrap();
    step1_gate.notify_one();
    h1.await.unwrap();
    assert!(ev1.snapshot().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    let (ch2, ev2) = capture_channel(None);
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "新快照应命中步数上限 1".into(),
                workspace_root: None,
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    h2.await.unwrap();
    assert!(ev2.snapshot().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::MaxStepsExceeded,
            ..
        }
    )));

    let reqs = snap_reqs.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].body_json()["output_config"]["effort"], "high");
    assert_eq!(reqs[1].body_json()["output_config"]["effort"], "high");
    assert_eq!(reqs[2].body_json()["output_config"]["effort"], "max");
}

#[tokio::test]
async fn send_message_applies_model_effort_and_runs_past_16_steps_when_unbounded() {
    let tmp = temp_dir("t030-unbounded");
    let mut replies = vec![MockReply::sse(anthropic_sse_text("m2-low"))];
    for idx in 0..18 {
        replies.push(MockReply::sse(anthropic_sse_tool_use(
            &format!("tu_u_{idx}"),
            "echo_step",
            json!({}),
        )));
    }
    replies.push(MockReply::sse(anthropic_sse_text("19步完成")));
    let (url, recorded) = spawn_http_server(replies).await;

    let runtime = make_echo_runtime(&tmp, "zach-agent-t030-unbounded");
    let mut prof = custom_anthropic_profile_input(
        "ant-snap",
        "Anthropic 快照测试",
        url,
        AuthModeDto::ApiKey,
        &["m1", "m2"],
        &[],
        Some("sk-ant-snap-secret-999"),
    );
    prof.activate = Some(true);
    prof.preferred_model = Some("m2".into());
    runtime.save_provider_profile(prof).await.unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-snap".into(),
            model: "m2".into(),
        })
        .await
        .unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Low),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: None })
        .await
        .unwrap();

    let (ch3, ev3) = capture_channel(None);
    let (_ack3, h3) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "验证 m2 档位".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch3,
        )
        .await
        .unwrap();
    h3.await.unwrap();
    assert!(ev3.snapshot().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    runtime
        .set_reasoning_effort(SetReasoningEffortInput { effort: None })
        .await
        .unwrap();
    let (ch4, ev4) = capture_channel(None);
    let (_ack4, h4) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "跑满 19 步".into(),
                workspace_root: None,
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch4,
        )
        .await
        .unwrap();
    h4.await.unwrap();
    let envs4 = ev4.snapshot();
    assert!(envs4.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    assert_eq!(
        envs4
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. }))
            .count(),
        19
    );

    let reqs = recorded.lock().unwrap().clone();
    let m2_low = reqs[0].body_json();
    assert_eq!(m2_low["model"], "m2");
    assert_eq!(m2_low["output_config"]["effort"], "low");
    let m2_default = reqs[1].body_json();
    assert!(m2_default.get("output_config").is_none());
    assert!(m2_default.get("thinking").is_none());
}

#[tokio::test]
async fn send_message_surfaces_redacted_provider_400_without_retry() {
    let tmp = temp_dir("t030-400");
    let err_body = json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "message": "effort level xhigh is unsupported for key sk-ant-snap-secret-999"
        }
    })
    .to_string();
    let (err_url, recorded) = spawn_http_server(vec![MockReply::error(400, err_body)]).await;

    let runtime = make_echo_runtime(&tmp, "zach-agent-t030-400");
    let mut prof = custom_anthropic_profile_input(
        "ant-snap",
        "Anthropic 400 测试",
        err_url,
        AuthModeDto::ApiKey,
        &["m2"],
        &[],
        Some("sk-ant-snap-secret-999"),
    );
    prof.activate = Some(true);
    prof.preferred_model = Some("m2".into());
    runtime.save_provider_profile(prof).await.unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .unwrap();

    let (ch, ev) = capture_channel(None);
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "触发上游 400".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    handle.await.unwrap();

    assert_eq!(recorded.lock().unwrap().len(), 1, "上游 400 不得重试");
    let finished_err = ev
        .snapshot()
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::RunFinished {
                outcome: RunFinishedOutcomeDto::Failed,
                error: Some(err),
                ..
            } => Some(err.clone()),
            _ => None,
        })
        .expect("应收到 run_finished(failed) 与结构化错误");
    assert_eq!(finished_err.code, IpcErrorCode::ProviderError);
    assert!(
        finished_err
            .message
            .contains("effort level xhigh is unsupported")
    );
    assert!(
        !finished_err.message.contains("sk-ant-snap-secret-999"),
        "错误消息不得泄露密钥：{}",
        finished_err.message
    );
}
