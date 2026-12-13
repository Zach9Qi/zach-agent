#![cfg(test)]
//! `InMemoryStorage` 与 SQLite 存储对等契约：轮次终态、压缩检查点、费用聚合及回退截断测试。

use std::sync::Arc;

use agent_core::{CoreError, SessionRecord, Storage, StoredMessage, TraceEntry};
use serde_json::json;

use crate::dto::RunFinishedOutcomeDto;

use super::{MapCredentials, TempTestDir, build_test_runtime};

async fn seed_turn_outcomes_parity_session(storage: &dyn Storage, sid: &str) {
    use agent_core::{
        ContentBlock, Message, Role, StopReason, TokenUsage, TraceStepStatus, TraceToolRecord,
        TraceToolStatus,
    };

    storage
        .append_messages(
            sid,
            &[
                StoredMessage {
                    id: format!("{sid}:msg:0"),
                    session_id: sid.into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第一轮".into(),
                        }],
                    },
                    created_at_ms: 1_100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:1"),
                    session_id: sid.into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![
                            ContentBlock::Text {
                                text: "先查文件".into(),
                            },
                            ContentBlock::ToolUse {
                                id: "tu-0".into(),
                                name: "read".into(),
                                input: json!({ "path": "a.txt" }),
                            },
                        ],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::Tool,
                        content: vec![ContentBlock::ToolResult {
                            tool_use_id: "tu-0".into(),
                            content: vec![agent_core::ToolResultContent::Text("ok".into())],
                            is_error: false,
                        }],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮".into(),
                        }],
                    },
                    created_at_ms: 3_000,
                },
                StoredMessage {
                    id: format!("{sid}:msg:4"),
                    session_id: sid.into(),
                    seq: 4,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮回答".into(),
                        }],
                    },
                    created_at_ms: 3_100,
                },
            ],
        )
        .await
        .expect("写消息失败");

    storage
        .append_traces(
            sid,
            &[
                TraceEntry {
                    id: "run-0:step:0".into(),
                    session_id: sid.into(),
                    run_id: "run-0".into(),
                    turn_seq: 0,
                    step_index: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    request_model: Some("claude-sonnet-4-5".into()),
                    model: Some("claude-sonnet-4-5".into()),
                    duration_ms: 100,
                    first_token_ms: Some(20),
                    model_duration_ms: Some(80),
                    stop_reason: Some(StopReason::ToolUse),
                    usage: TokenUsage::default(),
                    tool_calls: vec![TraceToolRecord {
                        tool_use_id: "tu-0".into(),
                        tool_name: "read".into(),
                        arguments: json!({ "path": "a.txt" }),
                        output: agent_core::ToolOutput {
                            content: vec![agent_core::ToolResultContent::Text("ok".into())],
                            is_error: false,
                            display_text: None,
                        },
                        duration_ms: 10,
                        status: TraceToolStatus::Completed,
                    }],
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    context_fingerprint: None,
                    cost_micro_usd: None,
                    created_at_ms: 1_300,
                },
                TraceEntry {
                    id: "run-3:step:0".into(),
                    session_id: sid.into(),
                    run_id: "run-3".into(),
                    turn_seq: 3,
                    step_index: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    request_model: Some("claude-sonnet-4-5".into()),
                    model: Some("claude-sonnet-4-5".into()),
                    duration_ms: 50,
                    first_token_ms: Some(10),
                    model_duration_ms: Some(40),
                    stop_reason: Some(StopReason::EndTurn),
                    usage: TokenUsage::default(),
                    tool_calls: Vec::new(),
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    context_fingerprint: None,
                    cost_micro_usd: None,
                    created_at_ms: 3_200,
                },
            ],
        )
        .await
        .expect("写 Trace 失败");
}

#[tokio::test]
async fn in_memory_storage_and_rewind_session_preserve_turn_outcomes_parity() {
    use agent_core::{RunOutcome, TurnOutcomeRecord};

    use crate::dto::{RewindSessionInput, SessionIdInput};

    let dir = TempTestDir::new("mem-turn-outcomes");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let storage = runtime.sessions.storage();

    // 1. InMemoryStorage 校验、脱敏、覆写与 updated_at_ms 推进
    assert!(matches!(
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "  ".into(),
                turn_seq: 0,
                run_id: "r0".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 100,
            })
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "missing".into(),
                turn_seq: 0,
                run_id: "r0".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 100,
            })
            .await,
        Err(CoreError::Storage { .. })
    ));

    storage
        .create_session(SessionRecord {
            id: "s-mem".into(),
            title: "内存终态测试".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .expect("创建会话失败");

    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 0,
            run_id: "run-0-fail".into(),
            outcome: RunOutcome::Failed {
                error: "Bearer sk-ant-api03-MEMSECRET1234567890abcdef".into(),
            },
            finished_at_ms: 2_000,
        })
        .await
        .expect("写 Failed 终态失败");
    let loaded_fail = storage.load_turn_outcomes("s-mem").await.unwrap();
    assert!(matches!(
        &loaded_fail[0].outcome,
        RunOutcome::Failed { error } if !error.contains("sk-ant-api03-MEMSECRET1234567890abcdef")
    ));

    seed_turn_outcomes_parity_session(storage.as_ref(), "s-mem").await;

    // 覆盖第 0 轮终态为 Cancelled（时间戳 2500 高于消息与 Trace），写入第 1 轮 Completed（时间戳 3600）
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 0,
            run_id: "run-0".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 2_500,
        })
        .await
        .expect("覆盖第 0 轮终态失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 3,
            run_id: "run-3".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 3_600,
        })
        .await
        .expect("写入第 1 轮终态失败");

    let session_before = storage.get_session("s-mem").await.unwrap().unwrap();
    assert_eq!(session_before.updated_at_ms, 3_600);

    // 2. get_session_detail 必须加载 turn_outcomes：第 0 轮投影为 Cancelled 且时间为 2500
    let detail_before = runtime
        .get_session_detail(SessionIdInput {
            session_id: "s-mem".into(),
        })
        .await
        .expect("get_session_detail 失败");
    assert_eq!(detail_before.messages.len(), 4);
    assert_eq!(
        detail_before.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(detail_before.messages[1].created_at_ms, 2_500);
    assert_eq!(detail_before.messages[1].steps.len(), 1);

    // 3. rewind_session 回退第 2 轮：截断 turn_seq >= 3 的 turn_outcomes、updated_at_ms 纳入剩余 2500
    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-mem".into(),
            message_id: "s-mem:msg:3".into(),
        })
        .await
        .expect("rewind_session 失败");
    assert_eq!(rewound.detail.session.updated_at_ms, 2_500);
    assert_eq!(rewound.detail.messages.len(), 2);
    assert_eq!(
        rewound.detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled),
        "rewind_session 返回的 SessionDetailDto 必须加载剩余 turn_outcomes"
    );
    assert_eq!(rewound.detail.messages[1].created_at_ms, 2_500);
    let remaining_outcomes = storage.load_turn_outcomes("s-mem").await.unwrap();
    assert_eq!(remaining_outcomes.len(), 1);
    assert_eq!(remaining_outcomes[0].turn_seq, 0);

    // 4. 回退首轮：四表全清，updated_at_ms 回落 created_at_ms (1000)
    let rewound_all = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-mem".into(),
            message_id: "s-mem:msg:0".into(),
        })
        .await
        .expect("首轮 rewind_session 失败");
    assert_eq!(rewound_all.detail.session.updated_at_ms, 1_000);
    assert!(rewound_all.detail.messages.is_empty());
    assert!(
        storage
            .load_turn_outcomes("s-mem")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn in_memory_storage_compactions_validation_redaction_and_rewind_parity() {
    use agent_core::{CompactionDetails, CompactionRecord, CompactionTriggerKind};

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    storage
        .create_session(SessionRecord {
            id: "s-cmp".into(),
            title: "内存压缩".into(),
            model: None,
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .unwrap();

    let make = |id: &str, anchor: u64, src_max: u64, first_kept: u64, summary: &str, ts: i64| {
        CompactionRecord {
            id: id.into(),
            session_id: "s-cmp".into(),
            anchor_turn_seq: anchor,
            source_max_seq: src_max,
            first_kept_seq: first_kept,
            summary_text: summary.into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Manual,
                model: Some("claude-sonnet-4-5".into()),
                tokens_before: 50_000,
                tokens_after: 8_000,
                usage: None,
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: Some("保留 sk-ant-api03-MEMLEAK01".into()),
                cost_micro_usd: None,
            },
            created_at_ms: ts,
        }
    };

    // 非法不变量直接拒绝
    assert!(matches!(
        storage
            .append_compaction(&make("bad", 0, 2, 2, "ok", 2_000))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .append_compaction(&make("bad2", 0, 1, 2, "   ", 2_000))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    storage
        .append_compaction(&make("c2", 2, 5, 6, "摘要2", 9_000))
        .await
        .unwrap();
    storage
        .append_compaction(&make("c1", 0, 1, 2, "含 Bearer mem_secret_123", 5_000))
        .await
        .unwrap();

    let loaded = storage.load_compactions("s-cmp").await.unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].id, "c1");
    assert_eq!(loaded[1].id, "c2");
    assert!(!loaded[0].summary_text.contains("mem_secret_123"));
    assert!(loaded[0].summary_text.contains("[REDACTED]"));
    assert!(
        !loaded[0]
            .details
            .focus_prompt
            .as_deref()
            .unwrap()
            .contains("MEMLEAK01")
    );

    // 回退 Turn 3 (6, 6)：保留 c1 + c2，updated_at_ms = 9_000
    let s1 = storage.rewind_session_to("s-cmp", 6, 6).await.unwrap();
    assert_eq!(s1.updated_at_ms, 9_000);
    assert_eq!(storage.load_compactions("s-cmp").await.unwrap().len(), 2);

    // 回退 Turn 2 (2, 2)：保留 c1，删除 c2，updated_at_ms = 5_000
    let s2 = storage.rewind_session_to("s-cmp", 2, 2).await.unwrap();
    assert_eq!(s2.updated_at_ms, 5_000);
    let rem = storage.load_compactions("s-cmp").await.unwrap();
    assert_eq!(rem.len(), 1);
    assert_eq!(rem[0].id, "c1");

    // 回退 Turn 1 (0, 0)：全清，updated_at_ms = 1_000
    let s3 = storage.rewind_session_to("s-cmp", 0, 0).await.unwrap();
    assert_eq!(s3.updated_at_ms, 1_000);
    assert!(storage.load_compactions("s-cmp").await.unwrap().is_empty());

    // 重复主键拒绝与删会话级联清理
    let rec = make("c-del", 0, 1, 2, "待删除", 2_000);
    storage.append_compaction(&rec).await.unwrap();
    assert!(matches!(
        storage.append_compaction(&rec).await,
        Err(CoreError::Storage { .. })
    ));
    assert!(storage.delete_session("s-cmp").await.unwrap());
    assert!(storage.load_compactions("s-cmp").await.unwrap().is_empty());
}

#[tokio::test]
async fn in_memory_storage_cost_queries_distinguish_none_zero_and_rewind_parity() {
    use agent_core::{
        CompactionDetails, CompactionRecord, CompactionTriggerKind, StopReason, TokenUsage,
        TraceStepStatus,
    };

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    let create = |id: &str| SessionRecord {
        id: id.into(),
        title: id.into(),
        model: None,
        workspace_root: None,
        approval_mode: agent_core::ApprovalMode::default(),
        created_at_ms: 100,
        updated_at_ms: 100,
    };
    storage.create_session(create("s-none")).await.unwrap();
    storage.create_session(create("s-zero")).await.unwrap();
    storage.create_session(create("s-sum")).await.unwrap();

    let mk_trace = |sid: &str, id: &str, turn_seq: u64, cost: Option<u64>, ts: i64| TraceEntry {
        id: id.into(),
        session_id: sid.into(),
        run_id: format!("run-{turn_seq}"),
        turn_seq,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: Some("m".into()),
        model: Some("m".into()),
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: cost,
        created_at_ms: ts,
    };
    storage
        .append_traces("s-none", &[mk_trace("s-none", "t-none", 0, None, 200)])
        .await
        .unwrap();
    storage
        .append_traces("s-zero", &[mk_trace("s-zero", "t-zero", 0, Some(0), 200)])
        .await
        .unwrap();
    storage
        .append_traces(
            "s-sum",
            &[
                mk_trace("s-sum", "t-1", 0, Some(1_200), 200),
                mk_trace("s-sum", "t-2", 2, Some(800), 300),
            ],
        )
        .await
        .unwrap();
    storage
        .append_compaction(&CompactionRecord {
            id: "c-sum".into(),
            session_id: "s-sum".into(),
            anchor_turn_seq: 1,
            source_max_seq: 1,
            first_kept_seq: 2,
            summary_text: "ok".into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Auto,
                model: Some("m".into()),
                tokens_before: 1000,
                tokens_after: 100,
                usage: None,
                cost_micro_usd: Some(500),
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: None,
            },
            created_at_ms: 250,
        })
        .await
        .unwrap();

    assert_eq!(
        storage.load_session_cost_micro_usd("s-none").await.unwrap(),
        None
    );
    assert_eq!(
        storage.load_session_cost_micro_usd("s-zero").await.unwrap(),
        Some(0)
    );
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        Some(2_500)
    );

    let all = storage.load_all_session_costs_micro_usd().await.unwrap();
    assert!(!all.contains_key("s-none"));
    assert_eq!(all.get("s-zero"), Some(&0));
    assert_eq!(all.get("s-sum"), Some(&2_500));

    // rewind 截断 turn_seq >= 1 后仅保留 t-1 (1200)
    storage.rewind_session_to("s-sum", 2, 1).await.unwrap();
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        Some(1_200)
    );
    // rewind 截断 turn_seq >= 0 后无任何计费记录，退回 None
    storage.rewind_session_to("s-sum", 0, 0).await.unwrap();
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn in_memory_storage_trace_display_redaction_updated_at_and_ordering_match_sqlite() {
    use agent_core::{
        ImageSource, StopReason, TokenUsage, ToolOutput, ToolResultContent, TraceStepStatus,
        TraceToolRecord, TraceToolStatus,
    };

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    storage
        .create_session(SessionRecord {
            id: "s-ord".into(),
            title: "排序与脱敏".into(),
            model: None,
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .unwrap();

    let mk_trace =
        |id: &str, turn_seq: u64, step_index: u32, ts: i64, tools: Vec<TraceToolRecord>| {
            TraceEntry {
                id: id.into(),
                session_id: "s-ord".into(),
                run_id: format!("run-{turn_seq}"),
                turn_seq,
                step_index,
                status: TraceStepStatus::Completed,
                error: None,
                request_model: Some("claude-sonnet-4-5".into()),
                model: Some("claude-sonnet-4-5".into()),
                duration_ms: 10,
                first_token_ms: None,
                model_duration_ms: None,
                stop_reason: Some(StopReason::EndTurn),
                usage: TokenUsage::default(),
                tool_calls: tools,
                context_through_seq: None,
                context_hard_truncated: false,
                context_compaction_id: None,
                context_fingerprint: None,
                cost_micro_usd: None,
                created_at_ms: ts,
            }
        };

    let tool_rec = TraceToolRecord {
        tool_use_id: "tu-sgr".into(),
        tool_name: "exec".into(),
        arguments: json!({ "api_key": "secret-arg" }),
        output: ToolOutput {
            content: vec![
                ToolResultContent::Text(r#"{"api_key":"k1","ok":true}"#.into()),
                ToolResultContent::Image(ImageSource::Url {
                    url: "https://u:p@cdn.host/a.png?api_key=k2&w=100".into(),
                }),
                ToolResultContent::ImageRef(agent_core::ToolImageRef::LocalFile {
                    path: "/repo/a.png".into(),
                    display_path: "a.png".into(),
                    media_type: "image/png".into(),
                    width: 10,
                    height: 10,
                    byte_size: 40,
                }),
            ],
            is_error: false,
            display_text: Some(
                "\x1b[32mok\x1b[0m\nBearer \x1b[31msk-ant-\x1b[0mapi03-SPLITSECRET123456".into(),
            ),
        },
        duration_ms: 5,
        status: TraceToolStatus::Completed,
    };

    // 乱序写入覆盖全部 4 级排序键：(turn_seq, step_index, created_at_ms, id)
    storage
        .append_traces(
            "s-ord",
            &[
                mk_trace("tr-t2-s0", 2, 0, 4_500, Vec::new()),
                mk_trace("tr-t0-s1", 0, 1, 3_000, Vec::new()),
                mk_trace("tr-t0-s0-late", 0, 0, 2_500, Vec::new()),
                mk_trace("tr-t0-s0-b", 0, 0, 2_000, Vec::new()),
                mk_trace("tr-t0-s0-a", 0, 0, 2_000, vec![tool_rec]),
            ],
        )
        .await
        .unwrap();

    // (b) append_traces 推进 updated_at_ms 至批次最大时间戳 4500，后续更早时间戳不回退
    assert_eq!(
        storage
            .get_session("s-ord")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        4_500
    );
    storage
        .append_traces("s-ord", &[mk_trace("tr-t1-old", 1, 0, 1_500, Vec::new())])
        .await
        .unwrap();
    assert_eq!(
        storage
            .get_session("s-ord")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        4_500
    );

    // (d) load_traces 严格按 (turn_seq, step_index, created_at_ms, id) 升序返回
    let loaded = storage.load_traces("s-ord").await.unwrap();
    let ids: Vec<&str> = loaded.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "tr-t0-s0-a",
            "tr-t0-s0-b",
            "tr-t0-s0-late",
            "tr-t0-s1",
            "tr-t1-old",
            "tr-t2-s0",
        ]
    );

    // (a) display_text 走 redact_display_text：安全行保留 SGR，跨 SGR 拆分凭据被完整脱敏，Base64 不破坏
    let out = &loaded[0].tool_calls[0].output;
    let display = out.display_text.as_deref().expect("display_text 应保留");
    assert!(
        display.starts_with("\x1b[32mok\x1b[0m\n"),
        "安全行应保留 SGR 色彩：{display:?}"
    );
    assert!(
        !display.contains("SPLITSECRET") && display.contains("[REDACTED]"),
        "被 SGR 拆分的敏感凭据必须脱敏：{display:?}"
    );
    assert!(matches!(
        &out.content[2],
        ToolResultContent::ImageRef(agent_core::ToolImageRef::LocalFile { display_path, .. })
            if display_path == "a.png"
    ));
}

#[tokio::test]
async fn in_memory_storage_rejects_inline_base64_messages_and_traces() {
    use agent_core::{
        ApprovalMode, ContentBlock, ImageSource, Message, Role, StopReason, TokenUsage,
        ToolImageRef, ToolOutput, ToolResultContent, TraceStepStatus, TraceToolRecord,
        TraceToolStatus,
    };
    use serde_json::json;

    let storage = crate::InMemoryStorage::new();
    storage
        .create_session(SessionRecord {
            id: "s-b64".into(),
            title: "base64-guard".into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::ReadOnly,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .unwrap();

    let safe_trace = TraceEntry {
        id: "tr-redacted-ref".into(),
        session_id: "s-b64".into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: Some("claude-sonnet-4-5".into()),
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "tu-ref".into(),
            tool_name: "read".into(),
            arguments: json!({}),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                        path: "/repo/keys/sk-ant-api03-PARITYSECRET54/pic.png".into(),
                        display_path: "keys/sk-proj-PARITYSECRET55/pic.png".into(),
                        media_type: "image/png".into(),
                        width: 10,
                        height: 10,
                        byte_size: 40,
                    }),
                    ToolResultContent::ImageRef(ToolImageRef::Attachment {
                        attachment_id: "tool-att-parity".into(),
                        media_type: "image/png".into(),
                        width: 12,
                        height: 12,
                        byte_size: 50,
                        source_label: Some("token=parity_tok_56".into()),
                    }),
                ],
                is_error: false,
                display_text: None,
            },
            duration_ms: 5,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        created_at_ms: 1_800,
    };
    storage.append_traces("s-b64", &[safe_trace]).await.unwrap();
    let loaded = storage.load_traces("s-b64").await.unwrap();
    let out = &loaded[0].tool_calls[0].output;
    assert!(matches!(
        &out.content[0],
        ToolResultContent::ImageRef(ToolImageRef::LocalFile {
            path,
            display_path,
            ..
        }) if path == "/repo/keys/[REDACTED]/pic.png" && display_path == "keys/[REDACTED]/pic.png"
    ));
    assert!(matches!(
        &out.content[1],
        ToolResultContent::ImageRef(ToolImageRef::Attachment {
            source_label: Some(label),
            ..
        }) if label == "token=[REDACTED]"
    ));

    let bad_trace = TraceEntry {
        id: "tr-bad-b64".into(),
        session_id: "s-b64".into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: Some("claude-sonnet-4-5".into()),
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "tu-b64".into(),
            tool_name: "read".into(),
            arguments: json!({}),
            output: ToolOutput {
                content: vec![ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                })],
                is_error: false,
                display_text: None,
            },
            duration_ms: 5,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        created_at_ms: 1_900,
    };
    assert!(matches!(
        storage.append_traces("s-b64", &[bad_trace]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    let bad_msg = StoredMessage {
        id: "m-bad-b64".into(),
        session_id: "s-b64".into(),
        seq: 0,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                },
            }],
        },
        created_at_ms: 1_900,
    };
    assert!(matches!(
        storage.append_messages("s-b64", &[bad_msg]).await,
        Err(CoreError::InvalidInput { .. })
    ));
}

async fn seed_two_parity_sessions() -> crate::InMemoryStorage {
    let storage = crate::InMemoryStorage::new();
    for sid in ["s-a", "s-b"] {
        storage
            .create_session(SessionRecord {
                id: sid.into(),
                title: sid.into(),
                model: None,
                workspace_root: None,
                approval_mode: agent_core::ApprovalMode::default(),
                created_at_ms: 100,
                updated_at_ms: 100,
            })
            .await
            .unwrap();
    }
    storage
}

fn parity_msg(id: &str, sid: &str, seq: u64, ts: i64) -> StoredMessage {
    use agent_core::{ContentBlock, Message, Role};

    StoredMessage {
        id: id.into(),
        session_id: sid.into(),
        seq,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        },
        created_at_ms: ts,
    }
}

fn parity_trace(id: &str, sid: &str, step_index: u32, ts: i64) -> TraceEntry {
    use agent_core::{StopReason, TokenUsage, TraceStepStatus};

    TraceEntry {
        id: id.into(),
        session_id: sid.into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: None,
        duration_ms: 5,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        created_at_ms: ts,
    }
}

#[tokio::test]
async fn in_memory_storage_messages_enforce_ids_session_match_and_uniqueness_atomically() {
    let storage = seed_two_parity_sessions().await;

    // 空 ID、session_id 不一致、批内重复 ID、批内重复 seq 均整批拒绝不产生脏数据
    for bad_batch in [
        vec![
            parity_msg("m-ok", "s-a", 0, 200),
            parity_msg("  ", "s-a", 1, 201),
        ],
        vec![
            parity_msg("m-ok", "s-a", 0, 200),
            parity_msg("m-bad-sid", "s-b", 1, 201),
        ],
    ] {
        assert!(matches!(
            storage.append_messages("s-a", &bad_batch).await,
            Err(CoreError::InvalidInput { .. })
        ));
    }
    for dup_batch in [
        vec![
            parity_msg("m-dup", "s-a", 0, 200),
            parity_msg("m-dup", "s-a", 1, 201),
        ],
        vec![
            parity_msg("m-s0", "s-a", 0, 200),
            parity_msg("m-s1", "s-a", 0, 201),
        ],
    ] {
        assert!(matches!(
            storage.append_messages("s-a", &dup_batch).await,
            Err(CoreError::Storage { .. })
        ));
    }
    assert!(storage.load_messages("s-a").await.unwrap().is_empty());

    // 合法写入后：同会话重复 ID、同会话重复 seq、跨会话重复全局主键 ID 均拒绝；跨会话同 seq 不同 ID 放行
    storage
        .append_messages("s-a", &[parity_msg("m-1", "s-a", 0, 200)])
        .await
        .unwrap();
    for conflict in [
        (
            "s-a",
            vec![
                parity_msg("m-ok2", "s-a", 1, 210),
                parity_msg("m-1", "s-a", 2, 220),
            ],
        ),
        (
            "s-a",
            vec![
                parity_msg("m-ok3", "s-a", 1, 210),
                parity_msg("m-seq-dup", "s-a", 0, 220),
            ],
        ),
        ("s-b", vec![parity_msg("m-1", "s-b", 0, 220)]),
    ] {
        assert!(matches!(
            storage.append_messages(conflict.0, &conflict.1).await,
            Err(CoreError::Storage { .. })
        ));
    }
    assert_eq!(storage.load_messages("s-a").await.unwrap().len(), 1);
    storage
        .append_messages("s-b", &[parity_msg("m-b-1", "s-b", 0, 220)])
        .await
        .unwrap();
}

#[tokio::test]
async fn in_memory_storage_traces_enforce_ids_session_match_and_uniqueness_atomically() {
    let storage = seed_two_parity_sessions().await;

    // 空 ID、session_id 不一致、批内重复主键 ID 均整批拒绝且不推进 updated_at_ms
    for bad_batch in [
        vec![
            parity_trace("t-ok", "s-a", 0, 900),
            parity_trace("   ", "s-a", 1, 901),
        ],
        vec![
            parity_trace("t-ok", "s-a", 0, 900),
            parity_trace("t-bad-sid", "s-b", 1, 901),
        ],
    ] {
        assert!(matches!(
            storage.append_traces("s-a", &bad_batch).await,
            Err(CoreError::InvalidInput { .. })
        ));
    }
    assert!(matches!(
        storage
            .append_traces(
                "s-a",
                &[
                    parity_trace("t-dup", "s-a", 0, 900),
                    parity_trace("t-dup", "s-a", 1, 901),
                ]
            )
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert!(storage.load_traces("s-a").await.unwrap().is_empty());
    assert_eq!(
        storage
            .get_session("s-a")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        100
    );

    // 合法写入后：同会话与跨会话重复主键 ID 均整批拒绝且不推进 updated_at_ms
    storage
        .append_traces("s-a", &[parity_trace("t-1", "s-a", 0, 300)])
        .await
        .unwrap();
    assert!(matches!(
        storage
            .append_traces(
                "s-a",
                &[
                    parity_trace("t-2", "s-a", 1, 400),
                    parity_trace("t-1", "s-a", 2, 500),
                ]
            )
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        storage
            .append_traces("s-b", &[parity_trace("t-1", "s-b", 0, 500)])
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert_eq!(storage.load_traces("s-a").await.unwrap().len(), 1);
    assert_eq!(
        storage
            .get_session("s-a")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        300
    );
}

fn mk_parity_png(salt: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(34);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&16u32.to_be_bytes());
    out.extend_from_slice(&12u32.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0, salt]);
    out
}

fn mk_parity_session(id: &str, ts: i64) -> SessionRecord {
    SessionRecord {
        id: id.into(),
        title: id.into(),
        model: None,
        workspace_root: None,
        approval_mode: agent_core::ApprovalMode::default(),
        created_at_ms: ts,
        updated_at_ms: ts,
    }
}

#[tokio::test]
async fn in_memory_storage_attachments_validation_and_dedup_parity() {
    use agent_core::{AttachmentContent, ContentBlock, Message, NewAttachment, Role};

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    for sid in ["s1", "s2"] {
        storage
            .create_session(mk_parity_session(sid, 1_000_000))
            .await
            .unwrap();
    }
    let b_shared = mk_parity_png(1);

    // 校验错误语义对拍：不存在会话 -> Storage；伪造扩展名 -> InvalidInput；非 User 角色 -> InvalidInput
    assert!(matches!(
        storage
            .persist_user_message_with_attachments(
                "missing",
                vec![NewAttachment {
                    filename: "a.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_shared.clone(),
                }],
                1_000,
                Box::new(|_| Message {
                    role: Role::User,
                    content: Vec::new()
                }),
            )
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        storage
            .persist_user_message_with_attachments(
                "s1",
                vec![NewAttachment {
                    filename: "forged.jpg".into(),
                    media_type: "image/png".into(),
                    bytes: b_shared.clone(),
                }],
                1_000,
                Box::new(|_| Message {
                    role: Role::User,
                    content: Vec::new()
                }),
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .persist_user_message_with_attachments(
                "s1",
                vec![NewAttachment {
                    filename: "a.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_shared.clone(),
                }],
                1_000,
                Box::new(|_| Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text { text: "bad".into() }],
                }),
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(
        storage
            .list_session_attachments("s1")
            .await
            .unwrap()
            .is_empty()
    );

    // 空会话 seq = 0、seq_no = 1、用户正文不脱敏、文件名清洗、SHA-256 与 SqliteStorage 精确一致
    let raw_secret_text = "keep sk-ant-api03-USERSECRET1234567890 intact";
    let mut b_200 = Vec::with_capacity(200);
    b_200.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    b_200.extend_from_slice(&13u32.to_be_bytes());
    b_200.extend_from_slice(b"IHDR");
    b_200.extend_from_slice(&64u32.to_be_bytes());
    b_200.extend_from_slice(&32u32.to_be_bytes());
    b_200.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b_200.resize(200, 7);

    let (m0, a0) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![
                NewAttachment {
                    filename: "/evil/path/[img]|1.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_shared.clone(),
                },
                NewAttachment {
                    filename: "multi-block.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_200,
                },
            ],
            1_000_000,
            Box::new(move |recs| {
                assert_eq!((recs[0].seq_no, recs[0].message_seq), (Some(1), 0));
                assert_eq!((recs[1].seq_no, recs[1].message_seq), (Some(2), 0));
                assert_eq!(recs[0].filename, "img1.png");
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: raw_secret_text.into(),
                    }],
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!((m0.id.as_str(), m0.seq), ("s1:msg:0", 0));
    assert_eq!(
        a0[0].sha256,
        "b4f508e7a145f966a4fa1772bb3ecfff7b3596e710ecf47c3e04b8e44ffbcc69"
    );
    assert_eq!(
        a0[1].sha256,
        "efb3560af58569e313869270a19009627abbeb5faea8f770fab52f9f2f8a4324"
    );
    assert_eq!(
        storage.load_attachment("s2", &a0[0].id).await.unwrap(),
        None
    );
    assert!(matches!(
        storage.load_attachment("s1", &a0[0].id).await.unwrap(),
        Some(AttachmentContent::Active { bytes, .. }) if bytes == b_shared
    ));
}

#[tokio::test]
async fn in_memory_storage_attachments_rewind_and_delete_parity() {
    use agent_core::{
        AttachmentCleanupReport, AttachmentContent, ContentBlock, Message, NewAttachment, Role,
    };

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    for sid in ["s1", "s2"] {
        storage
            .create_session(mk_parity_session(sid, 1_000_000))
            .await
            .unwrap();
    }
    let b_shared = mk_parity_png(1);
    let b_t1 = mk_parity_png(2);
    let b_s2 = mk_parity_png(3);

    let (_, a0) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![NewAttachment {
                filename: "shared.png".into(),
                media_type: "image/png".into(),
                bytes: b_shared.clone(),
            }],
            1_000_000,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    let (m1, a1) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![NewAttachment {
                filename: "t1.png".into(),
                media_type: "image/png".into(),
                bytes: b_t1.clone(),
            }],
            1_000_100,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "t1".into() }],
            }),
        )
        .await
        .unwrap();
    assert_eq!((m1.seq, a1[0].seq_no), (1, Some(2)));

    let (_, a_s2) = storage
        .persist_user_message_with_attachments(
            "s2",
            vec![
                NewAttachment {
                    filename: "shared.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_shared,
                },
                NewAttachment {
                    filename: "s2.png".into(),
                    media_type: "image/png".into(),
                    bytes: b_s2,
                },
            ],
            1_000_200,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(a_s2[0].sha256, a0[0].sha256);

    // rewind 截断 + 立即回收无引用 blob + 续编 seq_no；delete_session 立即回收独享 blob 并保留共享 blob
    storage.rewind_session_to("s1", 1, 1).await.unwrap();
    assert_eq!(
        storage.list_session_attachments("s1").await.unwrap().len(),
        1
    );
    assert_eq!(
        storage.cleanup_attachments(10_000_000, &[]).await.unwrap(),
        AttachmentCleanupReport::default(),
        "rewind_session_to 必须在事务内直接回收无引用 blob，不得滞留到 cleanup_attachments"
    );

    let (_, a1_new) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![NewAttachment {
                filename: "t1-new.png".into(),
                media_type: "image/png".into(),
                bytes: b_t1,
            }],
            1_000_300,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(a1_new[0].seq_no, Some(2));

    assert!(storage.delete_session("s2").await.unwrap());
    assert_eq!(
        storage.load_attachment("s2", &a_s2[1].id).await.unwrap(),
        None
    );
    assert_eq!(
        storage.cleanup_attachments(10_000_000, &[]).await.unwrap(),
        AttachmentCleanupReport::default(),
        "delete_session 必须在当次清理内直接回收 s2 独享 blob"
    );
    assert!(matches!(
        storage.load_attachment("s1", &a0[0].id).await.unwrap(),
        Some(AttachmentContent::Active { .. })
    ));
}

#[tokio::test]
async fn in_memory_storage_attachments_lru_tool_before_user_and_counter_parity() {
    use agent_core::{
        AttachmentCleanupReport, AttachmentContent, AttachmentOrigin, ContentBlock, Message,
        NewAttachment, Role,
    };

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    for (sid, ts) in [("s-old", 100_000), ("s-new", 900_000), ("s-run", 50_000)] {
        storage
            .create_session(mk_parity_session(sid, ts))
            .await
            .unwrap();
    }

    let (_, a_old_user) = storage
        .persist_user_message_with_attachments(
            "s-old",
            vec![NewAttachment {
                filename: "u1.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(4),
            }],
            100_000,
            Box::new(|recs| {
                let rec = &recs[0];
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::ImageRef {
                        attachment_id: rec.id.clone(),
                        seq_no: rec.seq_no.unwrap(),
                        filename: rec.filename.clone(),
                        media_type: rec.media_type.clone(),
                        byte_size: rec.byte_size,
                        width: rec.width,
                        height: rec.height,
                        reattached: false,
                    }],
                }
            }),
        )
        .await
        .unwrap();
    let a_old_tool = storage
        .persist_tool_attachment(
            "s-old",
            1,
            NewAttachment {
                filename: "t1.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(5),
            },
            100_000,
        )
        .await
        .unwrap();
    assert_eq!(a_old_tool.origin, AttachmentOrigin::Tool);
    assert_eq!(a_old_tool.seq_no, None);

    let (_, _a_new) = storage
        .persist_user_message_with_attachments(
            "s-new",
            vec![NewAttachment {
                filename: "new.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(1),
            }],
            900_000,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    let (_, a_run) = storage
        .persist_user_message_with_attachments(
            "s-run",
            vec![NewAttachment {
                filename: "run.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(6),
            }],
            50_000,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();

    let running = vec!["s-run".to_owned()];
    assert_eq!(
        storage.cleanup_attachments(102, &running).await.unwrap(),
        AttachmentCleanupReport {
            deleted_attachments: 1,
            deleted_blobs: 1,
            reclaimed_bytes: 34,
            deleted_orphan_files: 0,
        }
    );
    assert_eq!(
        storage
            .load_attachment("s-old", &a_old_tool.id)
            .await
            .unwrap(),
        None
    );
    assert!(matches!(
        storage
            .load_attachment("s-old", &a_old_user[0].id)
            .await
            .unwrap(),
        Some(AttachmentContent::Active { .. })
    ));

    assert_eq!(
        storage.cleanup_attachments(68, &running).await.unwrap(),
        AttachmentCleanupReport {
            deleted_attachments: 1,
            deleted_blobs: 1,
            reclaimed_bytes: 34,
            deleted_orphan_files: 0,
        }
    );
    let (_, a_old_u2) = storage
        .persist_user_message_with_attachments(
            "s-old",
            vec![NewAttachment {
                filename: "u2.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(7),
            }],
            950_000,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(a_old_u2[0].seq_no, Some(2));
    assert!(matches!(
        storage
            .load_attachment("s-run", &a_run[0].id)
            .await
            .unwrap(),
        Some(AttachmentContent::Active { .. })
    ));
}

#[tokio::test]
async fn in_memory_storage_tool_attachment_validation_and_origin_ordering_parity() {
    use agent_core::{AttachmentOrigin, CoreError, NewAttachment};

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    assert!(matches!(
        storage
            .persist_tool_attachment(
                " ",
                0,
                NewAttachment {
                    filename: "x.png".into(),
                    media_type: "image/png".into(),
                    bytes: mk_parity_png(1),
                },
                10,
            )
            .await
            .unwrap_err(),
        CoreError::InvalidInput { .. }
    ));
    assert!(matches!(
        storage
            .persist_tool_attachment(
                "missing-sess",
                0,
                NewAttachment {
                    filename: "x.png".into(),
                    media_type: "image/png".into(),
                    bytes: mk_parity_png(2),
                },
                10,
            )
            .await
            .unwrap_err(),
        CoreError::Storage { .. }
    ));

    storage
        .create_session(mk_parity_session("s-ord", 200_000))
        .await
        .unwrap();
    assert!(matches!(
        storage
            .persist_tool_attachment(
                "s-ord",
                0,
                NewAttachment {
                    filename: "bad.png".into(),
                    media_type: "image/png".into(),
                    bytes: b"bad".to_vec(),
                },
                200_010,
            )
            .await
            .unwrap_err(),
        CoreError::InvalidInput { .. }
    ));
    assert!(
        storage
            .list_session_attachments("s-ord")
            .await
            .unwrap()
            .is_empty()
    );

    let t0 = storage
        .persist_tool_attachment(
            "s-ord",
            0,
            NewAttachment {
                filename: "t0.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(3),
            },
            200_100,
        )
        .await
        .unwrap();
    let (_, u1) = storage
        .persist_user_message_with_attachments(
            "s-ord",
            vec![NewAttachment {
                filename: "u1.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(4),
            }],
            200_200,
            Box::new(|recs| agent_core::Message {
                role: agent_core::Role::User,
                content: vec![agent_core::ContentBlock::Text {
                    text: recs[0].id.clone(),
                }],
            }),
        )
        .await
        .unwrap();
    let listed = storage.list_session_attachments("s-ord").await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|r| (r.origin, r.seq_no, r.id.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (AttachmentOrigin::User, Some(1), u1[0].id.as_str()),
            (AttachmentOrigin::Tool, None, t0.id.as_str()),
        ]
    );
}

#[tokio::test]
async fn in_memory_storage_tool_attachment_id_collision_avoidance_parity() {
    use agent_core::NewAttachment;

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    // 部分 tool 附件被 LRU 清除后，同 message_seq 再写不得产生 ID 冲突
    storage
        .create_session(mk_parity_session("s-id", 100_000))
        .await
        .unwrap();
    let k0 = storage
        .persist_tool_attachment(
            "s-id",
            1,
            NewAttachment {
                filename: "k0.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(5),
            },
            100_000,
        )
        .await
        .unwrap();
    let k1 = storage
        .persist_tool_attachment(
            "s-id",
            1,
            NewAttachment {
                filename: "k1.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(6),
            },
            100_100,
        )
        .await
        .unwrap();
    storage
        .cleanup_attachments(k0.byte_size, &[])
        .await
        .unwrap();
    assert!(
        storage
            .load_attachment("s-id", &k0.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        storage
            .load_attachment("s-id", &k1.id)
            .await
            .unwrap()
            .is_some()
    );
    let k2 = storage
        .persist_tool_attachment(
            "s-id",
            1,
            NewAttachment {
                filename: "k2.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(7),
            },
            300_000,
        )
        .await
        .unwrap();
    assert_ne!(k2.id, k1.id);
    assert!(
        storage
            .load_attachment("s-id", &k2.id)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn in_memory_storage_rewind_after_lru_recomputes_counter_and_reclaims_tools_parity() {
    use agent_core::{ContentBlock, Message, NewAttachment, Role};

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    storage
        .create_session(mk_parity_session("s-rw", 100_000))
        .await
        .unwrap();

    // #1 写入后经 LRU 清掉 session_attachments 行（messages 保留 ImageRef(seq_no=1) 与计数器）
    let (_, u1) = storage
        .persist_user_message_with_attachments(
            "s-rw",
            vec![NewAttachment {
                filename: "u1.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(10),
            }],
            100_000,
            Box::new(|recs| {
                let rec = &recs[0];
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::ImageRef {
                        attachment_id: rec.id.clone(),
                        seq_no: rec.seq_no.expect("用户图必含 seq_no"),
                        filename: rec.filename.clone(),
                        media_type: rec.media_type.clone(),
                        byte_size: rec.byte_size,
                        width: rec.width,
                        height: rec.height,
                        reattached: false,
                    }],
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!(u1[0].seq_no, Some(1));
    storage.cleanup_attachments(0, &[]).await.unwrap();

    // 再写入 #2 与 tool 附件，随后回退至 msg_seq=1 应同时回收 u2 与 t2 并从 #1 后继续续编为 #2
    let (_, u2) = storage
        .persist_user_message_with_attachments(
            "s-rw",
            vec![NewAttachment {
                filename: "u2.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(11),
            }],
            100_100,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(u2[0].seq_no, Some(2));
    let t2 = storage
        .persist_tool_attachment(
            "s-rw",
            1,
            NewAttachment {
                filename: "t2.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(12),
            },
            100_200,
        )
        .await
        .unwrap();

    storage.rewind_session_to("s-rw", 1, 1).await.unwrap();
    assert!(
        storage
            .load_attachment("s-rw", &u2[0].id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        storage
            .load_attachment("s-rw", &t2.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        storage
            .list_session_attachments("s-rw")
            .await
            .unwrap()
            .is_empty()
    );

    let (_, u_after) = storage
        .persist_user_message_with_attachments(
            "s-rw",
            vec![NewAttachment {
                filename: "u_after.png".into(),
                media_type: "image/png".into(),
                bytes: mk_parity_png(13),
            }],
            100_300,
            Box::new(|_| Message {
                role: Role::User,
                content: Vec::new(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(u_after[0].seq_no, Some(2));
}
