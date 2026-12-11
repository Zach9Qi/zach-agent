#![cfg(test)]
#![allow(clippy::too_many_lines)]

use agent_core::{
    ContentBlock, CoreError, Message, Role, SessionRecord, Storage, StoredMessage, TokenUsage,
    ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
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
                    cost_micro_usd: None,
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
                    cost_micro_usd: None,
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
                    turn_seq, run_id, status
                 ) VALUES ('bad-t', 'corrupt', -1, NULL, 10, NULL, 1, 1, NULL, NULL, NULL, NULL, '[]', 3,
                           0, 'r', 'completed')",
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
