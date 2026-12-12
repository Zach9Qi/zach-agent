use agent_core::{
    ContentBlock, ProtocolKind, ReasoningOpaque, Role, SessionRecord, StopReason, StoredMessage,
    TokenUsage, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
};
use agent_runtime::{
    RunFinishedOutcomeDto, TokenUsageDto, ToolCallStatusDto, TraceStepStatusDto,
    project_session_detail,
};
use serde_json::{Value, json};

use super::support::{
    TraceSpec, golden_fixture, plain_session, stored, text_output, trace_from, user_q,
};

fn golden_steps_messages(secret_args: &Value) -> Vec<StoredMessage> {
    vec![
        stored(
            "m-u1",
            0,
            Role::User,
            vec![ContentBlock::Text {
                text: "读取配置并总结".into(),
            }],
        ),
        stored(
            "m-a1",
            1,
            Role::Assistant,
            vec![
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_opaque_must_not_leak_002".into(),
                        item_id: None,
                    },
                },
                ContentBlock::Thinking {
                    text: "先读 README".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_opaque_must_not_leak_001".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::Text { text: "".into() },
                ContentBlock::Text {
                    text: "先检查 README 与环境。".into(),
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
        stored(
            "m-u2",
            4,
            Role::User,
            vec![ContentBlock::Text {
                text: "再试一次".into(),
            }],
        ),
        // 第 3 回合：工具执行中被用户停止，发给模型的 ToolResult 仍为 is_error: true。
        stored(
            "m-u3",
            5,
            Role::User,
            vec![ContentBlock::Text {
                text: "构建一下".into(),
            }],
        ),
        stored(
            "m-a3",
            6,
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "tu-3".into(),
                name: "run_cmd".into(),
                input: json!({ "cmd": "cargo build" }),
            }],
        ),
        stored(
            "m-t3",
            7,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-3".into(),
                content: vec![ToolResultContent::Text("工具调用因取消而中止".into())],
                is_error: true,
            }],
        ),
    ]
}

fn golden_steps_traces(secret_args: Value) -> Vec<TraceEntry> {
    vec![
        // 故意倒序传入，验证投影自行按运行与步序排列。
        TraceEntry {
            id: "run-g:step:1".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-g".into(),
            turn_seq: 0,
            step_index: 1,
            status: TraceStepStatus::Completed,
            error: None,
            request_model: Some("claude-sonnet-4-5".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 800,
            first_token_ms: Some(250),
            model_duration_ms: Some(780),
            stop_reason: Some(StopReason::EndTurn),
            usage: TokenUsage {
                input_tokens: 150,
                output_tokens: 30,
                ..TokenUsage::default()
            },
            tool_calls: Vec::new(),
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_200_000_020,
        },
        TraceEntry {
            id: "run-g:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-g".into(),
            turn_seq: 0,
            step_index: 0,
            status: TraceStepStatus::Completed,
            error: None,
            request_model: Some("claude-sonnet-4-5".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 1500,
            first_token_ms: Some(320),
            model_duration_ms: Some(1420),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                ..TokenUsage::default()
            },
            tool_calls: vec![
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
            ],
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_200_000_010,
        },
        TraceEntry {
            id: "run-h:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-h".into(),
            turn_seq: 4,
            step_index: 0,
            status: TraceStepStatus::Failed,
            error: Some("上游拒绝 sk-ant-api03-GOLDENSECRET02".into()),
            request_model: Some("claude-sonnet-4-5".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 50,
            first_token_ms: None,
            model_duration_ms: Some(50),
            stop_reason: None,
            usage: TokenUsage::default(),
            tool_calls: Vec::new(),
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_200_000_040,
        },
        TraceEntry {
            id: "run-i:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-i".into(),
            turn_seq: 5,
            step_index: 0,
            status: TraceStepStatus::Cancelled,
            error: None,
            request_model: Some("claude-sonnet-4-5".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 400,
            first_token_ms: Some(110),
            model_duration_ms: Some(150),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage {
                input_tokens: 80,
                output_tokens: 10,
                ..TokenUsage::default()
            },
            tool_calls: vec![TraceToolRecord {
                tool_use_id: "tu-3".into(),
                tool_name: "run_cmd".into(),
                arguments: json!({ "cmd": "cargo build" }),
                output: text_output("工具调用因取消而中止", true),
                duration_ms: 250,
                status: TraceToolStatus::Cancelled,
            }],
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_200_000_060,
        },
    ]
}

fn golden_steps_inputs() -> (SessionRecord, Vec<StoredMessage>, Vec<TraceEntry>) {
    let session = SessionRecord {
        id: "sess-golden-3".into(),
        title: "多工具时间轴".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_733_200_000_000,
        updated_at_ms: 1_733_200_100_000,
        approval_mode: Default::default(),
    };
    let secret_args = json!({ "cmd": "env", "api_key": "sk-ant-api03-GOLDENSECRET01" });
    let messages = golden_steps_messages(&secret_args);
    let traces = golden_steps_traces(secret_args);
    (session, messages, traces)
}

#[test]
fn session_detail_with_trace_steps_matches_shared_golden_fixture_without_secrets() {
    let golden = golden_fixture();
    let (session, messages, traces) = golden_steps_inputs();
    let detail = project_session_detail(session, &messages, &traces, &[], false);
    let value = serde_json::to_value(&detail).unwrap();
    assert_eq!(value, golden["sessionDetailWithSteps"]);

    let assistant = &detail.messages[1];
    assert_eq!(assistant.id, "m-a1");
    assert_eq!(
        assistant.content,
        "先检查 README 与环境。\n\n已完成工具读取。\n\n配置正常"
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
        Some("先检查 README 与环境。\n\n已完成工具读取。")
    );
    assert_eq!(assistant.steps[0].tool_calls.len(), 2);
    assert_eq!(
        assistant.steps[0].tool_calls[1].status,
        ToolCallStatusDto::Error
    );
    assert_eq!(assistant.steps[1].thinking_text, None);
    assert_eq!(assistant.steps[1].text.as_deref(), Some("配置正常"));

    // 第 2 回合仅有失败 Trace、无 Assistant 消息：以 Trace 标量独立生成步骤并标记失败，省略 text。
    let failed = &detail.messages[3];
    assert_eq!(failed.id, "run-h:step:0");
    assert_eq!(failed.content, "");
    assert_eq!(failed.status, Some(RunFinishedOutcomeDto::Failed));
    assert_eq!(failed.steps[0].status, TraceStepStatusDto::Failed);
    assert_eq!(failed.steps[0].text, None);
    assert!(value["messages"][3]["steps"][0].get("text").is_none());
    assert!(
        failed.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("上游拒绝")
    );

    // 第 3 回合：执行中被停止的工具投影为 cancelled，状态与出参 isError（仍为 true）无关，且无文本时省略 text。
    let cancelled = &detail.messages[5];
    assert_eq!(cancelled.id, "m-a3");
    assert_eq!(cancelled.status, Some(RunFinishedOutcomeDto::Cancelled));
    assert_eq!(cancelled.steps[0].status, TraceStepStatusDto::Cancelled);
    assert_eq!(cancelled.steps[0].text, None);
    assert!(value["messages"][5]["steps"][0].get("text").is_none());
    let cancelled_call = &cancelled.steps[0].tool_calls[0];
    assert_eq!(cancelled_call.status, ToolCallStatusDto::Cancelled);
    assert!(cancelled_call.output.as_ref().is_some_and(|o| o.is_error));
    assert_eq!(
        value["messages"][5]["steps"][0]["toolCalls"][0]["status"],
        json!("cancelled")
    );

    let raw = serde_json::to_string(&detail).unwrap();
    for leak in [
        "sk-ant-api03-GOLDENSECRET01",
        "sk-ant-api03-GOLDENSECRET02",
        "ghp_GoldenLeak",
        "opaque",
        "redacted_opaque_must_not_leak_002",
        "sig_opaque_must_not_leak_001",
        "\"role\":\"tool\"",
    ] {
        assert!(!raw.contains(leak), "详情 DTO 泄露 `{leak}`：{raw}");
    }
}

#[test]
fn tool_status_maps_trace_record_status_and_fallback_steps_never_output_cancelled() {
    // Trace 路径：工具状态只看 TraceToolRecord.status，故意让出参 is_error 与状态相反以证明二者无关。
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
    let wire: Vec<Value> = serde_json::to_value(&detail.messages[1].steps[0].tool_calls)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].clone())
        .collect();
    assert_eq!(
        wire,
        vec![json!("completed"), json!("error"), json!("cancelled")]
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
