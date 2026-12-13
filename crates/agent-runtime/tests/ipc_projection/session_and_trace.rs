use agent_core::{
    AgentEvent, AttachmentOrigin, CancelToken, CompactionDetails, CompactionRecord,
    CompactionTriggerKind, ContentBlock, Message, ProtocolKind, ReasoningOpaque, Role,
    SessionAttachmentRecord, SessionRecord, StopReason, StoredMessage, TokenUsage, Tool,
    ToolCallContext, ToolOutputChannel, ToolProgress, ToolResultContent, TraceStepStatus,
    TraceToolRecord, TraceToolStatus,
};
use agent_runtime::{
    ChatMessageRoleDto, ChatStreamEnvelope, ChatStreamEvent, RunFinishedOutcomeDto,
    SessionAttachmentDto, SessionCostSummaryDto, TokenUsageDto, ToolCallStatusDto,
    ToolOutputChannelDto, TraceStepStatusDto, finish_tool_output_redactor,
    new_tool_output_line_redactor, project_agent_event, project_session_detail,
    project_session_detail_with_attachments, project_session_detail_with_context,
};
use serde_json::{Value, json};
use tool_fs::{EditTool, FsSandboxConfig, TOOL_EDIT, TOOL_WRITE, WriteTool};

use super::support::{
    TraceSpec, assert_no_json_null, plain_session, stored, text_output, trace_from, user_q,
};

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
    let detail = project_session_detail(session, &redact_check_messages(), &[], &[], false);
    assert_eq!(detail.messages.len(), 5);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[0].content, "前置系统问候");
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[2].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[2].content,
        "正在分析配置\n\n已核验完成，未发现异常。"
    );
    assert!(!detail.messages[2].content.contains("思考过程不应混入正文"));

    let fallback = &detail.messages[2].steps;
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].id, "m-a1:step");
    assert_eq!(fallback[0].duration_ms, None);
    assert_eq!(fallback[0].first_token_ms, None);
    assert_eq!(fallback[0].model_duration_ms, None);
    assert_eq!(fallback[0].status, TraceStepStatusDto::Completed);
    assert_eq!(
        fallback[0].thinking_text.as_deref(),
        Some("思考过程不应混入正文")
    );
    assert_eq!(fallback[0].has_redacted_thinking, Some(true));
    assert_eq!(fallback[0].text.as_deref(), Some("正在分析配置"));
    assert_eq!(fallback[0].tool_calls[0].tool_use_id, "tu-secret");
    assert_eq!(fallback[0].tool_calls[0].arguments["api_key"], "[REDACTED]");
    assert_eq!(
        fallback[0].tool_calls[0].status,
        ToolCallStatusDto::Completed
    );
    assert_eq!(fallback[1].id, "m-a2:step");
    assert_eq!(fallback[1].step_index, 1);
    assert_eq!(
        fallback[1].text.as_deref(),
        Some("已核验完成，未发现异常。")
    );
    assert!(detail.messages[2].usage.is_none(), "无 Trace 不合成用量");
    assert_eq!(detail.messages[4].content, "");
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

fn sample_multi_tool_messages(secret_args: &serde_json::Value) -> Vec<StoredMessage> {
    vec![
        user_q("m-u1", 0),
        stored(
            "m-a1",
            1,
            Role::Assistant,
            vec![
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_opaque_002".into(),
                        item_id: None,
                    },
                },
                ContentBlock::Thinking {
                    text: "先读 README".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_opaque_001".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::Text {
                    text: "先检查环境。".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-1".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "README.md" }),
                },
                ContentBlock::ToolUse {
                    id: "tu-2".into(),
                    name: "run_cmd".into(),
                    input: secret_args.clone(),
                },
                ContentBlock::Text {
                    text: "已完成工具读取。".into(),
                },
            ],
        ),
        stored(
            "m-t1",
            2,
            Role::Tool,
            vec![
                ContentBlock::ToolResult {
                    tool_use_id: "tu-1".into(),
                    content: vec![ToolResultContent::Text("# 标题".into())],
                    is_error: false,
                },
                ContentBlock::ToolResult {
                    tool_use_id: "tu-2".into(),
                    content: vec![ToolResultContent::Text(
                        "TOKEN=ghp_GoldenLeak0123456789abcdefABCD".into(),
                    )],
                    is_error: true,
                },
            ],
        ),
        stored(
            "m-a2",
            3,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "配置正常".into(),
            }],
        ),
        user_q("m-u2", 4),
    ]
}

fn sample_multi_tool_traces(secret_args: serde_json::Value) -> Vec<agent_core::TraceEntry> {
    let mut t0 = trace_from(&TraceSpec {
        run: "run-g",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &[],
        created: 10,
    });
    t0.usage = TokenUsage {
        input_tokens: 100,
        output_tokens: 20,
        ..TokenUsage::default()
    };
    t0.cost_micro_usd = Some(700);
    t0.tool_calls = vec![
        TraceToolRecord {
            tool_use_id: "tu-1".into(),
            tool_name: "read_file".into(),
            arguments: json!({ "path": "README.md" }),
            output: text_output("# 标题", false),
            duration_ms: 12,
            status: TraceToolStatus::Completed,
        },
        TraceToolRecord {
            tool_use_id: "tu-2".into(),
            tool_name: "run_cmd".into(),
            arguments: secret_args,
            output: text_output("TOKEN=ghp_GoldenLeak0123456789abcdefABCD", true),
            duration_ms: 30,
            status: TraceToolStatus::Error,
        },
    ];
    let mut t1 = trace_from(&TraceSpec {
        run: "run-g",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 20,
    });
    t1.usage = TokenUsage {
        input_tokens: 150,
        output_tokens: 30,
        ..TokenUsage::default()
    };
    let mut t_fail = trace_from(&TraceSpec {
        run: "run-h",
        turn: 4,
        step: 0,
        status: TraceStepStatus::Failed,
        stop: None,
        tool_use_ids: &[],
        created: 40,
    });
    t_fail.error = Some("上游拒绝 sk-ant-api03-GOLDENSECRET02".into());
    // 故意倒序返回 t1, t0，验证按步序排列与费用汇总。
    vec![t1, t0, t_fail]
}

#[test]
fn project_session_detail_merges_steps_traces_costs_and_redacts_errors() {
    let session = SessionRecord {
        id: "sess-proj".into(),
        title: "多工具与计费".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_733_200_000_000,
        updated_at_ms: 1_733_200_100_000,
        approval_mode: Default::default(),
    };
    let secret_args = json!({ "cmd": "env", "api_key": "sk-ant-api03-GOLDENSECRET01" });
    let messages = sample_multi_tool_messages(&secret_args);
    let traces = sample_multi_tool_traces(secret_args);
    let compactions = vec![CompactionRecord {
        id: "cmp-cost-1".into(),
        session_id: "sess-proj".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "压缩摘要".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 12_000,
            tokens_after: 2_000,
            usage: None,
            cost_micro_usd: Some(550),
            read_files: Vec::new(),
            modified_files: Vec::new(),
            focus_prompt: None,
        },
        created_at_ms: 30,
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
    let assistant = &detail.messages[1];
    assert_eq!(
        assistant.content,
        "先检查环境。\n\n已完成工具读取。\n\n配置正常"
    );
    assert_eq!(assistant.status, Some(RunFinishedOutcomeDto::Completed));
    assert_eq!(
        assistant.usage,
        Some(TokenUsageDto {
            input_tokens: 250,
            output_tokens: 50,
            ..TokenUsageDto::default()
        })
    );
    let step_ids: Vec<&str> = assistant.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(step_ids, vec!["run-g:step:0", "run-g:step:1"]);
    assert_eq!(
        assistant.steps[0].thinking_text.as_deref(),
        Some("先读 README")
    );
    assert_eq!(assistant.steps[0].has_redacted_thinking, Some(true));
    assert_eq!(
        assistant.steps[0].text.as_deref(),
        Some("先检查环境。\n\n已完成工具读取。")
    );
    assert_eq!(
        assistant.steps[0].tool_calls[1].status,
        ToolCallStatusDto::Error
    );
    assert_eq!(assistant.steps[1].text.as_deref(), Some("配置正常"));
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

    let failed = &detail.messages[3];
    assert_eq!(failed.id, "run-h:step:0");
    assert_eq!(failed.status, Some(RunFinishedOutcomeDto::Failed));
    assert_eq!(failed.steps[0].text, None);
    assert!(
        failed.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("上游拒绝")
    );

    let raw = serde_json::to_string(&detail).unwrap();
    for leak in [
        "sk-ant-api03-GOLDENSECRET01",
        "sk-ant-api03-GOLDENSECRET02",
        "ghp_GoldenLeak",
        "redacted_opaque_002",
        "sig_opaque_001",
    ] {
        assert!(!raw.contains(leak), "详情 DTO 泄露 `{leak}`：{raw}");
    }
}

#[test]
fn tool_status_maps_trace_record_status_and_fallback_steps_never_output_cancelled() {
    let tool_use = |id: &str| ContentBlock::ToolUse {
        id: id.into(),
        name: "run_cmd".into(),
        input: json!({}),
    };
    let tool_result = |id: &str, text: &str, is_error: bool| ContentBlock::ToolResult {
        tool_use_id: id.into(),
        content: vec![ToolResultContent::Text(text.into())],
        is_error,
    };
    let messages = vec![
        user_q("u1", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![tool_use("tu-c"), tool_use("tu-e"), tool_use("tu-x")],
        ),
        stored(
            "t1",
            2,
            Role::Tool,
            vec![
                tool_result("tu-c", "ok", true),
                tool_result("tu-e", "bad", false),
                tool_result("tu-x", "工具调用因取消而中止", true),
            ],
        ),
    ];
    let record = |id: &str, is_error: bool, status: TraceToolStatus| TraceToolRecord {
        tool_use_id: id.into(),
        tool_name: "run_cmd".into(),
        arguments: json!({}),
        output: text_output("x", is_error),
        duration_ms: 3,
        status,
    };
    let mut trace = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Cancelled,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &[],
        created: 1,
    });
    trace.model = Some("m".into());
    trace.tool_calls = vec![
        record("tu-c", true, TraceToolStatus::Completed),
        record("tu-e", false, TraceToolStatus::Error),
        record("tu-x", true, TraceToolStatus::Cancelled),
    ];
    let detail = project_session_detail(plain_session(), &messages, &[trace], &[], false);
    let projected: Vec<(&str, ToolCallStatusDto)> = detail.messages[1].steps[0]
        .tool_calls
        .iter()
        .map(|c| (c.tool_use_id.as_str(), c.status))
        .collect();
    assert_eq!(
        projected,
        vec![
            ("tu-c", ToolCallStatusDto::Completed),
            ("tu-e", ToolCallStatusDto::Error),
            ("tu-x", ToolCallStatusDto::Cancelled),
        ]
    );

    // 兜底路径（无 Trace 配对）：只按 ToolResult.is_error 取 completed/error，取消文案也不推断 cancelled。
    let fallback = project_session_detail(plain_session(), &messages, &[], &[], false);
    let fallback_statuses: Vec<(&str, ToolCallStatusDto)> = fallback.messages[1].steps[0]
        .tool_calls
        .iter()
        .map(|c| (c.tool_use_id.as_str(), c.status))
        .collect();
    assert_eq!(
        fallback_statuses,
        vec![
            ("tu-c", ToolCallStatusDto::Error),
            ("tu-e", ToolCallStatusDto::Completed),
            ("tu-x", ToolCallStatusDto::Error),
        ]
    );
}

#[test]
fn project_session_detail_with_attachments_projects_user_image_refs() {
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
                    },
                    ContentBlock::Text {
                        text: "看图".into(),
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
                content: vec![ContentBlock::Text {
                    text: "追问无图".into(),
                }],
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
    assert!(detail.messages[1].attachments.is_empty());
    let json_val = serde_json::to_value(&detail).unwrap();
    assert_no_json_null(&json_val, "sessionDetailWithAttachments");
    assert!(json_val["messages"][0].get("attachments").is_some());
    assert!(json_val["messages"][1].get("attachments").is_none());

    // LRU 删除后仍可从历史 ImageRef 还原用户附件元数据。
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

#[test]
fn line_redactor_strips_split_deltas_and_pem_blocks_across_stream() {
    let mut line_redactor = new_tool_output_line_redactor();
    let chunks = [
        (ToolOutputChannel::Stderr, "export API_"),
        (
            ToolOutputChannel::Stderr,
            "KEY=sk-ant-api03-DELTASECRET02\n",
        ),
        (
            ToolOutputChannel::Stdout,
            "-----BEGIN PRIVATE KEY-----\nMIIE_GOLDEN_PEM_SECRET\n-----END PRIVATE KEY-----\n",
        ),
    ];
    let mut emitted = Vec::new();
    for (seq, (ch, text)) in chunks.into_iter().enumerate() {
        for clean_line in line_redactor.push(("tu-1".to_owned(), ch), text) {
            emitted.push(ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: seq as u64,
                event: ChatStreamEvent::ToolOutputDelta {
                    step_index: 0,
                    tool_use_id: "tu-1".into(),
                    channel: ToolOutputChannelDto::from(ch),
                    text: clean_line,
                },
            });
        }
    }
    finish_tool_output_redactor(&mut line_redactor, "tu-1");
    let raw = serde_json::to_string(&emitted).unwrap();
    assert!(!raw.contains("sk-ant-api03-DELTASECRET02"));
    assert!(!raw.contains("MIIE_GOLDEN_PEM_SECRET"));
    assert!(raw.contains("[REDACTED]"));
}

#[tokio::test]
async fn structured_diff_display_text_from_write_and_edit_redacts_pem_and_crossline_secrets() {
    let ws = std::env::temp_dir().join(format!("zach-rt-diff-redact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).expect("创建临时工作区失败");

    let initial = concat!(
        "header\n",
        "-----BEGIN RSA PRIVATE KEY-----\n",
        "MIIEowIBAAKCAQEASECRET_BODY_1\n",
        "-----END RSA PRIVATE KEY-----\n",
        "status = old\n",
        "{\n  \"password\":\n    \"raw_crossline_secret_alpha\"\n}\n",
    );
    std::fs::write(ws.join("secrets.txt"), initial).expect("写入夹具文件失败");

    let sandbox = FsSandboxConfig::new(&ws);
    let edit_tool = EditTool::new(sandbox.clone()).expect("创建 EditTool 失败");
    let write_tool = WriteTool::new(sandbox).expect("创建 WriteTool 失败");

    let edit_output = edit_tool
        .execute(
            ToolCallContext {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "tu-edit-pem".into(),
                tool_name: TOOL_EDIT.into(),
                arguments: json!({
                    "path": "secrets.txt",
                    "edits": [{ "old": "status = old", "new": "status = new" }]
                }),
            },
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("edit 执行不应返回 CoreError");

    let write_content = concat!(
        "header_updated\n",
        "-----BEGIN RSA PRIVATE KEY-----\n",
        "MIIEowIBAAKCAQEANEW_SECRET_9\n",
        "-----END RSA PRIVATE KEY-----\n",
        "{\n  \"password\":\n    \"raw_crossline_secret_beta\"\n}\n",
    );
    let write_output = write_tool
        .execute(
            ToolCallContext {
                session_id: "s1".into(),
                step_index: 1,
                tool_use_id: "tu-write-pem".into(),
                tool_name: TOOL_WRITE.into(),
                arguments: json!({ "path": "secrets.txt", "content": write_content }),
            },
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("write 执行不应返回 CoreError");

    for (idx, (tool_name, output)) in [(TOOL_EDIT, edit_output), (TOOL_WRITE, write_output)]
        .into_iter()
        .enumerate()
    {
        let projected = project_agent_event(&AgentEvent::ToolCallFinished {
            session_id: "s1".into(),
            step_index: idx as u32,
            tool_use_id: format!("tu-{idx}"),
            tool_name: tool_name.into(),
            output,
            duration_ms: 12,
        })
        .expect("ToolCallFinished 必须投影");

        let ChatStreamEvent::ToolCallFinished { output: dto, .. } = projected else {
            panic!("期望 ToolCallFinished 事件");
        };
        let display_text = dto.display_text.expect("结构化 diff displayText 不应为空");
        for leaked in [
            "MIIEowIBAAKCAQEASECRET_BODY",
            "MIIEowIBAAKCAQEANEW_SECRET_9",
            "raw_crossline_secret_alpha",
            "raw_crossline_secret_beta",
        ] {
            assert!(
                !display_text.contains(leaked),
                "{tool_name} displayText 泄漏凭据 `{leaked}`：{display_text}"
            );
        }
        let parsed: Value = serde_json::from_str(&display_text)
            .expect("经 ToolOutputDto::redacted 脱敏后仍应为合法 JSON");
        assert!(parsed["hunks"].is_array());
    }

    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn list_models_normalization_contract_aligns_with_runtime_validate_model() {
    assert_eq!(
        provider_anthropic::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_chat::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_responses::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );

    let exact_max = "m".repeat(agent_runtime::MAX_MODEL_ID_CHARS);
    let over_max = "m".repeat(agent_runtime::MAX_MODEL_ID_CHARS + 1);
    let samples = [
        "  claude-sonnet-4-5  ",
        "gpt-5",
        "deepseek/deepseek-r1:free",
        "org/model_v2.1-beta",
        exact_max.as_str(),
        over_max.as_str(),
        "",
        "   ",
        "bad\nmodel",
        "bad\tmodel",
        "bad\0model",
    ];

    let mut normalized_all = Vec::new();
    for raw in samples {
        let a = provider_anthropic::normalize_model_id(raw);
        let c = provider_openai_chat::normalize_model_id(raw);
        let r = provider_openai_responses::normalize_model_id(raw);
        assert_eq!(a, c, "Anthropic 与 OpenAI Chat 归一化口径不一致：{raw:?}");
        assert_eq!(
            a, r,
            "Anthropic 与 OpenAI Responses 归一化口径不一致：{raw:?}"
        );
        if let Some(model) = a {
            let validated = agent_runtime::validate_model(&model)
                .expect("任意 list_models 输出项必须通过 validate_model");
            assert_eq!(validated, model);
            normalized_all.push(model);
        } else {
            assert!(
                agent_runtime::validate_model(raw).is_err(),
                "被 list_models 过滤的样本同样应被 validate_model 拒绝：{raw:?}"
            );
        }
    }
    let validated_list = agent_runtime::validate_model_list(&normalized_all)
        .expect("list_models 输出集合必须直接通过 validate_model_list");
    assert_eq!(validated_list, normalized_all);
}
