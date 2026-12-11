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
