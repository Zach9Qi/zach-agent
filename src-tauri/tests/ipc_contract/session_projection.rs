use agent_core::{
    AgentEvent, AttachmentOrigin, CompactionDetails, CompactionRecord, CompactionTriggerKind,
    ContentBlock, Message, ModelResponse, ProtocolKind, ReasoningOpaque, Role,
    SessionAttachmentRecord, SessionRecord, StopReason, StoredMessage, TokenUsage,
    ToolResultContent, TraceEntry, TraceStepStatus,
};
use agent_runtime::{
    ChatMessageDto, ChatMessageRoleDto, ChatStreamEnvelope, DeleteSessionAck, RenameSessionInput,
    SessionAttachmentDto, SessionCostSummaryDto, SessionIdInput, SessionSummaryDto,
    ToolCallStatusDto, TraceStepStatusDto, project_agent_event, project_session_detail,
    project_session_detail_with_attachments, project_session_detail_with_context,
};
use serde_json::json;

use super::support::{assert_no_json_null, golden_fixture};

fn redact_check_msg(
    id: &str,
    seq: u64,
    created_at_ms: i64,
    role: Role,
    content: Vec<ContentBlock>,
) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: "sess-redact-check".into(),
        seq,
        message: Message { role, content },
        created_at_ms,
    }
}

fn redact_check_messages() -> Vec<StoredMessage> {
    vec![
        // 乱序传入以验证按 seq ASC 划分，以及首条 User 前孤立记录归虚拟前置区间。
        redact_check_msg(
            "m-orphan-tool",
            1,
            1002,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "orphan-tu".into(),
                content: vec![ToolResultContent::Text(
                    "orphan ghp_OrphanLeakToken1234567890".into(),
                )],
                is_error: false,
            }],
        ),
        redact_check_msg(
            "m-orphan-asst",
            0,
            1001,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "前置系统问候".into(),
            }],
        ),
        redact_check_msg(
            "m-u1",
            2,
            1010,
            Role::User,
            vec![ContentBlock::Text {
                text: "检查环境变量".into(),
            }],
        ),
        redact_check_msg(
            "m-a1",
            3,
            1020,
            Role::Assistant,
            vec![
                ContentBlock::Thinking {
                    text: "思考过程不应混入正文".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_secret_thinking_opaque_payload_001".into(),
                        item_id: Some("rs_thinking_001".into()),
                    }),
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_secret_redacted_opaque_payload_002".into(),
                        item_id: Some("rs_redacted_002".into()),
                    },
                },
                ContentBlock::ToolUse {
                    id: "tu-secret".into(),
                    name: "shell".into(),
                    input: json!({
                        "cmd": "env",
                        "api_key": "sk-tool-arg-secret-999"
                    }),
                },
                ContentBlock::Text { text: "".into() },
                ContentBlock::Text {
                    text: "正在分析配置".into(),
                },
            ],
        ),
        redact_check_msg(
            "m-t1",
            4,
            1030,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-secret".into(),
                content: vec![ToolResultContent::Text(
                    concat!(
                        "GITHUB_TOKEN=ghp_SecretToken1234567890abcd ",
                        "AWS_KEY=AKIAIOSFODNN7EXAMPLE ",
                        "api_key=raw_inline_api_key_secret ",
                        "password=super_secret_db_pwd ",
                        "DSN=https://dbuser:dbpass999@internal.example.com/prod"
                    )
                    .into(),
                )],
                is_error: false,
            }],
        ),
        redact_check_msg(
            "m-a2",
            5,
            1040,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "已核验完成，未发现异常。".into(),
            }],
        ),
        // 第 2 回合仅含工具交互与思考，无任何 Assistant Text，不输出空助手消息或 tool 消息。
        redact_check_msg(
            "m-u2",
            6,
            1050,
            Role::User,
            vec![ContentBlock::Text {
                text: "只运行工具".into(),
            }],
        ),
        redact_check_msg(
            "m-a3",
            7,
            1060,
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "tu-only".into(),
                name: "read".into(),
                input: json!({ "path": ".env" }),
            }],
        ),
        redact_check_msg(
            "m-t2",
            8,
            1070,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-only".into(),
                content: vec![ToolResultContent::Text(
                    "password=turn2_hidden_secret".into(),
                )],
                is_error: false,
            }],
        ),
    ]
}

#[test]
fn session_dtos_align_with_shared_golden_fixture_and_deny_unknown_fields() {
    let golden = golden_fixture();

    let sid_input: SessionIdInput = serde_json::from_value(golden["sessionIdInput"].clone())
        .expect("黄金 SessionIdInput 应反序列化成功");
    assert_eq!(sid_input.session_id, "sess-golden-1");
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "session_id": "s1" })).is_err(),
        "SessionIdInput 必须拒绝 snake_case"
    );
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "sessionId": "s1", "extra": 1 })).is_err(),
        "SessionIdInput 必须拒绝未知字段"
    );

    let rename_input: RenameSessionInput =
        serde_json::from_value(golden["renameSessionInput"].clone())
            .expect("黄金 RenameSessionInput 应反序列化成功");
    assert_eq!(rename_input.session_id, "sess-golden-1");
    assert_eq!(rename_input.title, "重构存储层契约");
    assert!(
        serde_json::from_value::<RenameSessionInput>(json!({
            "sessionId": "s1",
            "title": "x",
            "extra": true
        }))
        .is_err(),
        "RenameSessionInput 必须拒绝未知字段"
    );

    let summary_with_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
            approval_mode: Default::default(),
        },
        false,
    );
    assert_eq!(
        serde_json::to_value(&summary_with_model).unwrap(),
        golden["sessionSummary"]
    );

    let summary_without_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-2".into(),
            title: "无模型字段旧会话".into(),
            model: None,
            workspace_root: None,
            created_at_ms: 1_733_000_000_000,
            updated_at_ms: 1_733_000_010_000,
            approval_mode: Default::default(),
        },
        true,
    );
    let without_model_val = serde_json::to_value(&summary_without_model).unwrap();
    assert_eq!(without_model_val, golden["sessionSummaryWithoutModel"]);
    assert!(
        without_model_val.get("model").is_none(),
        "model 为 None 时必须省略该键"
    );
    assert!(
        without_model_val.get("workspaceRoot").is_none(),
        "workspaceRoot 为 None 时必须省略该键"
    );
    assert!(
        without_model_val.get("costMicroUsd").is_none(),
        "costMicroUsd 为 None 时必须省略该键"
    );

    let delete_ack = DeleteSessionAck { deleted: true };
    assert_eq!(
        serde_json::to_value(delete_ack).unwrap(),
        golden["deleteSessionAck"]
    );

    let msg = |id: &str, seq: u64, role: Role, text: &str, ts: i64| StoredMessage {
        id: id.into(),
        session_id: "sess-golden-1".into(),
        seq,
        message: Message {
            role,
            content: vec![ContentBlock::Text { text: text.into() }],
        },
        created_at_ms: ts,
    };
    let detail = project_session_detail(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
            approval_mode: Default::default(),
        },
        &[
            msg(
                "m-user-1",
                0,
                Role::User,
                "请总结本次持久化改造",
                1_733_100_010_000,
            ),
            msg(
                "m-asst-1",
                1,
                Role::Assistant,
                "第一段结论",
                1_733_100_020_000,
            ),
            msg(
                "m-asst-2",
                2,
                Role::Assistant,
                "第二段细节",
                1_733_100_030_000,
            ),
        ],
        &[],
        &[],
        false,
    );
    assert_eq!(
        serde_json::to_value(&detail).unwrap(),
        golden["sessionDetail"]
    );
    assert_eq!(
        detail.messages[0],
        ChatMessageDto {
            id: "m-user-1".into(),
            role: ChatMessageRoleDto::User,
            content: "请总结本次持久化改造".into(),
            created_at_ms: 1_733_100_010_000,
            status: None,
            usage: None,
            steps: Vec::new(),
            attachments: Vec::new(),
        }
    );
    // 无 Trace 且无推理/工具块的旧会话：不输出 usage 与 steps 键，保持 T-018 冻结形状。
    let legacy_assistant = serde_json::to_value(&detail.messages[1]).unwrap();
    assert!(legacy_assistant.get("usage").is_none());
    assert!(legacy_assistant.get("steps").is_none());
}

#[test]
fn project_session_detail_excludes_tool_results_opaque_and_all_secret_patterns() {
    let session = SessionRecord {
        id: "sess-redact-check".into(),
        title: "安全投影测试".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1000,
        updated_at_ms: 2000,
        approval_mode: Default::default(),
    };
    let messages = redact_check_messages();

    let detail = project_session_detail(session, &messages, &[], &[], false);
    // T-019：无 Trace 的旧会话中含推理或工具块的 Assistant 合成只读兜底步骤，
    // 仅工具交互的第 2 回合因此输出正文为空、只带步骤的助手消息（仍不输出 tool 消息）。
    assert_eq!(detail.messages.len(), 5);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[0].content, "前置系统问候");
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[1].content, "检查环境变量");
    assert_eq!(detail.messages[2].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[2].content,
        "正在分析配置\n\n已核验完成，未发现异常。"
    );
    assert_eq!(detail.messages[3].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[3].content, "只运行工具");
    assert!(
        !detail.messages[2].content.contains("思考过程不应混入正文"),
        "推理文本只能出现在步骤 thinkingText，绝不混入正文"
    );

    let fallback = &detail.messages[2].steps;
    assert_eq!(
        fallback.len(),
        2,
        "m-a1 合成兜底步骤后 steps 非空，尾部纯文本 m-a2 亦合成兜底步骤承载正文（ADR-0017）"
    );
    assert_eq!(fallback[0].id, "m-a1:step");
    assert_eq!(fallback[0].duration_ms, None);
    assert_eq!(fallback[0].status, TraceStepStatusDto::Completed);
    assert_eq!(
        fallback[0].thinking_text.as_deref(),
        Some("思考过程不应混入正文")
    );
    assert_eq!(fallback[0].has_redacted_thinking, Some(true));
    assert_eq!(fallback[0].text.as_deref(), Some("正在分析配置"));
    assert_eq!(fallback[0].tool_calls.len(), 1);
    assert_eq!(fallback[0].tool_calls[0].tool_use_id, "tu-secret");
    assert_eq!(fallback[0].tool_calls[0].arguments["api_key"], "[REDACTED]");
    assert_eq!(
        fallback[0].tool_calls[0].status,
        ToolCallStatusDto::Completed
    );
    assert_eq!(fallback[1].id, "m-a2:step");
    assert_eq!(fallback[1].step_index, 1);
    assert_eq!(fallback[1].duration_ms, None);
    assert_eq!(fallback[1].status, TraceStepStatusDto::Completed);
    assert_eq!(
        fallback[1].text.as_deref(),
        Some("已核验完成，未发现异常。")
    );
    assert!(fallback[1].tool_calls.is_empty());
    assert!(detail.messages[2].usage.is_none(), "无 Trace 不合成用量");

    assert_eq!(detail.messages[4].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[4].id, "m-a3");
    assert_eq!(detail.messages[4].content, "");
    assert_eq!(detail.messages[4].steps.len(), 1);
    assert_eq!(detail.messages[4].steps[0].tool_calls[0].tool_name, "read");

    let serialized = serde_json::to_string(&detail).expect("序列化 SessionDetailDto 失败");
    for forbidden in [
        "\"role\":\"tool\"",
        "opaque",
        "sig_secret_thinking_opaque_payload_001",
        "enc_secret_redacted_opaque_payload_002",
        "rs_thinking_001",
        "rs_redacted_002",
        "sk-tool-arg-secret-999",
        "ghp_",
        "AKIA",
        "raw_inline_api_key_secret",
        "super_secret_db_pwd",
        "dbuser:dbpass999@",
        "turn2_hidden_secret",
        "orphan ghp_",
        "payload",
        "item_id",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "SessionDetailDto 序列化 JSON 泄露禁止字段 `{forbidden}`：{serialized}"
        );
    }
}

fn billing_golden_traces() -> Vec<TraceEntry> {
    vec![
        TraceEntry {
            id: "run-cost:step:0".into(),
            session_id: "sess-golden-cost".into(),
            run_id: "run-cost".into(),
            turn_seq: 0,
            step_index: 0,
            status: TraceStepStatus::Completed,
            error: None,
            request_model: Some("claude-sonnet-4-5".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 500,
            first_token_ms: Some(100),
            model_duration_ms: Some(450),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage {
                input_tokens: 200,
                output_tokens: 40,
                ..TokenUsage::default()
            },
            tool_calls: Vec::new(),
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: Some(700),
            created_at_ms: 1_733_200_050_000,
        },
        TraceEntry {
            id: "run-cost:step:1".into(),
            session_id: "sess-golden-cost".into(),
            run_id: "run-cost".into(),
            turn_seq: 0,
            step_index: 1,
            status: TraceStepStatus::Completed,
            error: None,
            request_model: Some("unknown-unpriced-model".into()),
            model: Some("unknown-unpriced-model".into()),
            duration_ms: 300,
            first_token_ms: None,
            model_duration_ms: None,
            stop_reason: Some(StopReason::EndTurn),
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 30,
                ..TokenUsage::default()
            },
            tool_calls: Vec::new(),
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_200_100_000,
        },
    ]
}

#[test]
fn billing_golden_dtos_match_shared_fixture_and_omit_none() {
    let golden = golden_fixture();
    let session = SessionRecord {
        id: "sess-golden-cost".into(),
        title: "计费会话样本".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_733_200_000_000,
        updated_at_ms: 1_733_200_200_000,
        approval_mode: Default::default(),
    };
    let summary = SessionSummaryDto::from_record_with_cost(session.clone(), false, Some(1250));
    let summary_val = serde_json::to_value(&summary).unwrap();
    assert_no_json_null(&summary_val, "sessionSummaryWithCost");
    assert_eq!(summary_val, golden["sessionSummaryWithCost"]);

    let messages = vec![
        StoredMessage {
            id: "m-cost-u1".into(),
            session_id: "sess-golden-cost".into(),
            seq: 0,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "汇总费用".into(),
                }],
            },
            created_at_ms: 1_733_200_000_000,
        },
        StoredMessage {
            id: "m-cost-a1".into(),
            session_id: "sess-golden-cost".into(),
            seq: 1,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "完成步骤 0".into(),
                }],
            },
            created_at_ms: 1_733_200_050_000,
        },
        StoredMessage {
            id: "m-cost-a2".into(),
            session_id: "sess-golden-cost".into(),
            seq: 2,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "完成步骤 1".into(),
                }],
            },
            created_at_ms: 1_733_200_100_000,
        },
    ];
    let traces = billing_golden_traces();
    let compactions = vec![CompactionRecord {
        id: "cmp-cost-1".into(),
        session_id: "sess-golden-cost".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "压缩摘要".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 12_000,
            tokens_after: 2_000,
            usage: Some(TokenUsage {
                input_tokens: 150,
                output_tokens: 20,
                ..TokenUsage::default()
            }),
            cost_micro_usd: Some(550),
            read_files: Vec::new(),
            modified_files: Vec::new(),
            focus_prompt: None,
        },
        created_at_ms: 1_733_200_150_000,
    }];
    let detail = project_session_detail_with_context(
        session,
        &messages,
        &traces,
        &[],
        &compactions,
        None,
        false,
    );
    assert_eq!(
        detail.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 1250,
            priced_steps: 1,
            unpriced_steps: 1,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );
    let detail_val = serde_json::to_value(&detail).unwrap();
    assert_no_json_null(&detail_val, "sessionDetailWithCost");
    assert_eq!(detail_val, golden["sessionDetailWithCost"]);
}

#[test]
fn billing_golden_stream_events_match_fixture_and_preserve_zero() {
    let golden = golden_fixture();
    let events = [
        AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: None,
                model: Some("claude-sonnet-4-5".into()),
                content: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage {
                    input_tokens: 200,
                    output_tokens: 40,
                    ..TokenUsage::default()
                },
            },
            model: Some("claude-sonnet-4-5".into()),
            first_token_ms: None,
            model_duration_ms: 450,
            cost_micro_usd: Some(700),
        },
        AgentEvent::StepFinished {
            session_id: "s1".into(),
            step_index: 0,
            duration_ms: 500,
            first_token_ms: None,
            model_duration_ms: Some(450),
            usage: TokenUsage {
                input_tokens: 200,
                output_tokens: 40,
                ..TokenUsage::default()
            },
            stop_reason: Some(StopReason::EndTurn),
            model: Some("claude-sonnet-4-5".into()),
            cost_micro_usd: Some(700),
        },
        AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 1,
            response: ModelResponse {
                id: None,
                model: Some("free-model".into()),
                content: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage {
                    input_tokens: 50,
                    output_tokens: 10,
                    ..TokenUsage::default()
                },
            },
            model: Some("free-model".into()),
            first_token_ms: None,
            model_duration_ms: 100,
            cost_micro_usd: Some(0),
        },
        AgentEvent::StepFinished {
            session_id: "s1".into(),
            step_index: 1,
            duration_ms: 120,
            first_token_ms: None,
            model_duration_ms: Some(100),
            usage: TokenUsage {
                input_tokens: 50,
                output_tokens: 10,
                ..TokenUsage::default()
            },
            stop_reason: Some(StopReason::EndTurn),
            model: Some("free-model".into()),
            cost_micro_usd: Some(0),
        },
    ];
    let envelopes: Vec<ChatStreamEnvelope> = events
        .iter()
        .enumerate()
        .map(|(seq, ev)| ChatStreamEnvelope {
            session_id: "s1".into(),
            run_id: "r-bill".into(),
            seq: seq as u64,
            event: project_agent_event(ev).expect("计费流事件必须投影"),
        })
        .collect();
    let envelopes_val = serde_json::to_value(&envelopes).unwrap();
    assert_no_json_null(&envelopes_val, "billedStreamEvents");
    assert_eq!(envelopes_val, golden["billedStreamEvents"]);
}

#[test]
fn project_session_detail_with_attachments_projects_only_new_image_refs() {
    let session = SessionRecord {
        id: "s-img".into(),
        title: "图片投影".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1000,
        updated_at_ms: 3000,
        approval_mode: Default::default(),
    };
    let messages = vec![
        StoredMessage {
            id: "s-img:msg:0".into(),
            session_id: "s-img".into(),
            seq: 0,
            message: Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        attachment_id: "att-1".into(),
                        seq_no: 1,
                        filename: "chart.png".into(),
                        media_type: "image/png".into(),
                        byte_size: 1024,
                        width: 640,
                        height: 480,
                        reattached: false,
                    },
                    ContentBlock::Text {
                        text: "看这张图".into(),
                    },
                ],
            },
            created_at_ms: 1100,
        },
        StoredMessage {
            id: "s-img:msg:1".into(),
            session_id: "s-img".into(),
            seq: 1,
            message: Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        attachment_id: "att-1".into(),
                        seq_no: 1,
                        filename: "chart.png".into(),
                        media_type: "image/png".into(),
                        byte_size: 1024,
                        width: 640,
                        height: 480,
                        reattached: true,
                    },
                    ContentBlock::Text {
                        text: "再追问图一".into(),
                    },
                ],
            },
            created_at_ms: 2100,
        },
    ];
    let records = vec![SessionAttachmentRecord {
        id: "att-1".into(),
        session_id: "s-img".into(),
        origin: AttachmentOrigin::User,
        seq_no: Some(1),
        message_seq: 0,
        sha256: "deadbeef".into(),
        filename: "chart.png".into(),
        media_type: "image/png".into(),
        byte_size: 1024,
        width: 640,
        height: 480,
        created_at_ms: 1100,
    }];
    let detail = project_session_detail_with_attachments(
        session.clone(),
        &messages,
        &[],
        &[],
        &[],
        None,
        &records,
        false,
    );
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(
        detail.messages[0].attachments,
        vec![SessionAttachmentDto {
            id: "att-1".into(),
            seq_no: 1,
            message_seq: 0,
            filename: "chart.png".into(),
            media_type: "image/png".into(),
            byte_size: 1024,
            width: 640,
            height: 480,
            created_at_ms: 1100,
        }]
    );
    assert!(
        detail.messages[1].attachments.is_empty(),
        "reattached=true 的自动回注引用不得投影到 ChatMessageDto.attachments"
    );
    let json_val = serde_json::to_value(&detail).unwrap();
    assert_no_json_null(&json_val, "sessionDetailWithAttachments");
    assert!(json_val["messages"][0].get("attachments").is_some());
    assert!(json_val["messages"][1].get("attachments").is_none());

    // 当 LRU 删除 session_attachments 行后（records 为空），仍从历史 ImageRef 还原用户附件元数据。
    let detail_after_lru = project_session_detail_with_attachments(
        session,
        &messages,
        &[],
        &[],
        &[],
        None,
        &[],
        false,
    );
    assert_eq!(
        detail_after_lru.messages[0].attachments,
        detail.messages[0].attachments
    );
}
