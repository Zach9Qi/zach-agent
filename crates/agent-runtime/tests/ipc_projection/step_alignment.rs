use agent_core::{
    ContentBlock, Role, RunOutcome, StopReason, StoredMessage, TokenUsage, ToolResultContent,
    TraceAttemptRecord, TraceAttemptStatus, TraceEntry, TraceStepStatus, TraceToolRecord,
    TraceToolStatus, TurnOutcomeRecord,
};
use agent_runtime::{
    ChatMessageRoleDto, RunFinishedOutcomeDto, ToolResultContentDto, TraceAttemptStatusDto,
    TraceStepStatusDto, is_session_resumable, project_session_detail,
};
use serde_json::json;

use super::support::{
    TraceSpec, plain_session, retry_messages_with_reasoning, stored, text_output, trace_from,
    user_q,
};

fn step_text_projection_messages(example_text: &str) -> Vec<StoredMessage> {
    vec![
        user_q("u0", 0),
        stored(
            "a0",
            1,
            Role::Assistant,
            vec![
                ContentBlock::Thinking {
                    text: "排查 sk-ant-api03-THINKINGSECRET99".into(),
                    opaque: None,
                },
                ContentBlock::Text { text: "".into() },
                ContentBlock::Text {
                    text: "第一段".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-1".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "a.rs", "api_key": "sk-ant-api03-ARGSECRET99" }),
                },
                ContentBlock::Text {
                    text: "第二段".into(),
                },
            ],
        ),
        stored(
            "t0",
            2,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-1".into(),
                content: vec![ToolResultContent::Text(
                    "ghp_ToolResultLeak0123456789abcdefAB".into(),
                )],
                is_error: false,
            }],
        ),
        stored(
            "a1",
            3,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: example_text.into(),
            }],
        ),
        // 回合 2：单步纯文本问答（带 TraceEntry）。
        user_q("u1", 4),
        stored(
            "a2",
            5,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "答案".into(),
            }],
        ),
        // 回合 3：首跑未落盘失败（工具不匹配 + stop=None）后同回合重试成功，失败步不得偷取正文。
        user_q("u2", 6),
        stored(
            "a3",
            7,
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "重试中执行工具".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-retry".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "b.rs" }),
                },
            ],
        ),
        stored(
            "t3",
            8,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-retry".into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
        stored(
            "a4",
            9,
            Role::Assistant,
            vec![ContentBlock::Text { text: "".into() }],
        ),
    ]
}

fn step_text_projection_traces() -> Vec<TraceEntry> {
    let mut t0_trace = trace_from(&TraceSpec {
        run: "r1",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &[],
        created: 10,
    });
    t0_trace.tool_calls = vec![TraceToolRecord {
        tool_use_id: "tu-1".into(),
        tool_name: "read_file".into(),
        arguments: json!({ "path": "a.rs", "api_key": "sk-ant-api03-ARGSECRET99" }),
        output: text_output("ghp_ToolResultLeak0123456789abcdefAB", false),
        duration_ms: 5,
        status: TraceToolStatus::Completed,
    }];
    let mut retry_fail_none = trace_from(&TraceSpec {
        run: "r3-a",
        turn: 6,
        step: 0,
        status: TraceStepStatus::Failed,
        stop: None,
        tool_use_ids: &[],
        created: 40,
    });
    retry_fail_none.error = Some("拒绝 sk-ant-api03-ERRSECRET99".into());

    vec![
        t0_trace,
        trace_from(&TraceSpec {
            run: "r1",
            turn: 0,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 20,
        }),
        trace_from(&TraceSpec {
            run: "r2",
            turn: 4,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 30,
        }),
        retry_fail_none,
        trace_from(&TraceSpec {
            run: "r3-b",
            turn: 6,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu-lost"],
            created: 45,
        }),
        trace_from(&TraceSpec {
            run: "r3-c",
            turn: 6,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu-retry"],
            created: 50,
        }),
        trace_from(&TraceSpec {
            run: "r3-c",
            turn: 6,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 60,
        }),
    ]
}

fn step_text_projection_fixture(example_text: &str) -> (Vec<StoredMessage>, Vec<TraceEntry>) {
    (
        step_text_projection_messages(example_text),
        step_text_projection_traces(),
    )
}

#[test]
fn step_alignment_handles_retries_unpaired_failures_and_cross_turn_isolation() {
    let assistant_text = |id: &str, seq: u64, text: &str| {
        stored(
            id,
            seq,
            Role::Assistant,
            vec![ContentBlock::Text { text: text.into() }],
        )
    };
    let trace_with_usage =
        |run: &str, turn: u64, status: TraceStepStatus, stop: Option<StopReason>, created: i64| {
            let mut entry = trace_from(&TraceSpec {
                run,
                turn,
                step: 0,
                status,
                stop,
                tool_use_ids: &[],
                created,
            });
            entry.usage = TokenUsage {
                input_tokens: 1,
                output_tokens: 1,
                ..TokenUsage::default()
            };
            entry
        };

    let messages = vec![
        user_q("u0", 0),
        assistant_text("a1", 1, "第一轮"),
        user_q("u2", 2),
        assistant_text("a3", 3, "重试成功"),
    ];
    let traces = vec![
        // 第 2 回合：首跑 Step 0 模型阶段失败（无响应、无消息），重试运行成功。
        trace_with_usage(
            "retry",
            2,
            TraceStepStatus::Completed,
            Some(StopReason::EndTurn),
            30,
        ),
        trace_with_usage("first", 2, TraceStepStatus::Failed, None, 20),
        // 第 1 回合同 step_index 的 Trace 绝不混入第 2 回合。
        trace_with_usage(
            "r0",
            0,
            TraceStepStatus::Completed,
            Some(StopReason::EndTurn),
            10,
        ),
    ];
    let detail = project_session_detail(plain_session(), &messages, &traces, &[], false);
    assert!(!detail.is_active);
    assert_eq!(detail.messages.len(), 4);
    let turn1: Vec<&str> = detail.messages[1]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(turn1, vec!["r0:step:0"]);
    let turn2: Vec<&str> = detail.messages[3]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        turn2,
        vec!["first:step:0", "retry:step:0"],
        "按运行首次出现时间排序"
    );
    assert_eq!(detail.messages[3].id, "a3");
    assert_eq!(detail.messages[3].content, "重试成功");
    assert_eq!(
        detail.messages[3].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(
        detail.messages[3].steps[0].status,
        TraceStepStatusDto::Failed
    );
    assert_eq!(
        detail.messages[3].steps[1].status,
        TraceStepStatusDto::Completed
    );
    assert_eq!(
        detail.messages[3].usage.map(|u| u.input_tokens),
        Some(2),
        "回合用量为该回合全部步骤之和"
    );
}

#[test]
fn step_alignment_never_lets_an_unpersisted_failed_step_steal_a_later_retry_message() {
    // 守卫一：首个工具即宿主报错、消息未落盘的 Trace（stop=ToolUse），只与含其首个 tool_use_id 的消息配对。
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let traces = vec![
        trace_from(&TraceSpec {
            run: "a",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_lost"],
            created: 10,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_b"],
            created: 20,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 30,
        }),
    ];
    let detail = project_session_detail(plain_session(), &messages, &traces, &[], false);
    let steps = &detail.messages[1].steps;
    let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["a:step:0", "b:step:0", "b:step:1"],
        "不得多出兜底步骤"
    );
    assert_eq!(steps[0].thinking_text, None, "失败步不得抢走重试消息的推理");
    assert_eq!(steps[1].thinking_text.as_deref(), Some("B思考"));
    assert_eq!(steps[1].tool_calls[0].tool_use_id, "tu_b");

    // 守卫二：无模型响应的失败 Trace（stop=None）不消费消息，推理归属后续重试。
    let traces_none = vec![
        trace_from(&TraceSpec {
            run: "a",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: None,
            tool_use_ids: &[],
            created: 10,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_b"],
            created: 20,
        }),
    ];
    let detail_none = project_session_detail(plain_session(), &messages, &traces_none, &[], false);
    let steps_none = &detail_none.messages[1].steps;
    let ids_none: Vec<&str> = steps_none.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids_none, vec!["a:step:0", "b:step:0"]);
    assert_eq!(steps_none[0].thinking_text, None);
    assert_eq!(steps_none[0].text, None);
    assert_eq!(steps_none[1].thinking_text.as_deref(), Some("B思考"));
}

#[test]
fn step_text_projection_handles_multiblock_retries_single_step_and_redaction_boundary() {
    let example_text =
        "示例请求头：Authorization: Bearer example_token\n配置：{\"api_key\": \"demo\"}";
    let (messages, traces) = step_text_projection_fixture(example_text);

    let detail = project_session_detail(plain_session(), &messages, &traces, &[], false);
    let value = serde_json::to_value(&detail).unwrap();

    // 回合 1：多块过滤空串并按 "\n\n" 连接；示例代码原样保留，推理/工具/错误严格脱敏。
    let turn1 = &detail.messages[1];
    assert_eq!(turn1.steps.len(), 2);
    assert_eq!(turn1.steps[0].text.as_deref(), Some("第一段\n\n第二段"));
    assert_eq!(turn1.steps[1].text.as_deref(), Some(example_text));
    assert_eq!(turn1.content, format!("第一段\n\n第二段\n\n{example_text}"));
    assert_eq!(
        turn1.steps[0].thinking_text.as_deref(),
        Some("排查 [REDACTED]")
    );
    assert_eq!(
        turn1.steps[0].tool_calls[0].arguments["api_key"],
        "[REDACTED]"
    );
    let tool_out = match &turn1.steps[0].tool_calls[0]
        .output
        .as_ref()
        .unwrap()
        .content[0]
    {
        ToolResultContentDto::Text { text } => text.as_str(),
        ToolResultContentDto::Image { .. } | ToolResultContentDto::ImageRef { .. } => "",
    };
    assert_eq!(tool_out, "[REDACTED]");

    // 回合 2：单步纯文本带 TraceEntry。
    let turn2 = &detail.messages[3];
    assert_eq!(turn2.steps.len(), 1);
    assert_eq!(turn2.steps[0].text.as_deref(), Some("答案"));
    assert!(turn2.steps[0].tool_calls.is_empty());

    // 回合 3：两次未落盘失败步均不得偷取重试正文，空文本步省略 text。
    let turn3 = &detail.messages[5];
    assert_eq!(turn3.steps.len(), 4);
    assert_eq!(turn3.steps[0].text, None);
    assert_eq!(turn3.steps[0].error.as_deref(), Some("拒绝 [REDACTED]"));
    assert_eq!(turn3.steps[1].text, None);
    assert_eq!(turn3.steps[2].text.as_deref(), Some("重试中执行工具"));
    assert_eq!(turn3.steps[3].text, None);
    assert!(value["messages"][5]["steps"][0].get("text").is_none());
    assert!(value["messages"][5]["steps"][1].get("text").is_none());
    assert!(value["messages"][5]["steps"][3].get("text").is_none());

    let serialized = serde_json::to_string(&detail).unwrap();
    for leak in [
        "sk-ant-api03-THINKINGSECRET99",
        "sk-ant-api03-ARGSECRET99",
        "sk-ant-api03-ERRSECRET99",
        "ghp_ToolResultLeak0123456789abcdefAB",
    ] {
        assert!(!serialized.contains(leak), "投影泄露敏感值 `{leak}`");
    }
}

#[test]
fn step_text_projection_preserves_legacy_single_text_and_empty_tail_boundaries() {
    // 无 Trace 回合边界：单条纯文本不合成 steps；工具步后跟空文本消息亦不合成多余空步。
    let legacy_single = project_session_detail(
        plain_session(),
        &[
            user_q("lu0", 0),
            stored(
                "la0",
                1,
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "仅单条纯文本".into(),
                }],
            ),
        ],
        &[],
        &[],
        false,
    );
    assert!(legacy_single.messages[1].steps.is_empty());
    let legacy_single_val = serde_json::to_value(&legacy_single).unwrap();
    assert!(legacy_single_val["messages"][1].get("steps").is_none());

    let legacy_empty_tail = project_session_detail(
        plain_session(),
        &[
            user_q("lu1", 0),
            stored(
                "la1",
                1,
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "先查".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "tu-l".into(),
                        name: "read_file".into(),
                        input: json!({ "path": "c.rs" }),
                    },
                ],
            ),
            stored(
                "la2",
                2,
                Role::Assistant,
                vec![ContentBlock::Text { text: "".into() }],
            ),
        ],
        &[],
        &[],
        false,
    );
    assert_eq!(legacy_empty_tail.messages[1].steps.len(), 1);
    assert_eq!(
        legacy_empty_tail.messages[1].steps[0].text.as_deref(),
        Some("先查")
    );
}

#[test]
fn history_status_infers_max_steps_when_unrecorded_and_defers_while_running() {
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let completed_tool_step = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu_b"],
        created: 10,
    });

    // 步数上限：缺失显式终态记录时回退末条 Trace（最后一步仍要求继续调用工具却没有后续步 -> max_steps_exceeded）。
    let max_steps = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        &[],
        false,
    );
    assert_eq!(
        max_steps.messages[1].status,
        Some(RunFinishedOutcomeDto::MaxStepsExceeded)
    );

    // 同一会话仍在运行时，最后一步 ToolUse 只说明下一步还没开始，且忽略可能残留的旧终态，不做终态推断。
    let stale_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r-old".into(),
        outcome: RunOutcome::MaxStepsExceeded,
        finished_at_ms: 9,
    };
    let running = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        std::slice::from_ref(&stale_outcome),
        true,
    );
    assert!(running.is_active);
    assert_eq!(running.messages[1].status, None);
    assert_eq!(running.messages[1].created_at_ms, 10);

    // 模型返回 stop_reason=tool_use 却不带工具块时，内核按正常完成收尾，历史不得误报步数上限。
    let mut empty_tool_use = completed_tool_step;
    empty_tool_use.tool_calls.clear();
    let empty = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&empty_tool_use),
        &[],
        false,
    );
    assert_eq!(
        empty.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
}

#[test]
fn history_status_uses_explicit_turn_outcome_and_handles_empty_or_superseded_turns() {
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let completed_tool_step = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu_b"],
        created: 10,
    });

    // 步间取消：内核不再写入伪步骤边界 Trace，改为写入显式 TurnOutcomeRecord(Cancelled)；
    // 历史投影据此得到 1 步（与实时流一致）、权威 Cancelled 状态与同源 finished_at_ms。
    let boundary_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r".into(),
        outcome: RunOutcome::Cancelled,
        finished_at_ms: 20,
    };
    let cancelled = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        std::slice::from_ref(&boundary_outcome),
        false,
    );
    assert_eq!(
        cancelled.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(cancelled.messages[1].created_at_ms, 20);
    let ids: Vec<&str> = cancelled.messages[1]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["r:step:0"],
        "步间取消仅投影真实步骤，不多出伪步骤"
    );

    // 显式 Failed / MaxStepsExceeded / Completed 终态均以 TurnOutcomeRecord 为权威来源。
    for (outcome, expected) in [
        (
            RunOutcome::Failed {
                error: "upstream 500".into(),
            },
            RunFinishedOutcomeDto::Failed,
        ),
        (
            RunOutcome::MaxStepsExceeded,
            RunFinishedOutcomeDto::MaxStepsExceeded,
        ),
        (RunOutcome::Completed, RunFinishedOutcomeDto::Completed),
    ] {
        let rec = TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome,
            finished_at_ms: 33,
        };
        let projected = project_session_detail(
            plain_session(),
            &messages,
            std::slice::from_ref(&completed_tool_step),
            &[rec],
            false,
        );
        assert_eq!(projected.messages[1].status, Some(expected));
        assert_eq!(projected.messages[1].created_at_ms, 33);
    }
}

#[test]
fn history_status_handles_empty_cancel_superseded_retry_and_in_step_cancel() {
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let completed_tool_step = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu_b"],
        created: 10,
    });

    // 首步开始前取消（0 条助手消息、0 条 Trace，但存在 TurnOutcomeRecord(Cancelled)）：绝不捏造空助手气泡。
    let empty_turn_cancelled = project_session_detail(
        plain_session(),
        &[user_q("u0", 0)],
        &[],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r-empty".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 50,
        }],
        false,
    );
    assert_eq!(
        empty_turn_cancelled.messages.len(),
        1,
        "首步前取消不得捏造空助手消息"
    );
    assert_eq!(
        empty_turn_cancelled.messages[0].role,
        ChatMessageRoleDto::User
    );

    // 续跑已写出新 run_id 的 Trace 但尽力写 turn_outcomes 失败导致旧 run_id 终态残留：须回退末条 Trace。
    let retry_completed = trace_from(&TraceSpec {
        run: "r-retry",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 40,
    });
    let superseded = project_session_detail(
        plain_session(),
        &messages,
        &[completed_tool_step.clone(), retry_completed],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 15,
        }],
        false,
    );
    assert_eq!(
        superseded.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(superseded.messages[1].created_at_ms, 40);

    // 模型阶段取消（已进入步、带模型）仍是真实步骤，照常输出。
    let mut model_stage = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Cancelled,
        stop: None,
        tool_use_ids: &[],
        created: 20,
    });
    model_stage.model = Some("claude-sonnet-4-5".into());
    let in_step = project_session_detail(
        plain_session(),
        &messages,
        &[completed_tool_step, model_stage],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 20,
        }],
        false,
    );
    assert_eq!(
        in_step.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    let statuses: Vec<TraceStepStatusDto> =
        in_step.messages[1].steps.iter().map(|s| s.status).collect();
    assert_eq!(
        statuses,
        vec![TraceStepStatusDto::Completed, TraceStepStatusDto::Cancelled]
    );
}

#[test]
fn path2_overflow_trace_without_persisted_assistant_never_steals_recovery_reply() {
    let mut overflow_trace = trace_from(&TraceSpec {
        run: "r-ovf",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ContextWindowExceeded),
        tool_use_ids: &[],
        created: 10,
    });
    overflow_trace.context_through_seq = None;

    let mut recovery_trace = trace_from(&TraceSpec {
        run: "r-ovf",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 20,
    });
    recovery_trace.context_through_seq = Some(1);

    let messages = vec![
        user_q("u0", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "压缩后的恢复答复".into(),
            }],
        ),
    ];

    let detail = project_session_detail(
        plain_session(),
        &messages,
        &[overflow_trace, recovery_trace],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r-ovf".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 22,
        }],
        false,
    );
    let steps = &detail.messages[1].steps;
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].step_index, 0);
    assert_eq!(steps[0].text.as_deref(), None);
    assert_eq!(steps[1].step_index, 1);
    assert_eq!(steps[1].text.as_deref(), Some("压缩后的恢复答复"));
}

fn active_turn_fixture() -> (
    Vec<StoredMessage>,
    TraceEntry,
    TurnOutcomeRecord,
    TraceEntry,
) {
    let messages = vec![
        user_q("u0", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "首轮已结束答复".into(),
            }],
        ),
        user_q("u2", 2),
        stored(
            "a3",
            3,
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "正在调用工具".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu_active".into(),
                    name: "read".into(),
                    input: serde_json::json!({ "path": "a.rs" }),
                },
            ],
        ),
        stored(
            "t4",
            4,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu_active".into(),
                content: vec![agent_core::ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
    ];
    let turn0_trace = trace_from(&TraceSpec {
        run: "r0",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 10,
    });
    let turn0_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r0".into(),
        outcome: RunOutcome::Completed,
        finished_at_ms: 15,
    };
    let active_tool_step = trace_from(&TraceSpec {
        run: "r1",
        turn: 2,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu_active"],
        created: 30,
    });
    (messages, turn0_trace, turn0_outcome, active_tool_step)
}

#[test]
fn active_in_progress_turn_omits_terminal_status_while_preserving_prior_turns() {
    let (messages, turn0_trace, turn0_outcome, active_tool_step) = active_turn_fixture();

    // 1. 末回合已有第 1 步 Completed 工具步且存在残留旧 TurnOutcomeRecord：
    //    is_active == true 时早先回合保留 Completed，末回合 status 必须为 None，时间不取旧终态。
    let stale_turn1_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 2,
        run_id: "r1-stale".into(),
        outcome: RunOutcome::MaxStepsExceeded,
        finished_at_ms: 25,
    };
    let active_detail = project_session_detail(
        plain_session(),
        &messages,
        &[turn0_trace.clone(), active_tool_step.clone()],
        &[turn0_outcome.clone(), stale_turn1_outcome],
        true,
    );
    assert!(active_detail.is_active);
    assert_eq!(active_detail.messages.len(), 4);
    assert_eq!(
        active_detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed),
        "早先已完成回合必须保留 Completed 终态"
    );
    assert_eq!(active_detail.messages[1].created_at_ms, 15);
    assert_eq!(
        active_detail.messages[3].status, None,
        "运行中末回合已有 Completed 步骤和旧终态记录时 status 必须为 None"
    );
    assert_eq!(active_detail.messages[3].created_at_ms, 30);

    // 2. 末回合存在失败步或取消步重试中，is_active == true 时末回合 status 仍必须为 None。
    for (label, prior_status) in [
        ("失败步重试中", TraceStepStatus::Failed),
        ("取消步重试中", TraceStepStatus::Cancelled),
    ] {
        let retry_in_progress = trace_from(&TraceSpec {
            run: "r1-fail",
            turn: 2,
            step: 0,
            status: prior_status,
            stop: None,
            tool_use_ids: &[],
            created: 35,
        });
        let detail = project_session_detail(
            plain_session(),
            &messages,
            &[turn0_trace.clone(), retry_in_progress],
            std::slice::from_ref(&turn0_outcome),
            true,
        );
        assert!(detail.is_active, "{label}");
        assert_eq!(
            detail.messages[1].status,
            Some(RunFinishedOutcomeDto::Completed),
            "{label}: 早先回合保留终态"
        );
        assert_eq!(
            detail.messages[3].status, None,
            "{label}: 运行中末回合绝不能被错标为 Failed/Cancelled/Completed"
        );
    }

    // 3. 会话结束后（is_active == false），末回合按 TurnOutcomeRecord 或末步 Trace 正确呈现终态。
    let ended_from_trace = project_session_detail(
        plain_session(),
        &messages,
        &[turn0_trace.clone(), active_tool_step.clone()],
        std::slice::from_ref(&turn0_outcome),
        false,
    );
    assert!(!ended_from_trace.is_active);
    assert_eq!(
        ended_from_trace.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(
        ended_from_trace.messages[3].status,
        Some(RunFinishedOutcomeDto::MaxStepsExceeded)
    );

    let final_turn1_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 2,
        run_id: "r1".into(),
        outcome: RunOutcome::Cancelled,
        finished_at_ms: 42,
    };
    let ended_from_record = project_session_detail(
        plain_session(),
        &messages,
        &[turn0_trace, active_tool_step],
        &[turn0_outcome, final_turn1_outcome],
        false,
    );
    assert!(!ended_from_record.is_active);
    assert_eq!(
        ended_from_record.messages[3].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(ended_from_record.messages[3].created_at_ms, 42);
}

#[test]
fn resumable_projection_matches_four_interrupted_modes_and_guards_non_resumable_cases() {
    let assistant_text = |id: &str, seq: u64, text: &str| {
        stored(
            id,
            seq,
            Role::Assistant,
            vec![ContentBlock::Text { text: text.into() }],
        )
    };
    let tool_msg = |id: &str, seq: u64, tool_use_id: &str| {
        stored(
            id,
            seq,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: tool_use_id.into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        )
    };
    let assistant_tool = |id: &str, seq: u64, tool_use_id: &str| {
        stored(
            id,
            seq,
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: tool_use_id.into(),
                name: "read".into(),
                input: json!({"path": "a.rs"}),
            }],
        )
    };

    // 1. 空会话与常规已完成会话不可续跑
    let empty_detail = project_session_detail(plain_session(), &[], &[], &[], false);
    assert!(!empty_detail.resumable);
    assert!(!is_session_resumable(&[], &[], &[], false));

    let completed_msgs = vec![user_q("u0", 0), assistant_text("a1", 1, "done")];
    let completed_trace = trace_from(&TraceSpec {
        run: "r0",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 10,
    });
    let completed_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r0".into(),
        outcome: RunOutcome::Completed,
        finished_at_ms: 15,
    };
    let done_detail = project_session_detail(
        plain_session(),
        &completed_msgs,
        std::slice::from_ref(&completed_trace),
        std::slice::from_ref(&completed_outcome),
        false,
    );
    assert!(!done_detail.resumable);

    // 2. Turn 0 Completed + Turn 1 落盘 User 后即崩溃（无 trace 与 turn_outcomes）→ 可续跑
    let mut crash_turn1_msgs = completed_msgs.clone();
    crash_turn1_msgs.push(user_q("u2", 2));
    let crash_detail = project_session_detail(
        plain_session(),
        &crash_turn1_msgs,
        std::slice::from_ref(&completed_trace),
        std::slice::from_ref(&completed_outcome),
        false,
    );
    assert!(
        crash_detail.resumable,
        "Turn 0 Completed 后 Turn 1 落盘 User 即崩溃必须判定为可续跑"
    );
    assert!(is_session_resumable(
        &crash_turn1_msgs,
        std::slice::from_ref(&completed_trace),
        std::slice::from_ref(&completed_outcome),
        false
    ));
    // 活跃独占槽位占用时不可续跑
    let active_crash = project_session_detail(
        plain_session(),
        &crash_turn1_msgs,
        std::slice::from_ref(&completed_trace),
        std::slice::from_ref(&completed_outcome),
        true,
    );
    assert!(!active_crash.resumable);

    // 3. MaxTokens 补写 [Assistant, Tool] 且已 Completed → 不可续跑（含显式 outcome 与无 outcome 兜底）
    let max_tokens_msgs = vec![
        user_q("u0", 0),
        assistant_tool("a1", 1, "tu-mt"),
        tool_msg("t2", 2, "tu-mt"),
    ];
    let max_tokens_trace = trace_from(&TraceSpec {
        run: "r-mt",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::MaxTokens),
        tool_use_ids: &[],
        created: 20,
    });
    let max_tokens_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r-mt".into(),
        outcome: RunOutcome::Completed,
        finished_at_ms: 25,
    };
    assert!(
        !project_session_detail(
            plain_session(),
            &max_tokens_msgs,
            std::slice::from_ref(&max_tokens_trace),
            std::slice::from_ref(&max_tokens_outcome),
            false,
        )
        .resumable,
        "MaxTokens 补写 Tool 后已 Completed 绝不可误判为可续跑"
    );
    assert!(
        !is_session_resumable(
            &max_tokens_msgs,
            std::slice::from_ref(&max_tokens_trace),
            &[],
            false
        ),
        "缺失 turn_outcomes 但末条 Trace 为 Completed(MaxTokens) 亦不可续跑"
    );

    // 4. Failed / Cancelled / MaxStepsExceeded 均判定可续跑
    let tool_step_msgs = vec![
        user_q("u0", 0),
        assistant_tool("a1", 1, "tu-1"),
        tool_msg("t2", 2, "tu-1"),
    ];
    let tool_trace = trace_from(&TraceSpec {
        run: "r-ms",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu-1"],
        created: 30,
    });
    for outcome in [
        RunOutcome::Failed {
            error: "boom".into(),
        },
        RunOutcome::Cancelled,
        RunOutcome::MaxStepsExceeded,
    ] {
        let rec = TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r-ms".into(),
            outcome,
            finished_at_ms: 35,
        };
        let d = project_session_detail(
            plain_session(),
            &tool_step_msgs,
            std::slice::from_ref(&tool_trace),
            std::slice::from_ref(&rec),
            false,
        );
        assert!(d.resumable, "终态 {:?} 应可续跑", rec.outcome);
    }
}

#[test]
fn path2_overflow_and_failed_attempts_preserve_step_history_monotonic_indices_and_cost() {
    let messages = vec![
        user_q("u0", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "续跑后成功答复".into(),
            }],
        ),
    ];

    let mut path2_trace = trace_from(&TraceSpec {
        run: "run-1",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ContextWindowExceeded),
        tool_use_ids: &[],
        created: 10,
    });
    path2_trace.context_through_seq = None;
    path2_trace.cost_micro_usd = Some(100);

    let mut failed_trace = trace_from(&TraceSpec {
        run: "run-1",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Failed,
        stop: None,
        tool_use_ids: &[],
        created: 20,
    });
    failed_trace.error = Some("断流 sk-ant-api03-FAILSTEPSECRET99".into());
    failed_trace.attempts = vec![TraceAttemptRecord {
        attempt_index: 0,
        model: "claude-sonnet-4-5".into(),
        status: TraceAttemptStatus::Failed,
        error_code: Some("stream_disconnected".into()),
        error_message: Some("drop sk-ant-api03-ATTEMPTLEAK88".into()),
        duration_ms: 210,
        first_token_ms: Some(45),
        had_partial_output: true,
        created_at_ms: 19,
    }];

    let mut resumed_trace = trace_from(&TraceSpec {
        run: "run-2",
        turn: 0,
        step: 2,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 30,
    });
    resumed_trace.model = Some("claude-opus-4-1".into());
    resumed_trace.cost_micro_usd = Some(250);
    resumed_trace.attempts = vec![
        TraceAttemptRecord {
            attempt_index: 0,
            model: "claude-opus-4-1".into(),
            status: TraceAttemptStatus::Failed,
            error_code: Some("503".into()),
            error_message: Some("upstream busy".into()),
            duration_ms: 90,
            first_token_ms: None,
            had_partial_output: false,
            created_at_ms: 28,
        },
        TraceAttemptRecord {
            attempt_index: 1,
            model: "claude-opus-4-1".into(),
            status: TraceAttemptStatus::Completed,
            error_code: None,
            error_message: None,
            duration_ms: 150,
            first_token_ms: Some(30),
            had_partial_output: true,
            created_at_ms: 30,
        },
    ];

    let outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "run-2".into(),
        outcome: RunOutcome::Completed,
        finished_at_ms: 35,
    };

    let detail = project_session_detail(
        plain_session(),
        &messages,
        &[path2_trace, failed_trace, resumed_trace],
        std::slice::from_ref(&outcome),
        false,
    );
    assert!(!detail.resumable);
    assert_eq!(detail.messages.len(), 2, "同回合续跑不得产生重复用户气泡");
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[1].content, "续跑后成功答复");

    let steps = &detail.messages[1].steps;
    assert_eq!(
        steps.len(),
        3,
        "必须完整保留 Path 2 与历史失败步及续跑成功步"
    );
    assert_eq!(
        steps.iter().map(|s| s.step_index).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "step_index 必须严格单调递增无碰撞"
    );
    assert_eq!(steps[0].text, None, "Path 2 超窗步不得抢占后续助手正文");
    assert_eq!(steps[1].text, None, "失败步不得抢占后续助手正文");
    assert_eq!(steps[2].text.as_deref(), Some("续跑后成功答复"));

    // attempts 投影与脱敏校验
    assert_eq!(steps[1].attempts.len(), 1);
    assert_eq!(steps[1].attempts[0].status, TraceAttemptStatusDto::Failed);
    let err_msg = steps[1].attempts[0].error_message.as_deref().unwrap();
    assert!(!err_msg.contains("ATTEMPTLEAK88"));
    assert!(err_msg.contains("[REDACTED]"));
    assert_eq!(steps[2].attempts.len(), 2);
    assert_eq!(
        steps[2].attempts[1].status,
        TraceAttemptStatusDto::Completed
    );

    // 跨 run 费用口径一致
    assert_eq!(
        detail.cost_summary.map(|c| c.total_micro_usd),
        Some(350),
        "历史 Path 2 步与续跑成功步费用必须共同计入汇总"
    );
}

#[test]
fn resumable_checkpoint_trace_fallbacks_cover_missing_and_superseded_turn_outcomes() {
    use agent_runtime::{ResumableTurnCheckpoint, resolve_resumable_turn_checkpoint};

    let messages = vec![
        user_q("u0", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "tu-fb".into(),
                name: "read".into(),
                input: json!({ "path": "a.rs" }),
            }],
        ),
        stored(
            "t2",
            2,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-fb".into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
    ];

    let resumable_cases: &[(&str, TraceStepStatus, Option<StopReason>)] = &[
        ("Failed", TraceStepStatus::Failed, None),
        ("Cancelled", TraceStepStatus::Cancelled, None),
        (
            "Completed(ToolUse)",
            TraceStepStatus::Completed,
            Some(StopReason::ToolUse),
        ),
        (
            "Completed(ContextWindowExceeded)",
            TraceStepStatus::Completed,
            Some(StopReason::ContextWindowExceeded),
        ),
        ("Completed(None)", TraceStepStatus::Completed, None),
    ];
    let non_resumable_cases: &[(&str, TraceStepStatus, Option<StopReason>)] = &[
        (
            "Completed(EndTurn)",
            TraceStepStatus::Completed,
            Some(StopReason::EndTurn),
        ),
        (
            "Completed(MaxTokens)",
            TraceStepStatus::Completed,
            Some(StopReason::MaxTokens),
        ),
        (
            "Completed(StopSequence)",
            TraceStepStatus::Completed,
            Some(StopReason::StopSequence),
        ),
    ];

    // 1. 缺失 turn_outcomes 时，4 类未竟末步 Trace 兜底均判定可续跑且 next_step_index = step + 1
    for &(label, status, ref stop) in resumable_cases {
        let trace = trace_from(&TraceSpec {
            run: "r-missing",
            turn: 0,
            step: 2,
            status,
            stop: stop.clone(),
            tool_use_ids: &[],
            created: 20,
        });
        assert_eq!(
            resolve_resumable_turn_checkpoint(&messages, std::slice::from_ref(&trace), &[], false),
            Some(ResumableTurnCheckpoint {
                last_user_seq: 0,
                next_step_index: 3,
            }),
            "缺失 turn_outcomes 且末步为 {label} 必须可续跑"
        );
        assert!(is_session_resumable(
            &messages,
            std::slice::from_ref(&trace),
            &[],
            false
        ));
    }
    for &(label, status, ref stop) in non_resumable_cases {
        let trace = trace_from(&TraceSpec {
            run: "r-done",
            turn: 0,
            step: 2,
            status,
            stop: stop.clone(),
            tool_use_ids: &[],
            created: 20,
        });
        assert_eq!(
            resolve_resumable_turn_checkpoint(&messages, std::slice::from_ref(&trace), &[], false),
            None,
            "缺失 turn_outcomes 但末步为 {label} 不可续跑"
        );
    }

    // 2. 旧 run_id 的 Completed 终态被更晚无 turn_outcomes 的新 run 覆盖时，回退新 run 末步 Trace 判定
    let prior_trace = trace_from(&TraceSpec {
        run: "r-old",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 10,
    });
    let stale_completed = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r-old".into(),
        outcome: RunOutcome::Completed,
        finished_at_ms: 15,
    };
    for &(label, status, ref stop) in resumable_cases {
        let newer_trace = trace_from(&TraceSpec {
            run: "r-new",
            turn: 0,
            step: 4,
            status,
            stop: stop.clone(),
            tool_use_ids: &[],
            created: 30,
        });
        let traces = [prior_trace.clone(), newer_trace];
        assert_eq!(
            resolve_resumable_turn_checkpoint(
                &messages,
                &traces,
                std::slice::from_ref(&stale_completed),
                false,
            ),
            Some(ResumableTurnCheckpoint {
                last_user_seq: 0,
                next_step_index: 5,
            }),
            "旧 run_id 终态被更晚无 turn_outcomes 运行({label})覆盖后必须可续跑"
        );
    }
    let newer_completed = trace_from(&TraceSpec {
        run: "r-new",
        turn: 0,
        step: 4,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 30,
    });
    assert_eq!(
        resolve_resumable_turn_checkpoint(
            &messages,
            &[prior_trace, newer_completed],
            std::slice::from_ref(&stale_completed),
            false,
        ),
        None,
        "新 run 末步为 Completed(EndTurn) 时不可续跑"
    );
}
