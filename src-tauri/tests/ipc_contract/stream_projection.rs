use agent_core::{
    AgentEvent, ContentBlock, ImageSource, ModelResponse, ModelStreamEvent, PartialUsage,
    ProtocolKind, ReasoningOpaque, Role, StopReason, StreamBlockKind, TokenUsage, ToolOutput,
    ToolOutputChannel, ToolResultContent,
};
use agent_runtime::{
    ChatStreamEnvelope, ChatStreamEvent, RunFinishedOutcomeDto, StopReasonDto, TokenUsageDto,
    ToolOutputChannelDto, ToolOutputDto, ToolResultContentDto, TraceStepDto, TraceStepStatusDto,
    finish_tool_output_redactor, new_tool_output_line_redactor, project_agent_event,
    project_session_detail,
};
use serde_json::{Value, json};

use super::support::{
    assert_no_empty_usage_object, assert_no_json_null, golden_fixture, plain_session, stored,
    user_q,
};

fn golden_stream_model_events() -> Vec<AgentEvent> {
    vec![
        AgentEvent::StepStarted {
            session_id: "s1".into(),
            step_index: 0,
            model: Some("claude-sonnet-4-5".into()),
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::MessageStart {
                response_id: Some("msg_secret_id_must_not_leak".into()),
                model: Some("claude-sonnet-4-5-20250929".into()),
                usage: Some(PartialUsage {
                    input_tokens: Some(12),
                    output_tokens: Some(1),
                    cache_read_tokens: Some(4),
                    cache_creation_tokens: Some(2),
                    reasoning_tokens: Some(9),
                    total_tokens: Some(21),
                }),
            },
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::BlockStart {
                index: 1,
                kind: StreamBlockKind::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_opaque_must_not_leak_002".into(),
                        item_id: Some("item_must_not_leak".into()),
                    },
                },
            },
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::Other("custom sk-ant-api03-DELTASTOP".into())),
                usage: Some(PartialUsage {
                    output_tokens: Some(34),
                    ..PartialUsage::default()
                }),
            },
        },
        AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: Some("msg_secret_id".into()),
                model: Some("claude-sonnet-4-5-20250929".into()),
                content: vec![
                    ContentBlock::Thinking {
                        text: "绝密思考 sk-ant-api03-THINKSECRET".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_opaque_must_not_leak_003".into(),
                            item_id: Some("item_thinking_secret".into()),
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_payload_must_not_leak_004".into(),
                            item_id: Some("item_redacted_secret".into()),
                        },
                    },
                    ContentBlock::Text {
                        text: "不应泄露进 model_finished 的正文".into(),
                    },
                ],
                stop_reason: StopReason::Other("custom sk-ant-api03-STOPSECRET99".into()),
                usage: TokenUsage {
                    input_tokens: 12,
                    output_tokens: 34,
                    ..TokenUsage::default()
                },
            },
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: Some(240),
            model_duration_ms: 1180,
            cost_micro_usd: None,
        },
    ]
}

fn golden_stream_tool_and_step_events() -> Vec<AgentEvent> {
    let secret_args = json!({
        "path": "README.md",
        "api_key": "sk-ant-api03-STREAMSECRET01",
        "url": "https://user:pw@example.com/x?token=abc"
    });
    vec![
        AgentEvent::ToolCallStarted {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            tool_name: "read_file".into(),
            arguments: secret_args,
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stdout,
            text: "running 2 tests\n".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stderr,
            text: "export API_".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stderr,
            text: "KEY=sk-ant-api03-DELTASECRET02\n".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stdout,
            text:
                "-----BEGIN PRIVATE KEY-----\nMIIE_GOLDEN_PEM_SECRET\n-----END PRIVATE KEY-----\n"
                    .into(),
        },
        AgentEvent::ToolCallFinished {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            tool_name: "read_file".into(),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Text("ghp_StreamLeak0123456789abcdefABCD".into()),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@img.example.com/a.png?X-Amz-Signature=sig".into(),
                    }),
                ],
                is_error: true,
                display_text: None,
            },
            duration_ms: 42,
        },
        AgentEvent::StepFinished {
            session_id: "s1".into(),
            step_index: 0,
            duration_ms: 1234,
            first_token_ms: Some(240),
            model_duration_ms: Some(1180),
            usage: TokenUsage {
                input_tokens: 12,
                output_tokens: 34,
                ..TokenUsage::default()
            },
            stop_reason: Some(StopReason::Other("custom".into())),
            model: Some("claude-sonnet-4-5-20250929".into()),
            cost_micro_usd: None,
        },
    ]
}

#[test]
fn stream_projection_redacts_tool_payloads_and_strips_redacted_thinking_ciphertext() {
    let golden = golden_fixture();
    let mut events = golden_stream_model_events();
    events.extend(golden_stream_tool_and_step_events());

    let mut line_redactor = new_tool_output_line_redactor();
    let mut seq: u64 = 0;
    let mut projected: Vec<Value> = Vec::new();
    for event in &events {
        match event {
            AgentEvent::ToolOutputDelta {
                step_index,
                tool_use_id,
                channel,
                text,
                ..
            } => {
                for clean_line in line_redactor.push((tool_use_id.clone(), *channel), text) {
                    let envelope = ChatStreamEnvelope {
                        session_id: "s1".into(),
                        run_id: "r1".into(),
                        seq,
                        event: ChatStreamEvent::ToolOutputDelta {
                            step_index: *step_index,
                            tool_use_id: tool_use_id.clone(),
                            channel: ToolOutputChannelDto::from(*channel),
                            text: clean_line,
                        },
                    };
                    seq += 1;
                    projected.push(serde_json::to_value(envelope).unwrap());
                }
            }
            _ => {
                if let AgentEvent::ToolCallFinished { tool_use_id, .. } = event {
                    finish_tool_output_redactor(&mut line_redactor, tool_use_id);
                }
                let envelope = ChatStreamEnvelope {
                    session_id: "s1".into(),
                    run_id: "r1".into(),
                    seq,
                    event: project_agent_event(event).expect("T-019 事件必须投影"),
                };
                seq += 1;
                projected.push(serde_json::to_value(envelope).unwrap());
            }
        }
    }
    assert_eq!(Value::Array(projected.clone()), golden["streamEvents"]);

    // model_progress（含 firstTokenMs）黄金样本双向序列化一致且零 null、零空 usage。
    let first_token_progress = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 2,
        event: ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: Some(240),
            usage: None,
        },
    };
    let first_token_val = serde_json::to_value(&first_token_progress).unwrap();
    assert_eq!(first_token_val, golden["modelProgressFirstToken"]);
    assert_no_json_null(&first_token_val, "modelProgressFirstToken");
    assert_no_empty_usage_object(&first_token_val, "modelProgressFirstToken");

    // redacted_thinking 信封只含位置字段，任何结构化密文键都不得出现。
    let keys: Vec<&str> = projected[2]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "blockIndex",
            "runId",
            "seq",
            "sessionId",
            "stepIndex",
            "type"
        ]
    );
    let raw = serde_json::to_string(&projected).unwrap();
    for leak in [
        "\"opaque\"",
        "\"payload\"",
        "\"item_id\"",
        "\"data\"",
        "\"signature\"",
        "\"responseId\"",
        "\"response_id\"",
        "msg_secret_id_must_not_leak",
        "DELTASTOP",
        "redacted_opaque_must_not_leak_002",
        "sig_opaque_must_not_leak_003",
        "enc_payload_must_not_leak_004",
        "item_must_not_leak",
        "item_thinking_secret",
        "item_redacted_secret",
        "不应泄露进 model_finished 的正文",
        "THINKSECRET",
        "STOPSECRET99",
        "sk-ant-api03-STREAMSECRET01",
        "sk-ant-api03-DELTASECRET02",
        "MIIE_GOLDEN_PEM_SECRET",
        "user:pw@",
        "ghp_StreamLeak",
        "u:p@",
        "X-Amz-Signature=sig",
    ] {
        assert!(!raw.contains(leak), "流事件泄露 `{leak}`：{raw}");
    }

    let finished: ChatStreamEnvelope = serde_json::from_value(projected[9].clone()).unwrap();
    match finished.event {
        ChatStreamEvent::ToolCallFinished {
            output:
                ToolOutputDto {
                    is_error,
                    content,
                    display_text,
                },
            duration_ms,
            ..
        } => {
            assert!(is_error);
            assert_eq!(duration_ms, 42);
            assert_eq!(display_text, None);
            assert!(
                matches!(&content[0], ToolResultContentDto::Text { text } if text.contains("[REDACTED]"))
            );
        }
        other => panic!("预期 tool_call_finished，实际 {other:?}"),
    }

    // T-033：AgentEvent::ToolOutputDelta 须经 T-034 行缓冲脱敏后才能出 Rust，project_agent_event 显式返回 None。
    for channel in [ToolOutputChannel::Stdout, ToolOutputChannel::Stderr] {
        let delta_event = AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel,
            text: "partial output\n".into(),
        };
        assert_eq!(
            project_agent_event(&delta_event),
            None,
            "ToolOutputDelta 未经行缓冲脱敏前不得直接经 project_agent_event 下发"
        );
    }
    assert_eq!(
        serde_json::to_value(StopReasonDto::Other("x".into())).unwrap(),
        json!({ "kind": "other", "value": "x" })
    );
}

#[test]
fn chat_stream_events_and_trace_step_dto_omit_none_without_json_null() {
    // 全量含 None 字段的 ChatStreamEvent 与 TraceStepDto 序列化结果递归不含 Value::Null 与空 "usage": {}（ADR-0018/0019）。
    let none_events = vec![
        ChatStreamEvent::StepStarted {
            step_index: 0,
            model: None,
        },
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: None,
            usage: None,
        },
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: None,
            first_token_ms: None,
            model_duration_ms: 42,
            usage: TokenUsageDto::default(),
            stop_reason: None,
            cost_micro_usd: None,
        },
        ChatStreamEvent::StepFinished {
            step_index: 0,
            duration_ms: 42,
            first_token_ms: None,
            model_duration_ms: None,
            usage: TokenUsageDto::default(),
            stop_reason: None,
            model: None,
            cost_micro_usd: None,
        },
        ChatStreamEvent::ApprovalResolved {
            step_index: 0,
            tool_use_id: "tu-1".into(),
            approved: true,
            reason: None,
        },
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            usage: TokenUsageDto::default(),
            finished_at_ms: 1_733_100_030_000,
            error: None,
        },
    ];
    for (idx, event) in none_events.into_iter().enumerate() {
        let envelope = ChatStreamEnvelope {
            session_id: "s1".into(),
            run_id: "r1".into(),
            seq: idx as u64,
            event,
        };
        let val = serde_json::to_value(&envelope).unwrap();
        assert_no_json_null(&val, &format!("none_events[{idx}]"));
        assert_no_empty_usage_object(&val, &format!("none_events[{idx}]"));
        assert!(val.get("model").is_none());
        assert!(val.get("firstTokenMs").is_none());
        assert!(val.get("stopReason").is_none());
    }

    let empty_step = TraceStepDto {
        id: "m1:step".into(),
        step_index: 0,
        model: None,
        duration_ms: None,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: None,
        usage: None,
        cost_micro_usd: None,
        thinking_text: None,
        has_redacted_thinking: None,
        text: None,
        tool_calls: Vec::new(),
        error: None,
        status: TraceStepStatusDto::Completed,
    };
    let empty_step_val = serde_json::to_value(&empty_step).unwrap();
    assert_no_json_null(&empty_step_val, "empty_step");
    for omitted in [
        "model",
        "durationMs",
        "firstTokenMs",
        "modelDurationMs",
        "stopReason",
        "usage",
        "costMicroUsd",
        "thinkingText",
        "hasRedactedThinking",
        "text",
        "error",
    ] {
        assert!(
            empty_step_val.get(omitted).is_none(),
            "TraceStepDto None 字段 `{omitted}` 必须省略"
        );
    }
}

#[test]
fn model_completed_projection_preserves_model_priority_and_omits_fallback_timings() {
    // 1. project_agent_event 投影 ModelCompleted 时优先取权威 model（透传 before_model 改模），
    //    上游 response.model 为 None/空白时不丢失；两者皆空白时省略 model 键。
    let make_completed =
        |effective: Option<&str>, resp_model: Option<&str>| AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: None,
                model: resp_model.map(str::to_owned),
                content: vec![ContentBlock::Text {
                    text: "正文不进 model_finished".into(),
                }],
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..TokenUsage::default()
                },
            },
            model: effective.map(str::to_owned),
            first_token_ms: None,
            model_duration_ms: 88,
            cost_micro_usd: None,
        };

    let rewritten = project_agent_event(&make_completed(Some("gpt-4o-mini"), None))
        .expect("ModelCompleted 必须投影为 ModelFinished");
    assert_eq!(
        rewritten,
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            model_duration_ms: 88,
            usage: TokenUsageDto {
                input_tokens: 10,
                output_tokens: 5,
                ..TokenUsageDto::default()
            },
            stop_reason: Some(StopReasonDto::EndTurn),
            cost_micro_usd: None,
        }
    );
    let rewritten_val = serde_json::to_value(&rewritten).unwrap();
    assert_no_json_null(&rewritten_val, "rewritten_model_finished");
    assert!(rewritten_val.get("content").is_none());
    assert!(rewritten_val.get("firstTokenMs").is_none());

    let fallback_resp =
        project_agent_event(&make_completed(Some("   "), Some("claude-sonnet-4-5")))
            .expect("空白 effective model 应回退到非空白 response.model");
    assert!(matches!(
        fallback_resp,
        ChatStreamEvent::ModelFinished { model: Some(ref m), .. } if m == "claude-sonnet-4-5"
    ));

    let both_blank = project_agent_event(&make_completed(Some("  "), Some("")))
        .expect("全空白模型仍应产出 ModelFinished 且省略 model");
    let both_blank_val = serde_json::to_value(&both_blank).unwrap();
    assert_no_json_null(&both_blank_val, "both_blank_model_finished");
    assert!(both_blank_val.get("model").is_none());

    // 2. fallback_step（无 Trace 兜底步）必须将 first_token_ms / model_duration_ms 置为 None 并省略。
    let detail_fallback = project_session_detail(
        plain_session(),
        &[
            user_q("u-fb", 0),
            stored(
                "a-fb",
                1,
                Role::Assistant,
                vec![ContentBlock::Thinking {
                    text: "仅消息落盘".into(),
                    opaque: None,
                }],
            ),
        ],
        &[],
        &[],
        false,
    );
    let fb_step = &detail_fallback.messages[1].steps[0];
    assert_eq!(fb_step.first_token_ms, None);
    assert_eq!(fb_step.model_duration_ms, None);
    let fb_val = serde_json::to_value(fb_step).unwrap();
    assert_no_json_null(&fb_val, "fallback_step");

    // 3. ToolCallFinished 中的 ToolImageRef（LocalFile / Attachment）投影不泄露路径与 null。
    let img_ref_event = AgentEvent::ToolCallFinished {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-img".into(),
        tool_name: "read".into(),
        output: ToolOutput {
            content: vec![ToolResultContent::ImageRef(
                agent_core::ToolImageRef::LocalFile {
                    path: "/host/abs/secret/pic.png".into(),
                    display_path: "pic.png".into(),
                    media_type: "image/png".into(),
                    width: 10,
                    height: 20,
                    byte_size: 128,
                },
            )],
            is_error: false,
            display_text: None,
        },
        duration_ms: 5,
    };
    let projected_ref = serde_json::to_value(project_agent_event(&img_ref_event).unwrap()).unwrap();
    assert_no_json_null(&projected_ref, "tool_call_finished_image_ref");
    assert!(!projected_ref.to_string().contains("/host/abs/secret"));
    assert_eq!(
        projected_ref["output"]["content"][0]["imageRef"]["kind"],
        "local_file"
    );
}
