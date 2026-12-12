use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    BoxFuture, Context, ContextInput, CoreError, PreparedContext, ToolOutput, ToolResultContent,
};
use agent_runtime::{
    ApprovalMode, ChatRuntime, ChatStreamEvent, InMemoryStorage, SendMessageInput,
};

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{ScriptedTool, ToolScript, configure_mock, make_runtime_with_tool, temp_dir};

fn live_progress_two_step_sse() -> Vec<MockReply> {
    let step0 = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_live_0\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":500,\"output_tokens\":2,\"cache_read_input_tokens\":900,\"cache_creation_input_tokens\":100}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_live_0\",\"name\":\"demo_tool\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"k\\\":\\\"v\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":42}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let step1 = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_live_1\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":800,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"先核对工具结果\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"处理完成\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":25}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    vec![MockReply::sse(step0), MockReply::sse(step1)]
}

#[tokio::test]
async fn live_model_progress_emits_start_input_tokens_and_first_token_before_deltas_and_tool_use() {
    let tmp = temp_dir("live-model-progress");
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "demo_tool",
            script: ToolScript::Output(ToolOutput {
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
                display_text: None,
            }),
        },
    );
    configure_mock(&runtime, live_progress_two_step_sse()).await;

    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证实时进度事件".into(),
                workspace_root: None,
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    let envelopes = captured.wait_finished().await;

    let seqs: Vec<u64> = envelopes.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..envelopes.len() as u64).collect::<Vec<_>>());

    let step0_start = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 0,
                    model: Some(m),
                    first_token_ms: None,
                    usage: Some(u),
                } if m == "claude-sonnet-4-5-20250929"
                    && u.input_tokens == Some(1500)
                    && u.cache_read_tokens == Some(900)
                    && u.cache_creation_tokens == Some(100)
                    && u.output_tokens.is_none()
            )
        })
        .expect("第 0 步必须发出流首 ModelProgress");
    let step0_ft = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 0,
                    first_token_ms: Some(_),
                    ..
                }
            )
        })
        .expect("第 0 步仅含 ToolUse 时必须发出首字 ModelProgress");
    let step0_done = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelFinished { step_index: 0, .. }
            )
        })
        .expect("第 0 步必须有 ModelFinished");
    assert!(step0_start < step0_ft && step0_ft < step0_done);

    let step1_ft = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 1,
                    first_token_ms: Some(_),
                    ..
                }
            )
        })
        .expect("第 1 步必须发出首字 ModelProgress");
    let step1_thinking = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ThinkingDelta { step_index: 1, .. }
            )
        })
        .expect("第 1 步必须发出 ThinkingDelta");
    assert!(
        step1_ft < step1_thinking,
        "首字 ModelProgress 必须先于 ThinkingDelta"
    );

    assert!(envelopes.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            usage: Some(u),
            ..
        } if u.output_tokens == Some(42)
    )));
    assert!(envelopes.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ModelProgress {
            step_index: 1,
            usage: Some(u),
            ..
        } if u.output_tokens == Some(25)
    )));

    for raw in captured.raw_jsons.lock().unwrap().iter() {
        assert!(!raw.contains("msg_live_0"), "response_id 不得泄露：{raw}");
        assert!(!raw.contains("msg_live_1"), "response_id 不得泄露：{raw}");
        assert!(!raw.contains("\"usage\":{}"), "禁止空 usage 对象：{raw}");
        assert!(!raw.contains(":null"), "禁止 JSON null：{raw}");
    }
}

struct SlowContext(Duration);

impl Context for SlowContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let delay = self.0;
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            Ok(PreparedContext {
                system: input.system,
                messages: input.history.into_iter().map(|m| m.message).collect(),
                telemetry: agent_core::ContextTelemetry::default(),
            })
        })
    }
}

fn make_slow_context_runtime(tmp: &crate::common::TempDir) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-bridge-test",
        driver,
    ));
    let storage = Arc::new(InMemoryStorage::new());
    Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造带慢上下文的 ChatRuntime 失败")
            .with_storage(storage)
            .with_context(Arc::new(SlowContext(Duration::from_millis(80)))),
    )
}

#[tokio::test]
async fn live_model_progress_hook_excludes_context_prepare_duration_matching_model_finished() {
    let tmp = temp_dir("live-progress-hook-prepare");
    let runtime = make_slow_context_runtime(&tmp);
    configure_mock(&runtime, vec![MockReply::sse(anthropic_sse_text("ok"))]).await;

    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证排除 context.prepare 耗时".into(),
                workspace_root: None,
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    let envelopes = captured.wait_finished().await;

    let progress_ft = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelProgress {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("必须收到首字 ModelProgress");
    let finished_ft = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelFinished {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("必须收到 ModelFinished.first_token_ms");
    let step_duration = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::StepFinished {
                step_index: 0,
                duration_ms,
                ..
            } => Some(*duration_ms),
            _ => None,
        })
        .expect("必须收到 StepFinished.duration_ms");

    assert!(
        step_duration >= 70,
        "整步耗时应含休眠，实际 {step_duration}ms"
    );
    assert!(progress_ft + 40 <= step_duration);
    assert!(progress_ft.abs_diff(finished_ft) <= 20);
}

#[tokio::test]
async fn live_model_progress_and_model_finished_agree_on_empty_and_redacted_first_token() {
    let tmp = temp_dir("live-progress-empty-redacted");
    let runtime = make_slow_context_runtime(&tmp);
    let empty_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":0}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let redacted_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_r\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"enc_body\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    for (label, sse, expected_ft) in [
        ("empty_sse", empty_sse, false),
        ("redacted_sse", redacted_sse, true),
    ] {
        configure_mock(&runtime, vec![MockReply::sse(sse)]).await;
        let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
        let _ = runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: label.into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch,
            )
            .await
            .unwrap();
        let envs = cap.wait_finished().await;
        let has_progress_ft = envs.iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        let has_finished_ft = envs.iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::ModelFinished {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        assert_eq!(
            has_progress_ft, expected_ft,
            "{label} ModelProgress 首字不符"
        );
        assert_eq!(
            has_progress_ft, has_finished_ft,
            "{label} ModelProgress 与 ModelFinished 首字判定漂移"
        );
    }
}
