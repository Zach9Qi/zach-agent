#![cfg(test)]
#![allow(clippy::too_many_lines)]

use agent_core::{
    ApprovalMode, ContentBlock, CoreError, Message, Role, SessionRecord, Storage, StoredMessage,
    TokenUsage, ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord,
    TraceToolStatus,
};
use serde_json::json;

use crate::snapshots::{i64_to_u32, i64_to_u64, role_to_str, u64_to_i64};

use super::SqliteStorage;

#[test]
fn open_rejects_empty_blank_and_memory_paths_and_debug_works() {
    assert!(matches!(
        SqliteStorage::open(""),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        SqliteStorage::open("   "),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        SqliteStorage::open(":memory:"),
        Err(CoreError::InvalidInput { .. })
    ));

    let mem = SqliteStorage::open_in_memory().expect("打开内存库失败");
    let dbg = format!("{mem:?}");
    assert!(dbg.contains("SqliteStorage"));
    assert!(dbg.contains(":memory:"));
}

#[test]
fn integer_bounds_and_role_mapping_helpers() {
    assert_eq!(u64_to_i64("seq", 0).expect("0 合法"), 0);
    assert_eq!(
        u64_to_i64("seq", i64::MAX as u64).expect("i64::MAX 合法"),
        i64::MAX
    );
    assert!(matches!(
        u64_to_i64("seq", (i64::MAX as u64) + 1),
        Err(CoreError::InvalidInput { .. })
    ));

    assert_eq!(i64_to_u64("col", 42).expect("正数合法"), 42);
    assert!(matches!(
        i64_to_u64("col", -1),
        Err(CoreError::Storage { .. })
    ));

    assert_eq!(
        i64_to_u32("step", u32::MAX as i64).expect("u32::MAX 合法"),
        u32::MAX
    );
    assert!(matches!(
        i64_to_u32("step", -1),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        i64_to_u32("step", i64::from(u32::MAX) + 1),
        Err(CoreError::Storage { .. })
    ));

    assert_eq!(role_to_str(Role::User), "user");
    assert_eq!(role_to_str(Role::Assistant), "assistant");
    assert_eq!(role_to_str(Role::Tool), "tool");
}

#[tokio::test]
async fn in_memory_storage_roundtrip_and_validation_errors() {
    let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
    storage
        .create_session(SessionRecord {
            id: "s-mem".into(),
            title: "内存会话".into(),
            model: Some("gpt-5".into()),
            workspace_root: None,
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .expect("创建内存会话失败");

    storage
        .append_messages(
            "s-mem",
            &[StoredMessage {
                id: "m1".into(),
                session_id: "s-mem".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "ping".into(),
                    }],
                },
                created_at_ms: 20,
            }],
        )
        .await
        .expect("写入内存消息失败");

    // 空 message.id 与空 trace.id 以及工具耗时越界都应返回 InvalidInput。
    assert!(matches!(
        storage
            .append_messages(
                "s-mem",
                &[StoredMessage {
                    id: "  ".into(),
                    session_id: "s-mem".into(),
                    seq: 1,
                    message: Message {
                        role: Role::User,
                        content: vec![],
                    },
                    created_at_ms: 21,
                }]
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    assert!(matches!(
        storage
            .append_traces(
                "s-mem",
                &[TraceEntry {
                    run_id: String::new(),
                    turn_seq: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    id: "".into(),
                    session_id: "s-mem".into(),
                    step_index: 0,
                    request_model: None,
                    model: None,
                    duration_ms: 1,
                    first_token_ms: None,
                    model_duration_ms: None,
                    stop_reason: None,
                    usage: TokenUsage::default(),
                    tool_calls: Vec::new(),
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    context_fingerprint: None,
                    cost_micro_usd: None,
                    attempts: Vec::new(),
                    created_at_ms: 22,
                }]
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    assert!(matches!(
        storage
            .append_traces(
                "s-mem",
                &[TraceEntry {
                    run_id: String::new(),
                    turn_seq: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    id: "tr-bad-call-dur".into(),
                    session_id: "s-mem".into(),
                    step_index: 0,
                    request_model: None,
                    model: None,
                    duration_ms: 1,
                    first_token_ms: None,
                    model_duration_ms: None,
                    stop_reason: None,
                    usage: TokenUsage::default(),
                    tool_calls: vec![TraceToolRecord {
                        tool_use_id: "tu1".into(),
                        tool_name: "t".into(),
                        arguments: json!({}),
                        output: ToolOutput {
                            content: vec![ToolResultContent::Text("x".into())],
                            is_error: false,
                            display_text: None,
                        },
                        duration_ms: u64::MAX,
                        status: TraceToolStatus::Completed,
                    }],
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    context_fingerprint: None,
                    cost_micro_usd: None,
                    attempts: Vec::new(),
                    created_at_ms: 22,
                }]
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    let loaded = storage.load_messages("s-mem").await.expect("读消息失败");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, "m1");

    // rename_session 与 delete_session 入参校验及内存库闭环。
    assert!(matches!(
        storage.rename_session("  ", "合法标题").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.rename_session("s-mem", "   ").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.delete_session("").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert_eq!(
        storage
            .rename_session("missing", "标题")
            .await
            .expect("重命名不存在会话不应报错"),
        None
    );

    let before = storage
        .get_session("s-mem")
        .await
        .expect("读取 s-mem 失败")
        .expect("s-mem 应存在");
    let renamed = storage
        .rename_session("s-mem", "改名后的内存会话")
        .await
        .expect("重命名 s-mem 失败")
        .expect("应返回更新记录");
    assert_eq!(renamed.title, "改名后的内存会话");
    assert_eq!(
        renamed.updated_at_ms, before.updated_at_ms,
        "重命名不得改变 updated_at_ms"
    );

    // update_session_workspace 入参校验与不改 updated_at_ms 语义。
    assert!(matches!(
        storage
            .update_session_workspace("  ", Some("/work/repo"))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.update_session_workspace("s-mem", Some("   ")).await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .update_session_workspace("s-mem", Some("/bad\0ws"))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert_eq!(
        storage
            .update_session_workspace("missing", Some("/work/repo"))
            .await
            .expect("更新不存在会话不应报错"),
        None
    );
    let bound = storage
        .update_session_workspace("s-mem", Some("/work/repo"))
        .await
        .expect("绑定工作区失败")
        .expect("应返回更新记录");
    assert_eq!(bound.workspace_root.as_deref(), Some("/work/repo"));
    assert_eq!(
        bound.updated_at_ms, before.updated_at_ms,
        "绑定工作区不得改变 updated_at_ms"
    );
    let unbound = storage
        .update_session_workspace("s-mem", None)
        .await
        .expect("解除工作区绑定失败")
        .expect("应返回更新记录");
    assert_eq!(unbound.workspace_root, None);
    assert_eq!(unbound.updated_at_ms, before.updated_at_ms);

    assert!(
        storage
            .delete_session("s-mem")
            .await
            .expect("首次删除 s-mem 应成功")
    );
    assert!(
        !storage
            .delete_session("s-mem")
            .await
            .expect("重复删除 s-mem 应幂等返回 false")
    );
    assert!(
        storage
            .load_messages("s-mem")
            .await
            .expect("删除后查消息应为空")
            .is_empty()
    );
}

#[tokio::test]
async fn corrupted_db_rows_return_storage_error_without_panicking() {
    let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
    storage
        .create_session(SessionRecord {
            id: "corrupt".into(),
            title: "损坏行测试".into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("创建会话失败");

    // 直接注入非法 message_json 与非法 trace stop_reason_json。
    {
        let guard = storage.conn.lock().await;
        guard
            .execute(
                "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms)
                 VALUES ('bad-m', 'corrupt', 0, 'user', '{not-json', 2)",
                [],
            )
            .expect("注入损坏消息失败");
        guard
            .execute(
                "INSERT INTO traces (
                    id, session_id, step_index, model, duration_ms, stop_reason_json,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                    turn_seq, run_id, status, attempts_json
                 ) VALUES ('bad-t', 'corrupt', -1, NULL, 10, NULL, 1, 1, NULL, NULL, NULL, NULL, '[]', 3,
                           0, 'r', 'completed', '[]')",
                [],
            )
            .expect("注入损坏 Trace 失败");
    }

    assert!(matches!(
        storage.load_messages("corrupt").await,
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        storage.load_traces("corrupt").await,
        Err(CoreError::Storage { .. })
    ));
}

#[tokio::test]
async fn corrupt_row_decode_matrix_and_overflow_inputs_return_expected_errors() {
    use agent_core::{
        CompactionDetails, CompactionRecord, CompactionTriggerKind, FileSnapshotPreState,
        FileSnapshotRecord,
    };

    let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
    storage
        .create_session(SessionRecord {
            id: "s-matrix".into(),
            title: "解码矩阵".into(),
            model: Some("gpt-5".into()),
            workspace_root: Some("/ws".into()),
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    storage
        .append_messages(
            "s-matrix",
            &[StoredMessage {
                id: "m-ok".into(),
                session_id: "s-matrix".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text { text: "hi".into() }],
                },
                created_at_ms: 101,
            }],
        )
        .await
        .unwrap();
    storage
        .append_file_snapshots(
            "s-matrix",
            &[FileSnapshotRecord {
                id: "snap-ok".into(),
                session_id: "s-matrix".into(),
                turn_seq: 0,
                run_id: "r1".into(),
                workspace_root: "/ws".into(),
                canonical_path: "/ws/a.txt".into(),
                relative_path: Some("a.txt".into()),
                inside_workspace: true,
                path_key: "/ws/a.txt".into(),
                pre_state: FileSnapshotPreState::Absent,
                created_parents: Vec::new(),
                created_at_ms: 102,
            }],
        )
        .await
        .unwrap();
    storage
        .append_traces(
            "s-matrix",
            &[TraceEntry {
                id: "tr-ok".into(),
                session_id: "s-matrix".into(),
                run_id: "r1".into(),
                turn_seq: 0,
                step_index: 0,
                status: TraceStepStatus::Completed,
                error: None,
                request_model: Some("gpt-5".into()),
                model: Some("gpt-5".into()),
                duration_ms: 10,
                first_token_ms: Some(2),
                model_duration_ms: Some(8),
                stop_reason: Some(agent_core::StopReason::EndTurn),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_read_tokens: Some(1),
                    cache_creation_tokens: Some(1),
                    reasoning_tokens: Some(1),
                    total_tokens: Some(15),
                },
                tool_calls: vec![TraceToolRecord {
                    tool_use_id: "tu1".into(),
                    tool_name: "read".into(),
                    arguments: json!({}),
                    output: ToolOutput {
                        content: vec![ToolResultContent::Text("x".into())],
                        is_error: false,
                        display_text: None,
                    },
                    status: TraceToolStatus::Completed,
                    duration_ms: 1,
                }],
                context_through_seq: Some(0),
                context_hard_truncated: false,
                context_compaction_id: None,
                context_fingerprint: Some("fp-matrix".into()),
                cost_micro_usd: Some(50),
                attempts: Vec::new(),
                created_at_ms: 103,
            }],
        )
        .await
        .unwrap();
    storage
        .append_compaction(&CompactionRecord {
            id: "cmp-ok".into(),
            session_id: "s-matrix".into(),
            anchor_turn_seq: 0,
            source_max_seq: 0,
            first_kept_seq: 1,
            summary_text: "摘要".into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Manual,
                model: Some("gpt-5".into()),
                tokens_before: 100,
                tokens_after: 20,
                usage: None,
                cost_micro_usd: Some(25),
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: None,
                active_skill_ids: Vec::new(),
            },
            created_at_ms: 104,
        })
        .await
        .unwrap();

    // 1. messages.seq 负数
    {
        let conn = storage.conn.lock().await;
        conn.execute("UPDATE messages SET seq = -1 WHERE id = 'm-ok'", [])
            .unwrap();
    }
    assert!(matches!(
        storage.load_messages("s-matrix").await,
        Err(CoreError::Storage { .. })
    ));

    // 2. file_snapshots 解码损坏矩阵（可达 6 种非法状态均须报错）
    for (mutate, restore) in [
        (
            "UPDATE file_snapshots SET inside_workspace = 2 WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET inside_workspace = 1 WHERE id = 'snap-ok'",
        ),
        (
            "UPDATE file_snapshots SET pre_state_kind = 'bytes', pre_content_blob = NULL WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET pre_state_kind = 'absent', pre_content_blob = NULL WHERE id = 'snap-ok'",
        ),
        (
            "UPDATE file_snapshots SET pre_state_kind = 'oversized', oversized_byte_len = NULL WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET pre_state_kind = 'absent', oversized_byte_len = NULL WHERE id = 'snap-ok'",
        ),
        (
            "UPDATE file_snapshots SET pre_state_kind = 'oversized', oversized_byte_len = -5 WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET pre_state_kind = 'absent', oversized_byte_len = NULL WHERE id = 'snap-ok'",
        ),
        (
            "UPDATE file_snapshots SET pre_state_kind = 'bogus' WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET pre_state_kind = 'absent' WHERE id = 'snap-ok'",
        ),
        (
            "UPDATE file_snapshots SET created_parents_json = '{bad' WHERE id = 'snap-ok'",
            "UPDATE file_snapshots SET created_parents_json = '[]' WHERE id = 'snap-ok'",
        ),
    ] {
        {
            let conn = storage.conn.lock().await;
            conn.execute(mutate, []).unwrap();
        }
        assert!(
            matches!(
                storage.load_file_snapshots_from("s-matrix", 0).await,
                Err(CoreError::Storage { .. })
            ),
            "快照篡改 `{mutate}` 必须返回 CoreError::Storage"
        );
        {
            let conn = storage.conn.lock().await;
            conn.execute(restore, []).unwrap();
        }
    }

    // 3. traces 整型负值、非法枚举、损坏 JSON 矩阵
    for (mutate, restore) in [
        (
            "UPDATE traces SET duration_ms = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET duration_ms = 10 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET input_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET input_tokens = 10 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET output_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET output_tokens = 5 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET cache_read_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET cache_read_tokens = 1 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET cache_creation_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET cache_creation_tokens = 1 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET reasoning_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET reasoning_tokens = 1 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET total_tokens = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET total_tokens = 15 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET turn_seq = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET turn_seq = 0 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET first_token_ms = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET first_token_ms = 2 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET model_duration_ms = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET model_duration_ms = 8 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET context_through_seq = -1 WHERE id = 'tr-ok'",
            "UPDATE traces SET context_through_seq = 0 WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET stop_reason_json = '{bad' WHERE id = 'tr-ok'",
            "UPDATE traces SET stop_reason_json = NULL WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET tool_calls_json = '{bad' WHERE id = 'tr-ok'",
            "UPDATE traces SET tool_calls_json = '[]' WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET attempts_json = '{bad' WHERE id = 'tr-ok'",
            "UPDATE traces SET attempts_json = '[]' WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET status = 'unknown' WHERE id = 'tr-ok'",
            "UPDATE traces SET status = 'completed' WHERE id = 'tr-ok'",
        ),
        (
            "UPDATE traces SET context_hard_truncated = 9 WHERE id = 'tr-ok'",
            "UPDATE traces SET context_hard_truncated = 0 WHERE id = 'tr-ok'",
        ),
    ] {
        {
            let conn = storage.conn.lock().await;
            conn.execute(mutate, []).unwrap();
        }
        assert!(
            matches!(
                storage.load_traces("s-matrix").await,
                Err(CoreError::Storage { .. })
            ),
            "Trace 篡改 `{mutate}` 必须返回 CoreError::Storage"
        );
        {
            let conn = storage.conn.lock().await;
            conn.execute(restore, []).unwrap();
        }
    }

    // 4. session_compactions 负值、域校验破坏、损坏 details_json（含 costs 双查询）
    for (mutate, restore, expect_cost_err) in [
        (
            "UPDATE session_compactions SET anchor_turn_seq = -1 WHERE id = 'cmp-ok'",
            "UPDATE session_compactions SET anchor_turn_seq = 0 WHERE id = 'cmp-ok'",
            false,
        ),
        (
            "UPDATE session_compactions SET source_max_seq = -1 WHERE id = 'cmp-ok'",
            "UPDATE session_compactions SET source_max_seq = 0 WHERE id = 'cmp-ok'",
            false,
        ),
        (
            "UPDATE session_compactions SET first_kept_seq = -1 WHERE id = 'cmp-ok'",
            "UPDATE session_compactions SET first_kept_seq = 1 WHERE id = 'cmp-ok'",
            false,
        ),
        (
            "UPDATE session_compactions SET first_kept_seq = 0, source_max_seq = 0 WHERE id = 'cmp-ok'",
            "UPDATE session_compactions SET first_kept_seq = 1, source_max_seq = 0 WHERE id = 'cmp-ok'",
            false,
        ),
        (
            "UPDATE session_compactions SET details_json = '{bad' WHERE id = 'cmp-ok'",
            "UPDATE session_compactions SET details_json = '{\"triggerKind\":\"manual\",\"tokensBefore\":100,\"tokensAfter\":20,\"costMicroUsd\":25}' WHERE id = 'cmp-ok'",
            true,
        ),
    ] {
        {
            let conn = storage.conn.lock().await;
            conn.execute(mutate, []).unwrap();
        }
        assert!(
            matches!(
                storage.load_compactions("s-matrix").await,
                Err(CoreError::Storage { .. })
            ),
            "压缩篡改 `{mutate}` 必须拦截为 CoreError::Storage"
        );
        if expect_cost_err {
            assert!(matches!(
                storage.load_session_cost_micro_usd("s-matrix").await,
                Err(CoreError::Storage { .. })
            ));
            assert!(matches!(
                storage.load_all_session_costs_micro_usd().await,
                Err(CoreError::Storage { .. })
            ));
        }
        {
            let conn = storage.conn.lock().await;
            conn.execute(restore, []).unwrap();
        }
    }

    // 5. u64 > i64::MAX 入参溢出校验
    assert!(matches!(
        storage
            .append_file_snapshots(
                "s-matrix",
                &[FileSnapshotRecord {
                    id: "snap-ovf".into(),
                    session_id: "s-matrix".into(),
                    turn_seq: (i64::MAX as u64) + 1,
                    run_id: "r1".into(),
                    workspace_root: "/ws".into(),
                    canonical_path: "/ws/b.txt".into(),
                    relative_path: None,
                    inside_workspace: false,
                    path_key: "/ws/b.txt".into(),
                    pre_state: FileSnapshotPreState::Oversized {
                        byte_len: (i64::MAX as u64) + 1,
                    },
                    created_parents: Vec::new(),
                    created_at_ms: 200,
                }],
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.rewind_session_to("s-matrix", u64::MAX, 0).await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.rewind_session_to("s-matrix", 0, u64::MAX).await,
        Err(CoreError::InvalidInput { .. })
    ));
}
