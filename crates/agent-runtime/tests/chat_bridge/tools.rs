use std::sync::Arc;
use std::time::Duration;

use agent_core::{ToolOutput, ToolOutputChannel, ToolResultContent, TraceStepStatus};
use agent_runtime::{
    CancelRunInput, ChatMessageRoleDto, ChatStreamEvent, RunFinishedOutcomeDto, SendMessageInput,
    SessionIdInput, ToolCallStatusDto, ToolOutputChannelDto, ToolResultContentDto,
    TraceStepStatusDto,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel};

use super::support::{
    ScriptedTool, TOOL_SECRET_OUTPUT, ToolScript, assert_no_tool_secrets, configure_mock,
    make_runtime_with_tool, secret_tool_args, sse_redacted_then_tool_use, temp_dir,
};

#[tokio::test]
async fn mock_tool_run_streams_redacted_tool_events_and_projects_persisted_steps() {
    let tmp = temp_dir("trace-full-chain");
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "read_file",
            script: ToolScript::Output(ToolOutput {
                content: vec![ToolResultContent::Text(format!(
                    "token={TOOL_SECRET_OUTPUT} 内容正常"
                ))],
                is_error: false,
                display_text: None,
            }),
        },
    );
    configure_mock(
        &runtime,
        vec![
            MockReply::sse(sse_redacted_then_tool_use(
                "toolu_019",
                "read_file",
                &secret_tool_args(),
            )),
            MockReply::sse(anthropic_sse_text("读取完成")),
        ],
    )
    .await;

    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "读一下 README".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    let envelopes = captured.wait_finished().await;

    let kinds: Vec<&str> = envelopes
        .iter()
        .filter_map(|e| match &e.event {
            ChatStreamEvent::RedactedThinking { .. } => Some("redacted_thinking"),
            ChatStreamEvent::ModelFinished { .. } => Some("model_finished"),
            ChatStreamEvent::ToolCallStarted { .. } => Some("tool_call_started"),
            ChatStreamEvent::ToolCallFinished { .. } => Some("tool_call_finished"),
            ChatStreamEvent::StepFinished { .. } => Some("step_finished"),
            ChatStreamEvent::RunFinished { .. } => Some("run_finished"),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "redacted_thinking",
            "model_finished",
            "tool_call_started",
            "tool_call_finished",
            "step_finished",
            "model_finished",
            "step_finished",
            "run_finished"
        ]
    );
    let started = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallStarted {
                tool_use_id,
                arguments,
                ..
            } => Some((tool_use_id.clone(), arguments.clone())),
            _ => None,
        })
        .expect("必须下发 tool_call_started");
    assert_eq!(started.0, "toolu_019");
    assert_eq!(started.1["api_key"], "[REDACTED]");
    assert_eq!(started.1["path"], "README.md");
    let finished_text = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished { output, .. } => match &output.content[0] {
                ToolResultContentDto::Text { text } => Some(text.clone()),
                ToolResultContentDto::Image { .. } | ToolResultContentDto::ImageRef { .. } => None,
            },
            _ => None,
        })
        .expect("必须下发 tool_call_finished");
    assert!(finished_text.contains("[REDACTED]") && finished_text.contains("内容正常"));
    assert_no_tool_secrets(&captured.raw_jsons.lock().unwrap().join("\n"));

    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .expect("读取 Trace 失败");
    let ids: Vec<String> = traces.iter().map(|t| t.id.clone()).collect();
    assert_eq!(
        ids,
        vec![
            format!("{}:step:0", ack.run_id),
            format!("{}:step:1", ack.run_id)
        ]
    );
    assert!(
        traces
            .iter()
            .all(|t| t.status == TraceStepStatus::Completed)
    );
    assert_eq!(traces[0].tool_calls[0].arguments["api_key"], "[REDACTED]");

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取会话详情失败");
    assert_eq!(detail.messages.len(), 2);
    let assistant = &detail.messages[1];
    assert_eq!(assistant.role, ChatMessageRoleDto::Assistant);
    assert_eq!(assistant.content, "读取完成");
    assert_eq!(assistant.steps.len(), 2);
    assert_eq!(assistant.steps[0].has_redacted_thinking, Some(true));
    assert_eq!(assistant.steps[0].text, None);
    assert_eq!(assistant.steps[0].tool_calls.len(), 1);
    assert_eq!(
        assistant.steps[0].tool_calls[0].status,
        ToolCallStatusDto::Completed
    );
    assert!(assistant.steps[0].tool_calls[0].duration_ms.is_some());
    assert_eq!(assistant.steps[1].text.as_deref(), Some("读取完成"));
    assert!(assistant.usage.is_some_and(|u| u.input_tokens == 31));
    let detail_raw = serde_json::to_string(&detail).unwrap();
    assert!(!detail_raw.contains("\"role\":\"tool\""));
    assert_no_tool_secrets(&detail_raw);
}

#[tokio::test]
async fn tool_cancel_closes_step_without_extra_step_finished() {
    let tmp = temp_dir("trace-cancel");
    let entered = Arc::new(Notify::new());
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "slow_tool",
            script: ToolScript::HangAfter(Arc::clone(&entered)),
        },
    );
    configure_mock(
        &runtime,
        vec![MockReply::sse(sse_redacted_then_tool_use(
            "toolu_hang",
            "slow_tool",
            &secret_tool_args(),
        ))],
    )
    .await;
    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "跑个慢工具".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("等待工具开始执行超时");
    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id.clone(),
                run_id: Some(ack.run_id.clone()),
            })
            .expect("取消请求失败")
            .accepted
    );
    let envelopes = captured.wait_finished().await;
    assert!(
        !envelopes
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. })),
        "取消路径不得补发 step_finished"
    );
    assert!(matches!(
        envelopes.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    ));
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .expect("读取 Trace 失败");
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .expect("读取详情失败");
    let steps = &detail.messages[1].steps;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].status, TraceStepStatusDto::Cancelled);
    assert_eq!(steps[0].tool_calls[0].status, ToolCallStatusDto::Cancelled);
    assert_eq!(
        detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_no_tool_secrets(&serde_json::to_string(&detail).unwrap());
}

#[tokio::test]
async fn tool_host_failure_closes_step_with_redacted_error() {
    let tmp = temp_dir("trace-tool-error");
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "boom_tool",
            script: ToolScript::HostError("宿主崩溃 sk-ant-api03-HOSTERRSECRET019"),
        },
    );
    configure_mock(
        &runtime,
        vec![MockReply::sse(sse_redacted_then_tool_use(
            "toolu_boom",
            "boom_tool",
            &secret_tool_args(),
        ))],
    )
    .await;
    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "跑个会失败的工具".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    let envelopes = captured.wait_finished().await;
    assert!(
        !envelopes
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. }))
    );
    assert!(matches!(
        envelopes.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .expect("读取 Trace 失败");
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Failed);
    let stored_error = traces[0].error.as_deref().expect("Failed Trace 必带 error");
    assert!(stored_error.contains("宿主崩溃"));
    assert!(!stored_error.contains("HOSTERRSECRET019"));
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .expect("读取详情失败");
    let failed_step = &detail.messages[1].steps[0];
    assert_eq!(failed_step.status, TraceStepStatusDto::Failed);
    assert_eq!(failed_step.tool_calls[0].status, ToolCallStatusDto::Error);
    let raw = serde_json::to_string(&detail).unwrap();
    assert!(!raw.contains("HOSTERRSECRET019"));
    assert_no_tool_secrets(&raw);
}

#[tokio::test]
async fn streaming_tool_emits_redacted_line_deltas_with_contiguous_seq() {
    let tmp = temp_dir("stream-delta-ok");
    let final_output = ToolOutput {
        content: vec![ToolResultContent::Text(
            concat!(
                "exit 0\nstdout:\nrunning tests\nexport API_KEY=sk-ant-api03-BRIDGE_DELTA_SECRET\n",
                "-----BEGIN PRIVATE KEY-----\nMIIE_BRIDGE_PEM_BODY_SECRET\n-----END PRIVATE KEY-----\n",
                "unterminated_tail"
            )
            .into(),
        )],
        is_error: false,
        display_text: None,
    };
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "exec",
            script: ToolScript::StreamThenOutput {
                deltas: vec![
                    (ToolOutputChannel::Stdout, "running tests\nexport API_"),
                    (
                        ToolOutputChannel::Stdout,
                        "KEY=sk-ant-api03-BRIDGE_DELTA_SECRET\n",
                    ),
                    (ToolOutputChannel::Stderr, "warning: check\n"),
                    (ToolOutputChannel::Stdout, "-----BEGIN PRIVATE KEY-----\n"),
                    (ToolOutputChannel::Stdout, "MIIE_BRIDGE_PEM_BODY_SECRET\n"),
                    (ToolOutputChannel::Stdout, "-----END PRIVATE KEY-----\n"),
                    (ToolOutputChannel::Stdout, "unterminated_tail"),
                ],
                output: final_output,
            },
        },
    );
    configure_mock(
        &runtime,
        vec![
            MockReply::sse(sse_redacted_then_tool_use(
                "tu_stream_1",
                "exec",
                &json!({ "command": "cargo test" }),
            )),
            MockReply::sse(anthropic_sse_text("全部完成")),
        ],
    )
    .await;

    let (channel, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行流式命令".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    let envelopes = captured.wait_finished().await;

    let seqs: Vec<u64> = envelopes.iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (0..envelopes.len() as u64).collect::<Vec<_>>(),
        "含 tool_output_delta 的事件流 seq 必须严格连续"
    );

    let started_pos = envelopes
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu_stream_1"))
        .expect("必须存在 tool_call_started");
    let finished_pos = envelopes
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "tu_stream_1"))
        .expect("必须存在 tool_call_finished");
    let delta_entries: Vec<(usize, ToolOutputChannelDto, String)> = envelopes
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| match &e.event {
            ChatStreamEvent::ToolOutputDelta {
                tool_use_id,
                channel,
                text,
                ..
            } if tool_use_id == "tu_stream_1" => Some((idx, *channel, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(delta_entries.len(), 4, "应下发 4 行：{delta_entries:?}");
    for (idx, _, _) in &delta_entries {
        assert!(
            *idx > started_pos && *idx < finished_pos,
            "增量位置越界：{idx}"
        );
    }
    assert_eq!(delta_entries[0].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[0].2, "running tests\n");
    assert_eq!(delta_entries[1].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[1].2, "export API_KEY=[REDACTED]\n");
    assert_eq!(delta_entries[2].1, ToolOutputChannelDto::Stderr);
    assert_eq!(delta_entries[2].2, "warning: check\n");
    assert_eq!(delta_entries[3].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[3].2, "[REDACTED]\n");
    assert!(
        delta_entries
            .iter()
            .all(|(_, _, text)| !text.contains("unterminated_tail")),
        "残行不得通过 tool_output_delta 补发"
    );
    match &envelopes[finished_pos].event {
        ChatStreamEvent::ToolCallFinished { output, .. } => {
            let final_raw = serde_json::to_string(output).unwrap();
            assert!(final_raw.contains("unterminated_tail"));
            assert!(!final_raw.contains("BRIDGE_DELTA_SECRET"));
            assert!(!final_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));
        }
        other => panic!("预期 ToolCallFinished，实际 {other:?}"),
    }
    let all_raw = serde_json::to_string(&envelopes).unwrap();
    assert!(!all_raw.contains("BRIDGE_DELTA_SECRET"));
    assert!(!all_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .unwrap();
    let trace_raw = serde_json::to_string(&traces).unwrap();
    assert!(!trace_raw.contains("BRIDGE_DELTA_SECRET"));
    assert!(!trace_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));
}

#[tokio::test]
async fn streaming_tool_cancel_stops_deltas_and_drops_unterminated_tail() {
    let tmp = temp_dir("stream-delta-cancel");
    let entered = Arc::new(Notify::new());
    let runtime = make_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "exec",
            script: ToolScript::StreamThenHang {
                deltas: vec![
                    (ToolOutputChannel::Stdout, "before-cancel\n"),
                    (ToolOutputChannel::Stdout, "dangling_partial_no_nl"),
                ],
                entered: Arc::clone(&entered),
            },
        },
    );
    configure_mock(
        &runtime,
        vec![MockReply::sse(sse_redacted_then_tool_use(
            "tu_stream_cancel",
            "exec",
            &json!({ "command": "sleep 30" }),
        ))],
    )
    .await;
    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行并取消".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("发起取消测试运行失败");
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("等待工具发出首条增量后挂起超时");
    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id,
                run_id: Some(ack.run_id),
            })
            .unwrap()
            .accepted
    );
    let envs = cap.wait_finished().await;

    let seqs: Vec<u64> = envs.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..envs.len() as u64).collect::<Vec<_>>());
    let start_pos = envs
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu_stream_cancel"))
        .expect("取消路径应有 tool_call_started");
    let end_pos = envs
        .iter()
        .position(|e| {
            matches!(
                e.event,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Cancelled,
                    ..
                }
            )
        })
        .expect("取消路径应以 run_finished(cancelled) 收口");
    assert!(
        !envs
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ToolCallFinished { .. })),
        "取消路径不应发出 tool_call_finished"
    );
    let cancel_deltas: Vec<(usize, String)> = envs
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| match &e.event {
            ChatStreamEvent::ToolOutputDelta {
                tool_use_id, text, ..
            } if tool_use_id == "tu_stream_cancel" => Some((idx, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        cancel_deltas.len(),
        1,
        "取消前只应收到完整行：{cancel_deltas:?}"
    );
    assert!(cancel_deltas[0].0 > start_pos && cancel_deltas[0].0 < end_pos);
    assert_eq!(cancel_deltas[0].1, "before-cancel\n");
}
