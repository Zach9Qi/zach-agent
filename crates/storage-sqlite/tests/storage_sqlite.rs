//! T-016 SQLite 会话与 Trace 存储集成测试：
//! 覆盖文件重开重启恢复、高版本与旧版本零侵入拒绝、批量事务原子回滚、并发 WAL 读写、
//! Trace 脱敏后原生 SQL 直查与 IR/Base64 无损边界，以及附件/压缩/计费与回退恢复契约。

use std::sync::Arc;

use agent_core::{
    ApprovalMode, ContentBlock, CoreError, ImageSource, Message, ProtocolKind, ReasoningOpaque,
    Role, RunOutcome, SessionRecord, StopReason, Storage, StoredMessage, TokenUsage, ToolOutput,
    ToolResultContent, TraceAttemptRecord, TraceAttemptStatus, TraceEntry, TraceStepStatus,
    TraceToolRecord, TraceToolStatus,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use storage_sqlite::{CURRENT_SCHEMA_VERSION, SqliteStorage};
use tempfile::TempDir;

fn temp_db_path() -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("创建临时目录失败");
    let path = dir.path().join("zach-agent.sqlite");
    (dir, path)
}

fn make_session(
    id: &str,
    title: &str,
    model: Option<&str>,
    created: i64,
    updated: i64,
) -> SessionRecord {
    SessionRecord {
        id: id.to_owned(),
        title: title.to_owned(),
        model: model.map(str::to_owned),
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: created,
        updated_at_ms: updated,
    }
}

fn text_message(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn plain_trace(id: &str, session_id: &str, step_index: u32, created_at_ms: i64) -> TraceEntry {
    TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: id.into(),
        session_id: session_id.into(),
        step_index,
        request_model: None,
        model: None,
        duration_ms: 50,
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
        created_at_ms,
    }
}

fn sample_reopen_messages() -> (StoredMessage, StoredMessage, StoredMessage) {
    let msg_user = StoredMessage {
        id: "m-0".into(),
        session_id: "sess-old".into(),
        seq: 0,
        message: Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "帮我检查这张截图".into(),
                },
                ContentBlock::ImageRef {
                    sha256: "a".repeat(64),
                    media_type: "image/png".into(),
                    byte_size: 512,
                    width: 800,
                    height: 600,
                },
                ContentBlock::Image {
                    source: ImageSource::Url {
                        url: "https://example.com/assets/diagram.png?w=800".into(),
                    },
                },
            ],
        },
        created_at_ms: 1100,
    };

    let msg_assistant = StoredMessage {
        id: "m-1".into(),
        session_id: "sess-old".into(),
        seq: 1,
        message: Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "先用 Anthropic 签名思考".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_anthropic_raw_payload_001".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::Thinking {
                    text: "再用 Responses 推理块".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_responses_payload_002".into(),
                        item_id: Some("rs_item_002".into()),
                    }),
                },
                ContentBlock::Thinking {
                    text: "无签名思考".into(),
                    opaque: None,
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_redacted_payload_003".into(),
                        item_id: Some("rs_item_003".into()),
                    },
                },
                ContentBlock::ToolUse {
                    id: "call_1".into(),
                    name: "read_file".into(),
                    input: json!({"path": "README.md", "lines": [1, 20]}),
                },
            ],
        },
        created_at_ms: 1500,
    };

    let msg_tool = StoredMessage {
        id: "m-2".into(),
        session_id: "sess-old".into(),
        seq: 2,
        message: Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![
                    ToolResultContent::Text("文件内容正文".into()),
                    ToolResultContent::ImageRef(agent_core::ToolImageRef {
                        sha256: "b".repeat(64),
                        media_type: "image/jpeg".into(),
                        width: 640,
                        height: 480,
                        byte_size: 1024,
                    }),
                ],
                is_error: false,
            }],
        },
        created_at_ms: 1200,
    };
    (msg_user, msg_assistant, msg_tool)
}

fn sample_reopen_traces() -> (TraceEntry, TraceEntry, TraceEntry, TraceEntry) {
    let trace_step1 = TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: "tr-step1".into(),
        session_id: "sess-old".into(),
        step_index: 1,
        request_model: None,
        model: None,
        duration_ms: 420,
        first_token_ms: Some(110),
        model_duration_ms: Some(400),
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage {
            input_tokens: 300,
            output_tokens: 120,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            reasoning_tokens: Some(45),
            total_tokens: Some(420),
        },
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 5000,
    };
    let trace_step0_b = TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: "tr-step0-b".into(),
        session_id: "sess-old".into(),
        step_index: 0,
        request_model: Some("claude-3-7-sonnet".into()),
        model: Some("claude-3-7-sonnet-20250219".into()),
        duration_ms: 950,
        first_token_ms: Some(200),
        model_duration_ms: Some(900),
        stop_reason: Some(StopReason::ToolUse),
        usage: TokenUsage {
            input_tokens: 512,
            output_tokens: 88,
            cache_read_tokens: Some(256),
            cache_creation_tokens: Some(64),
            reasoning_tokens: None,
            total_tokens: Some(600),
        },
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "call_1".into(),
            tool_name: "read_file".into(),
            arguments: json!({"path": "README.md"}),
            output: ToolOutput {
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
                display_text: None,
            },
            duration_ms: 18,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: Some("0123456789abcdef0123456789abcdef".into()),
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 4000,
    };
    let trace_step0_early_z = TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: "tr-step0-z".into(),
        session_id: "sess-old".into(),
        step_index: 0,
        request_model: Some("claude-3-7-sonnet".into()),
        model: Some("claude-3-7-sonnet".into()),
        duration_ms: 80,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: None,
        usage: TokenUsage {
            input_tokens: 5,
            output_tokens: 2,
            ..TokenUsage::default()
        },
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 3500,
    };
    let trace_step0_a = TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: "tr-step0-a".into(),
        session_id: "sess-old".into(),
        step_index: 0,
        request_model: Some("claude-3-7-sonnet".into()),
        model: Some("claude-3-7-sonnet".into()),
        duration_ms: 100,
        first_token_ms: Some(30),
        model_duration_ms: Some(95),
        stop_reason: Some(StopReason::Other("custom_reason".into())),
        usage: TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            reasoning_tokens: None,
            total_tokens: None,
        },
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 4000,
    };
    (
        trace_step1,
        trace_step0_b,
        trace_step0_early_z,
        trace_step0_a,
    )
}

#[tokio::test]
async fn reopen_file_restores_sessions_ir_messages_traces_and_updated_at() {
    let (_dir, db_path) = temp_db_path();

    let s_old = make_session(
        "sess-old",
        "较早会话",
        Some("claude-3-7-sonnet"),
        1000,
        1000,
    );
    let s_tie_b = make_session("sess-b", "同时间戳 B", Some("gpt-5"), 2000, 3000);
    let s_tie_a = make_session("sess-a", "同时间戳 A", None, 2000, 3000);
    let s_tie_newer_created = make_session("sess-c", "同更新更晚创建", Some("gpt-4.1"), 2500, 3000);

    let (msg_user, msg_assistant, msg_tool) = sample_reopen_messages();
    let (trace_step1, trace_step0_b, trace_step0_early_z, trace_step0_a) = sample_reopen_traces();

    {
        let storage = SqliteStorage::open(&db_path).expect("首次打开数据库失败");
        for sess in [&s_old, &s_tie_b, &s_tie_a, &s_tie_newer_created] {
            storage
                .create_session(sess.clone())
                .await
                .expect("创建会话失败");
        }
        // 故意乱序写入 seq，验证 load_messages 按 seq ASC 返回。
        storage
            .append_messages(
                "sess-old",
                &[msg_tool.clone(), msg_user.clone(), msg_assistant.clone()],
            )
            .await
            .expect("追加消息失败");
        // 追加较旧时间戳消息，确认 updated_at_ms 保持最大值 1500 不倒退。
        let old_followup = StoredMessage {
            id: "m-3".into(),
            session_id: "sess-old".into(),
            seq: 3,
            message: text_message(Role::Assistant, "完成"),
            created_at_ms: 900,
        };
        storage
            .append_messages("sess-old", &[old_followup])
            .await
            .expect("追加较旧消息失败");
        let mid_session = storage
            .get_session("sess-old")
            .await
            .expect("查询会话失败")
            .expect("应存在 sess-old");
        assert_eq!(
            mid_session.updated_at_ms, 1500,
            "追加较旧时间戳不应导致 sessions.updated_at_ms 倒退"
        );

        // 故意乱序写入 trace（含同 step_index 但 id 字典序与 created_at_ms 相反的条目），
        // 验证排序与 updated_at_ms 推进至 5000。
        storage
            .append_traces(
                "sess-old",
                &[
                    trace_step1.clone(),
                    trace_step0_b.clone(),
                    trace_step0_a.clone(),
                    trace_step0_early_z.clone(),
                ],
            )
            .await
            .expect("追加 Trace 失败");
    }

    // 模拟进程重启，重新打开同一单文件数据库。
    let reopened = SqliteStorage::open(&db_path).expect("重开数据库失败");

    assert_eq!(
        reopened
            .get_session("does-not-exist")
            .await
            .expect("查询不存在会话不应报错"),
        None
    );
    assert!(
        reopened
            .load_messages("does-not-exist")
            .await
            .expect("读取不存在会话消息应返回空列表")
            .is_empty()
    );
    assert!(
        reopened
            .load_traces("does-not-exist")
            .await
            .expect("读取不存在会话 Trace 应返回空列表")
            .is_empty()
    );

    let sessions = reopened.list_sessions().await.expect("列出会话失败");
    let ordered_ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ordered_ids,
        vec!["sess-old", "sess-c", "sess-a", "sess-b"],
        "会话列表必须按 updated_at_ms DESC, created_at_ms DESC, id ASC 排序"
    );
    assert_eq!(sessions[0].updated_at_ms, 5000);
    assert_eq!(
        reopened
            .get_session("sess-old")
            .await
            .expect("重开后读取 sess-old 失败"),
        Some(sessions[0].clone())
    );

    let loaded_msgs = reopened
        .load_messages("sess-old")
        .await
        .expect("重开后读取消息失败");
    assert_eq!(loaded_msgs.len(), 4);
    assert_eq!(loaded_msgs[0], msg_user);
    assert_eq!(loaded_msgs[1], msg_assistant);
    assert_eq!(loaded_msgs[2], msg_tool);
    assert_eq!(loaded_msgs[3].seq, 3);

    let loaded_traces = reopened
        .load_traces("sess-old")
        .await
        .expect("重开后读取 Trace 失败");
    assert_eq!(
        loaded_traces,
        vec![
            trace_step0_early_z,
            trace_step0_a,
            trace_step0_b,
            trace_step1
        ],
        "Trace 必须按 step_index ASC, created_at_ms ASC, id ASC 排序"
    );

    // 通过原生 SQL 核验冗余只读索引列 messages.role 的落盘值。
    drop(reopened);
    let raw = Connection::open(&db_path).expect("原生连接打开数据库失败");
    let mut role_stmt = raw
        .prepare("SELECT seq, role FROM messages WHERE session_id = 'sess-old' ORDER BY seq ASC")
        .expect("准备 role 查询失败");
    let roles: Vec<(i64, String)> = role_stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("执行 role 查询失败")
        .collect::<Result<Vec<_>, _>>()
        .expect("收集 role 列失败");
    assert_eq!(
        roles,
        vec![
            (0, "user".into()),
            (1, "assistant".into()),
            (2, "tool".into()),
            (3, "assistant".into()),
        ],
        "messages.role 冗余列必须准确落盘"
    );
}

#[tokio::test]
async fn rejects_future_and_negative_schema_versions_and_reopen_is_idempotent() {
    // 1. 当前版本幂等重开与 PRAGMA 验证。
    let (_dir1, current_path) = temp_db_path();
    {
        let storage = SqliteStorage::open(&current_path).expect("首次打开失败");
        storage
            .create_session(make_session("s1", "主会话", None, 100, 100))
            .await
            .expect("创建会话失败");
        storage
            .append_messages(
                "s1",
                &[StoredMessage {
                    id: "m1".into(),
                    session_id: "s1".into(),
                    seq: 0,
                    message: text_message(Role::User, "hello"),
                    created_at_ms: 110,
                }],
            )
            .await
            .expect("写入消息失败");
    }
    // 再次打开应幂等且数据完好。
    let reopened = SqliteStorage::open(&current_path).expect("二次重开失败");
    assert_eq!(
        reopened
            .load_messages("s1")
            .await
            .expect("读消息失败")
            .len(),
        1
    );
    drop(reopened);

    let raw = Connection::open(&current_path).expect("原生连接打开失败");
    let version: i32 = raw
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("读取 user_version 失败");
    assert_eq!(
        version,
        i32::try_from(CURRENT_SCHEMA_VERSION).expect("版本不超 i32")
    );
    let journal_mode: String = raw
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .expect("读取 journal_mode 失败");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    // 验证表结构上的 ON DELETE CASCADE 外键约束生效。
    raw.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("开启外键失败");
    raw.execute("DELETE FROM sessions WHERE id = 's1'", [])
        .expect("删除会话失败");
    let remaining_msgs: i64 = raw
        .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .expect("统计剩余消息失败");
    assert_eq!(remaining_msgs, 0, "删除会话后应级联清理 messages");
    drop(raw);

    // 2. user_version = 99（未来版本）拒绝打开且零覆盖。
    let (_dir2, future_path) = temp_db_path();
    {
        let raw = Connection::open(&future_path).expect("创建未来版本库失败");
        raw.execute_batch(
            "CREATE TABLE sentinel (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             INSERT INTO sentinel (k, v) VALUES ('keep', 'untouched');
             PRAGMA user_version = 99;",
        )
        .expect("初始化未来版本库失败");
    }
    let err = SqliteStorage::open(&future_path).expect_err("必须拒绝 user_version = 99");
    assert!(
        matches!(err, CoreError::Storage { .. }),
        "高版本拒绝应返回 CoreError::Storage，实际：{err:?}"
    );
    {
        let raw = Connection::open(&future_path).expect("校验未来版本库失败");
        let version: i32 = raw
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .expect("读 user_version 失败");
        assert_eq!(version, 99, "拒绝打开后不得篡改 user_version");
        let sentinel: String = raw
            .query_row("SELECT v FROM sentinel WHERE k = 'keep'", [], |row| {
                row.get(0)
            })
            .expect("未来版本库既有数据必须完好");
        assert_eq!(sentinel, "untouched");
        let journal_mode: String = raw
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .expect("读 journal_mode 失败");
        assert_ne!(
            journal_mode.to_ascii_lowercase(),
            "wal",
            "拒绝打开未来版本时不得先修改文件 journal_mode"
        );
    }

    // 3. user_version = -1（非法负版本）同样拒绝且不覆盖。
    let (_dir3, neg_path) = temp_db_path();
    {
        let raw = Connection::open(&neg_path).expect("创建负版本库失败");
        raw.execute_batch("PRAGMA user_version = -1;")
            .expect("写入负版本失败");
    }
    let neg_err = SqliteStorage::open(&neg_path).expect_err("必须拒绝负 user_version");
    assert!(matches!(neg_err, CoreError::Storage { .. }));
}

#[tokio::test]
async fn batch_append_rolls_back_atomically_on_fk_or_unique_conflict() {
    let (_dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开数据库失败");

    // 1. 未创建会话写入消息与 Trace，均触发外键失败返回 CoreError::Storage 且表无残留。
    let fk_msg_err = storage
        .append_messages(
            "missing-session",
            &[StoredMessage {
                id: "orphan-m1".into(),
                session_id: "missing-session".into(),
                seq: 0,
                message: text_message(Role::User, "orphan"),
                created_at_ms: 100,
            }],
        )
        .await
        .expect_err("缺失外键写入消息必须失败");
    assert!(matches!(fk_msg_err, CoreError::Storage { .. }));

    let fk_trace_err = storage
        .append_traces(
            "missing-session",
            &[plain_trace("orphan-t1", "missing-session", 0, 100)],
        )
        .await
        .expect_err("缺失外键写入 Trace 必须失败");
    assert!(matches!(fk_trace_err, CoreError::Storage { .. }));

    // 2. 创建会话并测试重复 create_session。
    storage
        .create_session(make_session("s1", "原始标题", None, 100, 200))
        .await
        .expect("创建 s1 失败");
    let dup_sess_err = storage
        .create_session(make_session("s1", "覆盖标题", None, 999, 999))
        .await
        .expect_err("重复 session id 必须失败");
    assert!(matches!(dup_sess_err, CoreError::Storage { .. }));
    assert_eq!(
        storage
            .get_session("s1")
            .await
            .expect("读取 s1 失败")
            .expect("s1 应存在")
            .title,
        "原始标题"
    );

    // 3. 写入 seq=0，然后批量写入 [seq=1 (合法), seq=0 (唯一键冲突)]，验证整批回滚且 updated_at_ms 未脏改。
    storage
        .append_messages(
            "s1",
            &[StoredMessage {
                id: "m0".into(),
                session_id: "s1".into(),
                seq: 0,
                message: text_message(Role::User, "first"),
                created_at_ms: 300,
            }],
        )
        .await
        .expect("写入首条消息失败");

    let seq_conflict_err = storage
        .append_messages(
            "s1",
            &[
                StoredMessage {
                    id: "m1-should-rollback".into(),
                    session_id: "s1".into(),
                    seq: 1,
                    message: text_message(Role::Assistant, "should not persist"),
                    created_at_ms: 9999,
                },
                StoredMessage {
                    id: "m2-seq-dup".into(),
                    session_id: "s1".into(),
                    seq: 0,
                    message: text_message(Role::User, "dup seq"),
                    created_at_ms: 9999,
                },
            ],
        )
        .await
        .expect_err("第 2 条 seq 冲突必须失败");
    assert!(matches!(seq_conflict_err, CoreError::Storage { .. }));
    let msgs_after_seq_err = storage.load_messages("s1").await.expect("读取消息失败");
    assert_eq!(
        msgs_after_seq_err.len(),
        1,
        "seq 冲突时第 1 条消息必须随事务回滚"
    );
    assert_eq!(msgs_after_seq_err[0].id, "m0");
    assert_eq!(
        storage
            .get_session("s1")
            .await
            .expect("读取会话失败")
            .expect("s1 应存在")
            .updated_at_ms,
        300,
        "事务回滚后 sessions.updated_at_ms 不得被脏改"
    );

    // 4. Trace 批量主键冲突同样整批回滚。
    storage
        .append_traces("s1", &[plain_trace("t0", "s1", 0, 400)])
        .await
        .expect("写入首条 Trace 失败");

    let trace_conflict_err = storage
        .append_traces(
            "s1",
            &[
                plain_trace("t1-should-rollback", "s1", 1, 8888),
                plain_trace("t0", "s1", 2, 8888),
            ],
        )
        .await
        .expect_err("第 2 条 Trace 主键冲突必须失败");
    assert!(matches!(trace_conflict_err, CoreError::Storage { .. }));
    let traces_after_err = storage.load_traces("s1").await.expect("读取 Trace 失败");
    assert_eq!(
        traces_after_err.len(),
        1,
        "Trace 主键冲突时第 1 条必须随事务回滚"
    );
    assert_eq!(
        storage
            .get_session("s1")
            .await
            .expect("读取会话失败")
            .expect("s1 应存在")
            .updated_at_ms,
        400
    );

    // 5. 空批量是幂等 no-op，不修改 updated_at_ms。
    storage
        .append_messages("s1", &[])
        .await
        .expect("空消息批应成功");
    storage
        .append_traces("s1", &[])
        .await
        .expect("空 Trace 批应成功");
    assert_eq!(
        storage
            .get_session("s1")
            .await
            .expect("读 s1 失败")
            .expect("s1 存在")
            .updated_at_ms,
        400
    );
}

#[tokio::test]
async fn storage_methods_validate_inputs_and_integer_overflow_bounds() {
    let storage = SqliteStorage::open_in_memory().expect("打开内存数据库失败");
    storage
        .create_session(make_session("s1", "校验测试", None, 100, 200))
        .await
        .expect("创建 s1 失败");

    // 入参校验均返回 CoreError::InvalidInput。
    assert!(matches!(
        storage
            .create_session(make_session("   ", "空 ID", None, 0, 0))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.get_session("  ").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.load_messages("").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.load_traces("\t").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage.append_messages(" ", &[]).await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .append_messages(
                "s1",
                &[StoredMessage {
                    id: "m-mismatch".into(),
                    session_id: "other-session".into(),
                    seq: 2,
                    message: text_message(Role::User, "x"),
                    created_at_ms: 500,
                }]
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .append_messages(
                "s1",
                &[StoredMessage {
                    id: "m-overflow".into(),
                    session_id: "s1".into(),
                    seq: (i64::MAX as u64) + 1,
                    message: text_message(Role::User, "overflow"),
                    created_at_ms: 500,
                }]
            )
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .append_traces("s1", &[plain_trace("t-mismatch", "other", 0, 500)])
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    let mut overflow_dur = plain_trace("t-overflow-dur", "s1", 0, 500);
    overflow_dur.duration_ms = u64::MAX;
    assert!(matches!(
        storage.append_traces("s1", &[overflow_dur]).await,
        Err(CoreError::InvalidInput { .. })
    ));
    let mut overflow_tok = plain_trace("t-overflow-tok", "s1", 0, 500);
    overflow_tok.usage = TokenUsage {
        input_tokens: 1,
        output_tokens: 1,
        cache_read_tokens: Some(u64::MAX),
        ..TokenUsage::default()
    };
    assert!(matches!(
        storage.append_traces("s1", &[overflow_tok]).await,
        Err(CoreError::InvalidInput { .. })
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_wal_reads_and_writes_across_tasks_and_instances() {
    let (_dir, db_path) = temp_db_path();
    let primary = SqliteStorage::open(&db_path).expect("初始化并发库失败");

    let writer_count = 4usize;
    let msgs_per_writer = 25u64;
    let mut handles = Vec::new();

    for w in 0..writer_count {
        let path = db_path.clone();
        handles.push(tokio::spawn(async move {
            let storage = SqliteStorage::open(&path).expect("独立实例打开失败");
            let sid = format!("concurrent-{w}");
            storage
                .create_session(make_session(&sid, &format!("并发 {w}"), None, 1000, 1000))
                .await
                .expect("并发创建会话失败");
            for seq in 0..msgs_per_writer {
                let ts = 1000 + i64::try_from(seq).expect("seq 不超 i64");
                storage
                    .append_messages(
                        &sid,
                        &[StoredMessage {
                            id: format!("{sid}-m-{seq}"),
                            session_id: sid.clone(),
                            seq,
                            message: text_message(Role::User, &format!("msg-{w}-{seq}")),
                            created_at_ms: ts,
                        }],
                    )
                    .await
                    .expect("并发写消息失败");
                storage
                    .append_traces(
                        &sid,
                        &[TraceEntry {
                            run_id: String::new(),
                            turn_seq: 0,
                            status: TraceStepStatus::Completed,
                            error: None,
                            id: format!("{sid}-t-{seq}"),
                            session_id: sid.clone(),
                            step_index: u32::try_from(seq).expect("seq 不超 u32"),
                            request_model: Some("gpt-5".into()),
                            model: Some("gpt-5".into()),
                            duration_ms: 10 + seq,
                            first_token_ms: None,
                            model_duration_ms: None,
                            stop_reason: Some(StopReason::EndTurn),
                            usage: TokenUsage {
                                input_tokens: 10,
                                output_tokens: 5,
                                ..TokenUsage::default()
                            },
                            tool_calls: Vec::new(),
                            context_through_seq: None,
                            context_hard_truncated: false,
                            context_compaction_id: None,
                            context_fingerprint: None,
                            cost_micro_usd: None,
                            attempts: Vec::new(),
                            created_at_ms: ts,
                        }],
                    )
                    .await
                    .expect("并发写 Trace 失败");
            }
        }));
    }

    // 同时启动并发读任务（使用主实例克隆 + 独立连接实例）。
    for r in 0..2 {
        let reader = if r == 0 {
            primary.clone()
        } else {
            SqliteStorage::open(&db_path).expect("独立读实例打开失败")
        };
        handles.push(tokio::spawn(async move {
            for _ in 0..40 {
                let sessions = reader
                    .list_sessions()
                    .await
                    .expect("并发 list_sessions 失败");
                for s in &sessions {
                    let _ = reader.load_messages(&s.id).await.expect("并发读消息失败");
                    let _ = reader.load_traces(&s.id).await.expect("并发读 Trace 失败");
                }
            }
        }));
    }

    for handle in handles {
        handle.await.expect("并发任务不应 panic");
    }

    let sessions = primary.list_sessions().await.expect("最终列出会话失败");
    assert_eq!(sessions.len(), writer_count);
    for w in 0..writer_count {
        let sid = format!("concurrent-{w}");
        let msgs = primary.load_messages(&sid).await.expect("最终读消息失败");
        let traces = primary.load_traces(&sid).await.expect("最终读 Trace 失败");
        assert_eq!(
            msgs.len(),
            usize::try_from(msgs_per_writer).expect("转换长度")
        );
        assert_eq!(
            traces.len(),
            usize::try_from(msgs_per_writer).expect("转换长度")
        );
        for (idx, m) in msgs.iter().enumerate() {
            assert_eq!(m.seq, u64::try_from(idx).expect("转换索引"));
        }
    }
}

const FORBIDDEN_TRACE_LEAKS: &[&str] = &[
    "val_api_key_01",
    "val_apikey_02",
    "val_x_api_key_03",
    "val_auth_04",
    "val_auth_tok_05",
    "val_access_tok_06",
    "val_refresh_tok_07",
    "val_id_tok_08",
    "val_secret_09",
    "val_client_sec_10",
    "val_password_11",
    "val_passwd_12",
    "val_priv_key_13",
    "val_cred_obj_14",
    "val_sess_tok_15",
    "val_bearer_tok_16",
    "inline_bearer_17",
    "inline_xkey_18",
    "SECRETANT19",
    "SECRETOAI20",
    "SECRETGH212223",
    "SECRETOAUTH2425",
    "SECRETGOOGLE26",
    "AKIASECRETACCESSKEY7",
    "p_ak_28",
    "p_tok_29",
    "p_sec_30",
    "p_pwd_31",
    "out_json_key_32",
    "out_json_cs_33",
    "mixed_json_pwd_34",
    "mixed_json_pk_35",
    "myuser",
    "mypass_36",
    "url_tok_37",
    "cn_tok_38",
    "imgu",
    "imgp_39",
    "img_tok_40",
    "img_ak_41",
    "prod_elastic_42",
    "bot_tok_43",
    "digest_hash_44",
    "ipv6_tok_45",
    "MIIEv_PEM_SECRET_46",
    "esc_bearer_47",
    "ep_48",
    "et_49",
    "trunc_bearer_50",
    "trunc_key_51",
    "next_line_pwd_52",
    "next_line_esc_pwd_53",
    "IMG_PATH_SECRET_54",
    "IMG_DISPLAY_SECRET_55",
    "img_label_tok_56",
];

fn sample_redaction_message(opaque_sig: &str, opaque_enc: &str) -> StoredMessage {
    StoredMessage {
        id: "sec-m0".into(),
        session_id: "sec-s1".into(),
        seq: 0,
        message: Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "推理".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: opaque_sig.into(),
                        item_id: None,
                    }),
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: opaque_enc.into(),
                        item_id: Some("rs_keep".into()),
                    },
                },
                ContentBlock::ImageRef {
                    sha256: "b".repeat(64),
                    media_type: "image/png".into(),
                    byte_size: 128,
                    width: 64,
                    height: 64,
                },
            ],
        },
        created_at_ms: 200,
    }
}

fn sample_redaction_trace() -> TraceEntry {
    TraceEntry {
        run_id: String::new(),
        turn_seq: 0,
        status: TraceStepStatus::Completed,
        error: None,
        id: "sec-tr0".into(),
        session_id: "sec-s1".into(),
        step_index: 0,
        request_model: Some("claude-3-7".into()),
        model: Some("claude-3-7".into()),
        duration_ms: 330,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::ToolUse),
        usage: TokenUsage {
            input_tokens: 100,
            output_tokens: 40,
            ..TokenUsage::default()
        },
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "call_sec".into(),
            tool_name: "run_shell".into(),
            arguments: json!({
                "api_key": "val_api_key_01",
                "APIKEY": "val_apikey_02",
                "x-api-key": "val_x_api_key_03",
                "Authorization": "Bearer val_auth_04",
                "nested": {
                    "auth_token": "val_auth_tok_05",
                    "access-token": "val_access_tok_06",
                    "refreshToken": "val_refresh_tok_07",
                    "id_token": "val_id_tok_08",
                    "secret": "val_secret_09",
                    "client_secret": "val_client_sec_10",
                    "password": "val_password_11",
                    "passwd": "val_passwd_12",
                    "private_key": "val_priv_key_13",
                    "credential": {"user": "u", "pass": "val_cred_obj_14"},
                    "session_token": "val_sess_tok_15",
                    "bearer_token": "val_bearer_tok_16",
                    "api_key": null,
                    "safe_field": "preserve-me"
                },
                "command": "curl -H 'Authorization: Bearer inline_bearer_17' -H 'x-api-key: inline_xkey_18' --data 'sk-ant-api03-SECRETANT19 sk-proj-SECRETOAI20 ghp_SECRETGH212223 gho_SECRETOAUTH2425 AIzaSySECRETGOOGLE26 AKIASECRETACCESSKEY7 api_key=p_ak_28&token=p_tok_29&secret=p_sec_30&password=p_pwd_31'"
            }),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Text(
                        r#"{"status":"ok","api_key":"out_json_key_32","deep":{"client_secret":"out_json_cs_33","token_count":42}}"#
                            .into(),
                    ),
                    ToolResultContent::Text(
                        "log line: {\"password\":\"mixed_json_pwd_34\",\"private_key\":\"mixed_json_pk_35\"} fetched https://myuser:mypass_36@internal.example.com/hook?token=url_tok_37&safe=ok Bearer cn_tok_38失败原因"
                            .into(),
                    ),
                    ToolResultContent::Text(
                        "curl -H 'Authorization: ApiKey prod_elastic_42' -H 'Authorization: Bot bot_tok_43' -H 'Authorization: Digest username=\"alice\", response=\"digest_hash_44\"' https://[::1]:8080/cb?accesstoken=ipv6_tok_45\nprivate_key=\"-----BEGIN PRIVATE KEY-----\nMIIEv_PEM_SECRET_46\n-----END PRIVATE KEY-----\"\nBearer \\\"esc_bearer_47\\\" \\\"url\\\": \\\"https://eu:ep_48@host/p?token=et_49\\\"\nBearer \"trunc_bearer_50\n\"password\": \"next_line_pwd_52\"\nraw1: \\\"api_key\\\": \\\"trunc_key_51\nraw2: \\\"password\\\": \\\"next_line_esc_pwd_53\\\""
                            .into(),
                    ),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://imgu:imgp_39@cdn.example.com/pic.png?token=img_tok_40&api_key=img_ak_41&width=640".into(),
                    }),
                    ToolResultContent::ImageRef(agent_core::ToolImageRef {
                        sha256: "c".repeat(64),
                        media_type: "image/png".into(),
                        width: 64,
                        height: 64,
                        byte_size: 128,
                    }),
                ],
                is_error: false,
                display_text: None,
            },
            duration_ms: 85,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 250,
    }
}

fn assert_redacted_trace_output_blocks(rec: &TraceToolRecord) {
    match &rec.output.content[0] {
        ToolResultContent::Text(json_text) => {
            let parsed: Value = serde_json::from_str(json_text).expect("脱敏后仍应是合法 JSON");
            assert_eq!(parsed["status"], "ok");
            assert_eq!(parsed["api_key"], "[REDACTED]");
            assert_eq!(parsed["deep"]["client_secret"], "[REDACTED]");
            assert_eq!(parsed["deep"]["token_count"], 42);
        }
        other => panic!("预期 Text，实际：{other:?}"),
    }
    match &rec.output.content[1] {
        ToolResultContent::Text(mixed) => {
            assert!(mixed.contains("safe=ok"), "非敏感查询参数应保留：{mixed}");
            assert!(mixed.contains("失败原因"), "紧邻中文不应被截断：{mixed}");
            assert!(
                mixed.contains(
                    "https://[REDACTED]@internal.example.com/hook?token=[REDACTED]&safe=ok"
                ),
                "URL 凭据与 token 参数应脱敏：{mixed}"
            );
        }
        other => panic!("预期 Text，实际：{other:?}"),
    }
    match &rec.output.content[2] {
        ToolResultContent::Text(extra) => {
            assert!(
                extra.contains("Authorization: [REDACTED]'"),
                "自定义/多段 Authorization 方案应整体脱敏：{extra}"
            );
            assert!(
                extra.contains("https://[::1]:8080/cb?accesstoken=[REDACTED]"),
                "IPv6 URL 敏感参数应完整脱敏：{extra}"
            );
            assert!(
                extra.contains("private_key=\"[REDACTED]\""),
                "多行 PEM 私钥应整体脱敏：{extra}"
            );
            assert!(
                extra.contains("Bearer \\\"[REDACTED]\\\" \\\"url\\\": \\\"https://[REDACTED]@host/p?token=[REDACTED]\\\""),
                "转义 Bearer 与转义 URL 应脱敏且保持结构：{extra}"
            );
            assert!(
                extra.contains("Bearer \"[REDACTED]\n\"password\": \"[REDACTED]\""),
                "截断引号不得窃取下一行带引号敏感键：{extra}"
            );
            assert!(
                extra.contains("raw1: \\\"api_key\\\": \\\"[REDACTED]\nraw2: \\\"password\\\": \\\"[REDACTED]\\\""),
                "截断转义引号不得窃取下一行转义敏感键：{extra}"
            );
        }
        other => panic!("预期 Text，实际：{other:?}"),
    }
    match &rec.output.content[3] {
        ToolResultContent::Image(ImageSource::Url { url }) => {
            assert_eq!(
                url,
                "https://[REDACTED]@cdn.example.com/pic.png?token=[REDACTED]&api_key=[REDACTED]&width=640"
            );
        }
        other => panic!("预期 Image(Url)，实际：{other:?}"),
    }
    match &rec.output.content[4] {
        ToolResultContent::ImageRef(agent_core::ToolImageRef {
            sha256,
            media_type,
            width,
            height,
            byte_size,
        }) => {
            assert_eq!(sha256, &"c".repeat(64));
            assert_eq!(media_type, "image/png");
            assert_eq!((*width, *height, *byte_size), (64, 64, 128));
        }
        other => panic!("预期 ImageRef，实际：{other:?}"),
    }
}

#[tokio::test]
async fn trace_redacts_secrets_preserves_ir_and_rejects_inline_base64() {
    let (_dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开数据库失败");
    storage
        .create_session(make_session(
            "sec-s1",
            "安全脱敏测试",
            Some("claude-3-7"),
            100,
            100,
        ))
        .await
        .expect("创建会话失败");

    let opaque_sig = "sig_anthropic_must_stay_intact_sk-ant-not-redacted-in-messages";
    let opaque_enc = "enc_responses_must_stay_intact_9876543210";

    // append_messages 与 append_traces 均严禁并拒绝任何内联 Base64
    let mut bad_msg = sample_redaction_message(opaque_sig, opaque_enc);
    bad_msg.id = "sec-bad-m".into();
    bad_msg.message.content.push(ContentBlock::Image {
        source: ImageSource::Base64 {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        },
    });
    assert!(matches!(
        storage.append_messages("sec-s1", &[bad_msg]).await,
        Err(CoreError::InvalidInput { .. })
    ));
    let mut bad_tr = sample_redaction_trace();
    bad_tr.id = "sec-bad-tr".into();
    bad_tr.tool_calls[0]
        .output
        .content
        .push(ToolResultContent::Image(ImageSource::Base64 {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        }));
    assert!(matches!(
        storage.append_traces("sec-s1", &[bad_tr]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    // 写入消息表与 Trace：保留 ReasoningOpaque.payload 与轻量化 ImageRef，零 Base64 落盘
    storage
        .append_messages(
            "sec-s1",
            &[sample_redaction_message(opaque_sig, opaque_enc)],
        )
        .await
        .expect("写入消息失败");
    storage
        .append_traces("sec-s1", &[sample_redaction_trace()])
        .await
        .expect("写入 Trace 失败");

    // 1. 通过 load_traces 验证结构化脱敏结果与保留字段。
    let loaded_traces = storage
        .load_traces("sec-s1")
        .await
        .expect("读取 Trace 失败");
    assert_eq!(loaded_traces.len(), 1);
    let rec = &loaded_traces[0].tool_calls[0];
    assert_eq!(rec.arguments["api_key"], Value::String("[REDACTED]".into()));
    assert_eq!(rec.arguments["APIKEY"], Value::String("[REDACTED]".into()));
    assert_eq!(
        rec.arguments["x-api-key"],
        Value::String("[REDACTED]".into())
    );
    assert_eq!(
        rec.arguments["Authorization"],
        Value::String("[REDACTED]".into())
    );
    assert_eq!(
        rec.arguments["nested"]["password"],
        Value::String("[REDACTED]".into())
    );
    assert_eq!(
        rec.arguments["nested"]["credential"],
        Value::String("[REDACTED]".into())
    );
    assert!(
        rec.arguments["nested"]["api_key"].is_null(),
        "null 敏感键必须保持 null"
    );
    assert_eq!(
        rec.arguments["nested"]["safe_field"],
        Value::String("preserve-me".into())
    );
    assert_redacted_trace_output_blocks(rec);

    // 2. 原生 SQL 直查 traces.tool_calls_json，验证零明文密钥残留。
    drop(storage);
    let raw = Connection::open(&db_path).expect("原生连接打开数据库失败");
    let raw_tool_calls_json: String = raw
        .query_row(
            "SELECT tool_calls_json FROM traces WHERE id = 'sec-tr0'",
            [],
            |row| row.get(0),
        )
        .expect("原生查询 tool_calls_json 失败");

    for leak in FORBIDDEN_TRACE_LEAKS {
        assert!(
            !raw_tool_calls_json.contains(leak),
            "traces.tool_calls_json 残留明文密钥 `{leak}`：{raw_tool_calls_json}"
        );
    }
    assert!(raw_tool_calls_json.contains("[REDACTED]"));
    drop(raw);

    // 3. 重开验证 messages 表内 ReasoningOpaque 与 ImageRef 无损不变。
    let reopened = SqliteStorage::open(&db_path).expect("重开数据库失败");
    let msgs = reopened.load_messages("sec-s1").await.expect("读消息失败");
    assert_eq!(msgs.len(), 1);
    match &msgs[0].message.content[0] {
        ContentBlock::Thinking {
            opaque: Some(opaque),
            ..
        } => assert_eq!(opaque.payload, opaque_sig),
        other => panic!("预期保留 Thinking opaque，实际：{other:?}"),
    }
    match &msgs[0].message.content[1] {
        ContentBlock::RedactedThinking { opaque } => {
            assert_eq!(opaque.payload, opaque_enc);
            assert_eq!(opaque.item_id.as_deref(), Some("rs_keep"));
        }
        other => panic!("预期保留 RedactedThinking opaque，实际：{other:?}"),
    }
    match &msgs[0].message.content[2] {
        ContentBlock::ImageRef { sha256, .. } => assert_eq!(sha256, &"b".repeat(64)),
        other => panic!("预期保留消息 ImageRef，实际：{other:?}"),
    }
}

#[tokio::test]
async fn open_creates_missing_parent_dirs_and_rejects_corrupt_file_without_overwriting() {
    let dir = tempfile::tempdir().expect("创建临时目录失败");
    let nested_db = dir
        .path()
        .join("deep")
        .join("nested")
        .join("zach-agent.sqlite");
    assert!(
        !nested_db.parent().unwrap().exists(),
        "测试前父目录不应存在"
    );

    let storage = SqliteStorage::open(&nested_db).expect("应自动创建缺失父目录并建库");
    storage
        .create_session(make_session("s-nested", "嵌套目录会话", None, 100, 100))
        .await
        .expect("建会话失败");
    drop(storage);
    assert!(nested_db.exists(), "数据库文件应已落盘");

    // 损坏文件：拒绝打开且原字节不被篡改。
    let corrupt_path = dir.path().join("corrupt.sqlite");
    let raw_bytes = b"not a valid sqlite database header 0123456789".to_vec();
    std::fs::write(&corrupt_path, &raw_bytes).expect("写入损坏文件失败");

    let err = SqliteStorage::open(&corrupt_path).expect_err("损坏的数据库文件必须拒绝打开");
    assert!(
        matches!(err, CoreError::Storage { .. }),
        "损坏文件应返回 CoreError::Storage，实际：{err:?}"
    );
    let after_bytes = std::fs::read(&corrupt_path).expect("读取损坏文件失败");
    assert_eq!(after_bytes, raw_bytes, "拒绝打开损坏文件时绝不得覆盖原内容");
}

#[tokio::test]
async fn rename_session_preserves_updated_at_order_and_delete_cascades_all_children() {
    let (_dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开数据库失败");

    storage
        .create_session(make_session(
            "s-old",
            "旧会话",
            Some("claude-sonnet-4-5"),
            1000,
            1000,
        ))
        .await
        .unwrap();
    storage
        .create_session(make_session(
            "s-new",
            "新会话",
            Some("claude-sonnet-4-5"),
            2000,
            2000,
        ))
        .await
        .unwrap();

    storage
        .append_messages(
            "s-old",
            &[StoredMessage {
                id: "m-old-0".into(),
                session_id: "s-old".into(),
                seq: 0,
                message: text_message(Role::User, "hi"),
                created_at_ms: 1100,
            }],
        )
        .await
        .unwrap();
    storage
        .append_traces(
            "s-old",
            &[TraceEntry {
                run_id: String::new(),
                turn_seq: 0,
                status: TraceStepStatus::Completed,
                error: None,
                id: "t-old-0".into(),
                session_id: "s-old".into(),
                step_index: 0,
                request_model: Some("claude-sonnet-4-5".into()),
                model: Some("claude-sonnet-4-5".into()),
                duration_ms: 25,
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
                attempts: Vec::new(),
                created_at_ms: 1200,
            }],
        )
        .await
        .unwrap();

    // 重命名较旧会话：updated_at_ms 保持 1200，不抢占 s-new(2000) 的排序位置。
    let renamed = storage
        .rename_session("s-old", "已重命名的旧会话")
        .await
        .expect("重命名 s-old 失败")
        .expect("s-old 应命中");
    assert_eq!(renamed.title, "已重命名的旧会话");
    assert_eq!(renamed.created_at_ms, 1000);
    assert_eq!(renamed.updated_at_ms, 1200);

    let ordered = storage.list_sessions().await.expect("列出会话失败");
    let ids: Vec<&str> = ordered.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["s-new", "s-old"], "重命名不应改变时间排序");
    assert_eq!(ordered[1].title, "已重命名的旧会话");

    // 级联删除 s-old，验证 messages 与 traces 子表零残留且 s-new 完好。
    assert!(
        storage
            .delete_session("s-old")
            .await
            .expect("删除 s-old 失败")
    );
    assert!(
        !storage
            .delete_session("s-old")
            .await
            .expect("重复删除应幂等返回 false")
    );
    assert_eq!(storage.get_session("s-old").await.unwrap(), None);
    assert!(storage.load_messages("s-old").await.unwrap().is_empty());
    assert!(storage.load_traces("s-old").await.unwrap().is_empty());

    let remaining = storage.list_sessions().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "s-new");

    drop(storage);

    // 原生 SQL 直查确认级联清理彻底。
    let raw = Connection::open(&db_path).expect("原生连接打开库失败");
    let msg_count: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = 's-old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let trace_count: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM traces WHERE session_id = 's-old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(msg_count, 0, "messages 子表应已级联清空");
    assert_eq!(trace_count, 0, "traces 子表应已级联清空");
}

#[tokio::test]
async fn concurrent_rename_and_delete_across_two_connections_is_safe() {
    let (_dir, db_path) = temp_db_path();
    let conn_a = SqliteStorage::open(&db_path).expect("打开连接 A 失败");
    let conn_b = SqliteStorage::open(&db_path).expect("打开连接 B 失败");

    for i in 0..8 {
        conn_a
            .create_session(make_session(
                &format!("conc-{i}"),
                &format!("初始 {i}"),
                None,
                1000 + i,
                1000 + i,
            ))
            .await
            .unwrap();
    }

    let mut tasks = Vec::new();
    for i in 0..8 {
        let a = conn_a.clone();
        let b = conn_b.clone();
        let sid = format!("conc-{i}");
        let sid_del = sid.clone();
        tasks.push(tokio::spawn(async move {
            let _ = a.rename_session(&sid, &format!("并发改名 {i}")).await?;
            Ok::<(), CoreError>(())
        }));
        tasks.push(tokio::spawn(async move {
            let _ = b.delete_session(&sid_del).await?;
            Ok::<(), CoreError>(())
        }));
    }

    for task in tasks {
        task.await
            .expect("并发任务不应 panic")
            .expect("WAL + busy_timeout 下并发重命名与删除不应报存储错误");
    }

    assert!(
        conn_a.list_sessions().await.unwrap().is_empty(),
        "全部会话应已被安全删除"
    );
}

// --- T-019 / ADR-0011：Schema v2 迁移、按轮排序、error 脱敏与公开脱敏导出 ---

fn v2_trace(id: &str, run_id: &str, turn_seq: u64, step_index: u32, created: i64) -> TraceEntry {
    TraceEntry {
        id: id.to_owned(),
        session_id: "sess-v2".into(),
        run_id: run_id.to_owned(),
        turn_seq,
        step_index,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: Some("m".into()),
        model: Some("m".into()),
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
        attempts: Vec::new(),
        created_at_ms: created,
    }
}

#[tokio::test]
async fn rejects_v1_file_db_without_touching_it_and_hints_rebuild() {
    let (_dir, path) = temp_db_path();
    {
        // 手工构造 T-016 时期的 v1 文件库（含一条旧 Trace）。
        let raw = Connection::open(&path).expect("创建 v1 文件库失败");
        raw.execute_batch(
            "CREATE TABLE sessions (
                 id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL, model TEXT NULL,
                 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
             CREATE TABLE messages (
                 id TEXT PRIMARY KEY NOT NULL,
                 session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                 seq INTEGER NOT NULL, role TEXT NOT NULL, message_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL, UNIQUE (session_id, seq));
             CREATE TABLE traces (
                 id TEXT PRIMARY KEY NOT NULL,
                 session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                 step_index INTEGER NOT NULL, model TEXT NULL, duration_ms INTEGER NOT NULL,
                 stop_reason_json TEXT NULL, input_tokens INTEGER NOT NULL,
                 output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NULL,
                 cache_creation_tokens INTEGER NULL, reasoning_tokens INTEGER NULL,
                 total_tokens INTEGER NULL, tool_calls_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL);
             CREATE INDEX idx_traces_session_step
                 ON traces (session_id, step_index ASC, created_at_ms ASC, id ASC);
             INSERT INTO sessions VALUES ('sess-v2', '旧会话', NULL, 1, 2);
             INSERT INTO traces (id, session_id, step_index, model, duration_ms,
                 stop_reason_json, input_tokens, output_tokens, tool_calls_json, created_at_ms)
                 VALUES ('legacy', 'sess-v2', 0, 'old-model', 77, NULL, 3, 4, '[]', 10);
             PRAGMA user_version = 1;",
        )
        .expect("写入 v1 结构失败");
    }

    // 发布前不做迁移：v1 库拒绝打开并提示删库重建，文件内容与头部零改写。
    let err = SqliteStorage::open(&path).expect_err("v1 库必须被拒绝");
    assert!(
        matches!(&err, CoreError::Storage { message } if message.contains("删除")),
        "错误须为 Storage 并提示删除本地库重建：{err:?}"
    );
    // 用户须能据此找到库文件，并连同 WAL 旁路文件一起删除，避免残留 WAL 回放进新库。
    let CoreError::Storage { message } = &err else {
        unreachable!("上一条断言已限定为 Storage 错误");
    };
    assert!(
        message.contains(&path.display().to_string()),
        "错误须带库文件路径：{message}"
    );
    assert!(
        message.contains("-wal") && message.contains("-shm"),
        "错误须提示一并删除 -wal/-shm：{message}"
    );

    let raw = Connection::open(&path).expect("原生连接失败");
    let version: i32 = raw
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("读 user_version 失败");
    assert_eq!(version, 1, "拒绝后不得改写 user_version");
    let journal_mode: String = raw
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .expect("读 journal_mode 失败");
    assert_ne!(
        journal_mode.to_ascii_lowercase(),
        "wal",
        "拒绝 v1 库时不得先修改文件 journal_mode"
    );
    let legacy_duration: i64 = raw
        .query_row(
            "SELECT duration_ms FROM traces WHERE id = 'legacy'",
            [],
            |row| row.get(0),
        )
        .expect("v1 存量 Trace 必须完好");
    assert_eq!(legacy_duration, 77);
    let added_columns: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('traces') WHERE name IN ('turn_seq', 'run_id', 'status', 'error')",
            [],
            |row| row.get(0),
        )
        .expect("查询 traces 列失败");
    assert_eq!(added_columns, 0, "拒绝后不得给 v1 表加列");
}

#[tokio::test]
async fn file_db_orders_traces_by_turn_across_reopen_and_rejects_unknown_status() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开新文件库失败");
    storage
        .create_session(make_session("sess-v2", "会话", None, 1, 2))
        .await
        .expect("创建会话失败");
    // 乱序写入跨轮 Trace：turn 2 的 step 0 先于 turn 0 的 step 1 写入，读取须按轮归并
    storage
        .append_traces(
            "sess-v2",
            &[
                v2_trace("r0:step:0", "r0", 0, 0, 10),
                v2_trace("r2:step:0", "r2", 2, 0, 50),
                v2_trace("r1:step:1", "r1", 0, 1, 60),
            ],
        )
        .await
        .expect("写入 Trace 失败");
    drop(storage);

    let reopened = SqliteStorage::open(&path).expect("重开文件库失败");
    let ordered: Vec<(String, u64, u32)> = reopened
        .load_traces("sess-v2")
        .await
        .expect("读 Trace 失败")
        .into_iter()
        .map(|t| (t.id, t.turn_seq, t.step_index))
        .collect();
    assert_eq!(
        ordered,
        vec![
            ("r0:step:0".to_owned(), 0, 0),
            ("r1:step:1".to_owned(), 0, 1),
            ("r2:step:0".to_owned(), 2, 0),
        ],
        "按 (turn_seq, step_index, created_at_ms, id) 排序，绝不跨轮混排"
    );
    drop(reopened);

    let raw = Connection::open(&path).expect("原生连接失败");
    let version: i32 = raw
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("读 user_version 失败");
    assert_eq!(version, 15);
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);
    let index_names: Vec<String> = raw
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'traces' AND name LIKE 'idx_%'")
        .expect("查询索引失败")
        .query_map([], |row| row.get(0))
        .expect("映射索引失败")
        .collect::<Result<Vec<_>, _>>()
        .expect("收集索引失败");
    assert_eq!(index_names, vec!["idx_traces_session_turn_step".to_owned()]);

    // 无法识别的 status 取值按损坏行处理，返回 Storage 错误而不 panic 或静默降级。
    raw.execute(
        "UPDATE traces SET status = 'bogus' WHERE id = 'r0:step:0'",
        [],
    )
    .expect("篡改 status 失败");
    drop(raw);
    let corrupted = SqliteStorage::open(&path).expect("重开库失败");
    let err = corrupted
        .load_traces("sess-v2")
        .await
        .expect_err("未知 status 必须报错");
    assert!(
        matches!(&err, CoreError::Storage { message } if message.contains("bogus")),
        "{err:?}"
    );
}

#[tokio::test]
async fn persists_status_and_redacts_trace_error_and_exposes_shared_redaction_helpers() {
    let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
    storage
        .create_session(SessionRecord {
            id: "sess-v2".into(),
            title: "t".into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("创建会话失败");

    let mut failed = v2_trace("rf:step:0", "rf", 4, 0, 20);
    failed.status = TraceStepStatus::Failed;
    failed.error = Some(
        "上游 401：Authorization: Bearer sk-ant-api03-SECRETVALUE123456 请求 https://user:pw@api.example.com/v1?api_key=abc123 失败"
            .into(),
    );
    let mut cancelled = v2_trace("rc:step:0", "rc", 4, 1, 21);
    cancelled.status = TraceStepStatus::Cancelled;
    storage
        .append_traces("sess-v2", &[failed, cancelled])
        .await
        .expect("写入 Trace 失败");

    let loaded = storage.load_traces("sess-v2").await.expect("读 Trace 失败");
    assert_eq!(loaded[0].status, TraceStepStatus::Failed);
    assert_eq!(loaded[0].turn_seq, 4);
    assert_eq!(loaded[0].run_id, "rf");
    assert_eq!(loaded[1].status, TraceStepStatus::Cancelled);
    assert_eq!(loaded[1].error, None);
    let error = loaded[0]
        .error
        .as_deref()
        .expect("Failed Trace 保留错误文本");
    assert!(error.contains("上游 401"));
    assert!(error.contains("[REDACTED]"));
    for secret in ["sk-ant-api03-SECRETVALUE123456", "user:pw@", "abc123"] {
        assert!(
            !error.contains(secret),
            "error 残留敏感片段 {secret}: {error}"
        );
    }

    // 公开导出的脱敏函数与落盘规则一致，供 src-tauri 推送与投影复用。
    let args = storage_sqlite::redact_tool_arguments(&json!({
        "api_key": "sk-live",
        "nested": { "url": "https://u:p@host/x?token=ghp_abcdefghijklmnopqrstuvwxyz0123456789" },
        "keep": null
    }));
    assert_eq!(args["api_key"], json!("[REDACTED]"));
    assert_eq!(args["keep"], Value::Null);
    let nested_url = args["nested"]["url"].as_str().expect("url 仍为字符串");
    assert!(!nested_url.contains("ghp_") && !nested_url.contains("u:p@"));

    let output = storage_sqlite::redact_tool_output(&ToolOutput {
        content: vec![
            ToolResultContent::Text("token=ghp_abcdefghijklmnopqrstuvwxyz0123456789".into()),
            ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "iVBORw0KGgo".into(),
            }),
        ],
        is_error: true,
        display_text: None,
    });
    assert!(output.is_error);
    assert_eq!(
        output.content[1],
        ToolResultContent::Text("[image omitted: image/png]".into())
    );
    match &output.content[0] {
        ToolResultContent::Text(text) => assert!(!text.contains("ghp_"), "{text}"),
        other => panic!("文本项类型被改变：{other:?}"),
    }
    assert_eq!(
        security_redact::redact_text("key sk-ant-api03-ABCDEFGHIJKLMNOP done"),
        "key [REDACTED] done"
    );
    assert_eq!(security_redact::REDACTED_PLACEHOLDER, "[REDACTED]");
}

fn tool_record(id: &str, status: TraceToolStatus, text: &str, is_error: bool) -> TraceToolRecord {
    TraceToolRecord {
        tool_use_id: id.to_owned(),
        tool_name: "run_cmd".into(),
        arguments: json!({ "cmd": "build", "api_key": "sk-ant-api03-TOOLSTATUSSECRET01" }),
        output: ToolOutput {
            content: vec![ToolResultContent::Text(text.to_owned())],
            is_error,
            display_text: None,
        },
        duration_ms: 7,
        status,
    }
}

#[tokio::test]
async fn tool_status_round_trips_through_redaction_and_missing_status_is_storage_error() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开新文件库失败");
    storage
        .create_session(make_session("sess-v2", "会话", None, 1, 2))
        .await
        .expect("创建会话失败");
    let mut trace = v2_trace("rt:step:0", "rt", 0, 0, 10);
    trace.status = TraceStepStatus::Cancelled;
    // 取消工具的出参仍可带 is_error: true（after_tool 期间取消保留真实出参），status 与之相互独立。
    trace.tool_calls = vec![
        tool_record("tu-ok", TraceToolStatus::Completed, "ok", false),
        tool_record("tu-err", TraceToolStatus::Error, "退出码 2", true),
        tool_record("tu-cancel", TraceToolStatus::Cancelled, "退出码 3", true),
    ];
    storage
        .append_traces("sess-v2", &[trace])
        .await
        .expect("写入 Trace 失败");

    let loaded = storage.load_traces("sess-v2").await.expect("读 Trace 失败");
    let statuses: Vec<(&str, TraceToolStatus, bool)> = loaded[0]
        .tool_calls
        .iter()
        .map(|t| (t.tool_use_id.as_str(), t.status, t.output.is_error))
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("tu-ok", TraceToolStatus::Completed, false),
            ("tu-err", TraceToolStatus::Error, true),
            ("tu-cancel", TraceToolStatus::Cancelled, true),
        ]
    );
    // 脱敏照常生效，且不改变 status。
    assert_eq!(
        loaded[0].tool_calls[2].arguments["api_key"],
        json!("[REDACTED]")
    );
    drop(storage);

    let raw = Connection::open(&path).expect("原生连接失败");
    let raw_json: String = raw
        .query_row(
            "SELECT tool_calls_json FROM traces WHERE id = 'rt:step:0'",
            [],
            |row| row.get(0),
        )
        .expect("读 tool_calls_json 失败");
    let mut records: Value = serde_json::from_str(&raw_json).expect("tool_calls_json 是合法 JSON");
    assert_eq!(records[2]["status"], json!("cancelled"));
    assert!(!raw_json.contains("TOOLSTATUSSECRET01"));

    // 缺 status 的工具记录不补默认值：读取直接报 Storage 错误。
    records[1]
        .as_object_mut()
        .expect("工具记录是 JSON 对象")
        .remove("status");
    raw.execute(
        "UPDATE traces SET tool_calls_json = ?1 WHERE id = 'rt:step:0'",
        [records.to_string()],
    )
    .expect("篡改 tool_calls_json 失败");
    drop(raw);
    let reopened = SqliteStorage::open(&path).expect("重开库失败");
    let err = reopened
        .load_traces("sess-v2")
        .await
        .expect_err("缺 status 必须报错");
    assert!(
        matches!(&err, CoreError::Storage { message } if message.contains("rt:step:0") && message.contains("status")),
        "{err:?}"
    );
}

#[tokio::test]
async fn session_workspace_root_persists_across_reopen_and_preserves_updated_at() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 Schema v3 文件库失败");

    storage
        .create_session(SessionRecord {
            id: "sess-bound".into(),
            title: "已绑定会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/repo/alpha".into()),
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 2000,
        })
        .await
        .expect("创建已绑定会话失败");
    storage
        .create_session(make_session("sess-plain", "纯对话会话", None, 1500, 1500))
        .await
        .expect("创建未绑定会话失败");

    // 创建时非法 workspace_root 必须拒绝。
    assert!(matches!(
        storage
            .create_session(SessionRecord {
                id: "sess-bad-ws".into(),
                title: "非法".into(),
                model: None,
                workspace_root: Some("   ".into()),
                approval_mode: ApprovalMode::AutoEdit,
                preset_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .create_session(SessionRecord {
                id: "sess-nul-ws".into(),
                title: "非法".into(),
                model: None,
                workspace_root: Some("/repo\0bad".into()),
                approval_mode: ApprovalMode::AutoEdit,
                preset_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    let switched = storage
        .update_session_workspace("sess-bound", Some("/repo/beta"))
        .await
        .expect("切换工作区失败")
        .expect("会话应存在");
    assert_eq!(switched.workspace_root.as_deref(), Some("/repo/beta"));
    assert_eq!(
        switched.updated_at_ms, 2000,
        "切换工作区不得改变 updated_at_ms"
    );

    let bound_plain = storage
        .update_session_workspace("sess-plain", Some("/repo/plain"))
        .await
        .expect("绑定工作区失败")
        .expect("会话应存在");
    assert_eq!(bound_plain.workspace_root.as_deref(), Some("/repo/plain"));
    assert_eq!(bound_plain.updated_at_ms, 1500);

    let cleared = storage
        .update_session_workspace("sess-plain", None)
        .await
        .expect("清空工作区失败")
        .expect("会话应存在");
    assert_eq!(cleared.workspace_root, None);
    assert_eq!(cleared.updated_at_ms, 1500);
    drop(storage);

    // 重开数据库验证落盘恢复。
    let reopened = SqliteStorage::open(&path).expect("重开 Schema v3 库失败");
    let list = reopened.list_sessions().await.expect("列出会话失败");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "sess-bound");
    assert_eq!(list[0].workspace_root.as_deref(), Some("/repo/beta"));
    assert_eq!(list[0].updated_at_ms, 2000);
    assert_eq!(list[1].id, "sess-plain");
    assert_eq!(list[1].workspace_root, None);
    assert_eq!(list[1].updated_at_ms, 1500);

    let got = reopened
        .get_session("sess-bound")
        .await
        .expect("读取会话失败")
        .expect("应存在");
    assert_eq!(got.workspace_root.as_deref(), Some("/repo/beta"));
}

#[tokio::test]
async fn persists_first_token_ms_and_model_duration_ms_and_rejects_overflow_or_negative_rows() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 Schema v4 文件库失败");
    storage
        .create_session(make_session("sess-v4", "v4 计时会话", None, 100, 100))
        .await
        .expect("创建会话失败");

    let mut timed = v2_trace("r4:step:0", "r4", 0, 0, 120);
    timed.session_id = "sess-v4".into();
    timed.duration_ms = 1800;
    timed.first_token_ms = Some(420);
    timed.model_duration_ms = Some(1420);

    let mut untimed = v2_trace("r4:step:1", "r4", 0, 1, 130);
    untimed.session_id = "sess-v4".into();
    untimed.duration_ms = 50;
    untimed.first_token_ms = None;
    untimed.model_duration_ms = None;

    storage
        .append_traces("sess-v4", &[timed.clone(), untimed.clone()])
        .await
        .expect("写入 v4 Trace 失败");

    // u64 溢出（超 i64::MAX）写入须在入参校验期返回 InvalidInput。
    let mut bad_ttft = v2_trace("r4:bad-ttft", "r4", 0, 2, 140);
    bad_ttft.session_id = "sess-v4".into();
    bad_ttft.first_token_ms = Some(u64::MAX);
    assert!(matches!(
        storage.append_traces("sess-v4", &[bad_ttft]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    let mut bad_model_dur = v2_trace("r4:bad-md", "r4", 0, 3, 141);
    bad_model_dur.session_id = "sess-v4".into();
    bad_model_dur.model_duration_ms = Some(u64::MAX);
    assert!(matches!(
        storage.append_traces("sess-v4", &[bad_model_dur]).await,
        Err(CoreError::InvalidInput { .. })
    ));
    drop(storage);

    // 重开后精确保留 Some 与 None。
    let reopened = SqliteStorage::open(&path).expect("重开 Schema v4 库失败");
    let loaded = reopened
        .load_traces("sess-v4")
        .await
        .expect("读取 v4 Trace 失败");
    assert_eq!(loaded, vec![timed, untimed]);
    drop(reopened);

    // 数据库行被篡改为负数时，load_traces 必须报 CoreError::Storage。
    {
        let raw = Connection::open(&path).expect("原生连接失败");
        raw.execute(
            "UPDATE traces SET first_token_ms = -5 WHERE id = 'r4:step:0'",
            [],
        )
        .expect("注入负 first_token_ms 失败");
    }
    let corrupted1 = SqliteStorage::open(&path).expect("重开库失败");
    assert!(matches!(
        corrupted1.load_traces("sess-v4").await,
        Err(CoreError::Storage { message }) if message.contains("first_token_ms")
    ));
    drop(corrupted1);

    {
        let raw = Connection::open(&path).expect("原生连接失败");
        raw.execute(
            "UPDATE traces SET first_token_ms = 420, model_duration_ms = -1 WHERE id = 'r4:step:0'",
            [],
        )
        .expect("注入负 model_duration_ms 失败");
    }
    let corrupted2 = SqliteStorage::open(&path).expect("重开库失败");
    assert!(matches!(
        corrupted2.load_traces("sess-v4").await,
        Err(CoreError::Storage { message }) if message.contains("model_duration_ms")
    ));
}

async fn seed_v5_session_and_snapshots(
    storage: &SqliteStorage,
) -> (
    agent_core::FileSnapshotRecord,
    agent_core::FileSnapshotRecord,
    agent_core::FileSnapshotRecord,
) {
    use agent_core::{FileSnapshotPreState, FileSnapshotRecord};

    storage
        .create_session(SessionRecord {
            id: "sess-v5".into(),
            title: "回退测试".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/repo".into()),
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .expect("创建会话失败");

    storage
        .append_messages(
            "sess-v5",
            &[
                StoredMessage {
                    id: "sess-v5:msg:0".into(),
                    session_id: "sess-v5".into(),
                    seq: 0,
                    message: text_message(Role::User, "第一轮"),
                    created_at_ms: 2_000,
                },
                StoredMessage {
                    id: "sess-v5:msg:1".into(),
                    session_id: "sess-v5".into(),
                    seq: 1,
                    message: text_message(Role::Assistant, "回复1"),
                    created_at_ms: 2_500,
                },
                StoredMessage {
                    id: "sess-v5:msg:2".into(),
                    session_id: "sess-v5".into(),
                    seq: 2,
                    message: text_message(Role::User, "第二轮"),
                    created_at_ms: 3_000,
                },
                StoredMessage {
                    id: "sess-v5:msg:3".into(),
                    session_id: "sess-v5".into(),
                    seq: 3,
                    message: text_message(Role::Assistant, "回复2"),
                    created_at_ms: 3_500,
                },
            ],
        )
        .await
        .expect("写消息失败");

    let mut tr0 = v2_trace("r1:step:0", "r1", 0, 0, 2_600);
    tr0.session_id = "sess-v5".into();
    let mut tr1 = v2_trace("r2:step:0", "r2", 2, 0, 3_600);
    tr1.session_id = "sess-v5".into();
    storage
        .append_traces("sess-v5", &[tr0, tr1])
        .await
        .expect("写轨迹失败");

    let snap_t0_first = FileSnapshotRecord {
        id: "snap-0-a".into(),
        session_id: "sess-v5".into(),
        turn_seq: 0,
        run_id: "r1".into(),
        workspace_root: "/repo".into(),
        canonical_path: "/repo/bin.dat".into(),
        relative_path: Some("bin.dat".into()),
        inside_workspace: true,
        path_key: "/repo/bin.dat".into(),
        pre_state: FileSnapshotPreState::Bytes(vec![0, 0xFF, 0xFE, b'x']),
        created_parents: Vec::new(),
        created_at_ms: 2_100,
    };
    let snap_t0_dup = FileSnapshotRecord {
        id: "snap-0-b".into(),
        pre_state: FileSnapshotPreState::Bytes(b"later overwrite should be ignored".to_vec()),
        created_at_ms: 2_200,
        ..snap_t0_first.clone()
    };
    let snap_t2_absent = FileSnapshotRecord {
        id: "snap-2-new".into(),
        session_id: "sess-v5".into(),
        turn_seq: 2,
        run_id: "r2".into(),
        workspace_root: "/repo".into(),
        canonical_path: "/repo/sub/new.txt".into(),
        relative_path: Some("sub/new.txt".into()),
        inside_workspace: true,
        path_key: "/repo/sub/new.txt".into(),
        pre_state: FileSnapshotPreState::Absent,
        created_parents: vec!["/repo/sub".into()],
        created_at_ms: 3_100,
    };
    let snap_t2_over = FileSnapshotRecord {
        id: "snap-2-big".into(),
        session_id: "sess-v5".into(),
        turn_seq: 2,
        run_id: "r2".into(),
        workspace_root: "/repo".into(),
        canonical_path: "/outside/big.bin".into(),
        relative_path: None,
        inside_workspace: false,
        path_key: "/outside/big.bin".into(),
        pre_state: FileSnapshotPreState::Oversized {
            byte_len: 3_000_000,
        },
        created_parents: Vec::new(),
        created_at_ms: 3_200,
    };

    storage
        .append_file_snapshots(
            "sess-v5",
            &[
                snap_t0_first.clone(),
                snap_t0_dup,
                snap_t2_absent.clone(),
                snap_t2_over.clone(),
            ],
        )
        .await
        .expect("写文件快照失败");
    (snap_t0_first, snap_t2_absent, snap_t2_over)
}

#[tokio::test]
async fn schema_v5_persists_deduped_file_snapshots_and_atomic_rewind() {
    use agent_core::{FileSnapshotPreState, FileSnapshotRecord};

    // Schema v5 快照写入（Absent / 非 UTF-8 Bytes / Oversized）、同轮同 path_key 去重与跨轮有序读取
    let dir = TempDir::new().expect("创建临时目录失败");
    let path = dir.path().join("v5.sqlite");
    let storage = SqliteStorage::open(&path).expect("创建 v5 库失败");
    let (snap_t0_first, snap_t2_absent, snap_t2_over) =
        seed_v5_session_and_snapshots(&storage).await;

    // 缺失会话必须拒绝写入快照，防止 INSERT OR IGNORE 掩盖外键错误
    let mut ghost = snap_t0_first.clone();
    ghost.session_id = "missing-sess".into();
    assert!(matches!(
        storage
            .append_file_snapshots("missing-sess", &[ghost])
            .await,
        Err(CoreError::Storage { .. })
    ));

    let all_snaps = storage
        .load_file_snapshots_from("sess-v5", 0)
        .await
        .expect("加载快照失败");
    assert_eq!(
        all_snaps,
        vec![snap_t0_first.clone(), snap_t2_absent, snap_t2_over]
    );

    // 3. 回退到第 2 轮（from_seq = 2, from_turn_seq = 2）：保留第 1 轮消息/轨迹/快照，updated_at_ms 回退为第 1 轮末条轨迹 2600
    let after_turn2_rewind = storage
        .rewind_session_to("sess-v5", 2, 2)
        .await
        .expect("回退第 2 轮失败");
    assert_eq!(after_turn2_rewind.updated_at_ms, 2_600);
    assert_eq!(after_turn2_rewind.workspace_root.as_deref(), Some("/repo"));
    assert_eq!(
        storage
            .load_messages("sess-v5")
            .await
            .expect("读消息")
            .len(),
        2
    );
    assert_eq!(
        storage.load_traces("sess-v5").await.expect("读轨迹").len(),
        1
    );
    assert_eq!(
        storage
            .load_file_snapshots_from("sess-v5", 0)
            .await
            .expect("读快照"),
        vec![snap_t0_first]
    );

    // 4. 首轮回退清空三张子表：COALESCE 安全回落 created_at_ms (1000)，保留会话与工作区绑定
    let after_first_rewind = storage
        .rewind_session_to("sess-v5", 0, 0)
        .await
        .expect("回退首轮失败");
    assert_eq!(after_first_rewind.updated_at_ms, 1_000);
    assert_eq!(after_first_rewind.workspace_root.as_deref(), Some("/repo"));
    assert!(
        storage
            .load_messages("sess-v5")
            .await
            .expect("读消息")
            .is_empty()
    );
    assert!(
        storage
            .load_traces("sess-v5")
            .await
            .expect("读轨迹")
            .is_empty()
    );
    assert!(
        storage
            .load_file_snapshots_from("sess-v5", 0)
            .await
            .expect("读快照")
            .is_empty()
    );

    // 5. 缺失会话回退返回 InvalidInput；级联删除清理快照
    assert!(matches!(
        storage.rewind_session_to("no-such-session", 0, 0).await,
        Err(CoreError::InvalidInput { .. })
    ));

    let cascade_snap = FileSnapshotRecord {
        id: "snap-cascade".into(),
        session_id: "sess-v5".into(),
        turn_seq: 0,
        run_id: "r-del".into(),
        workspace_root: "/repo".into(),
        canonical_path: "/repo/del.txt".into(),
        relative_path: Some("del.txt".into()),
        inside_workspace: true,
        path_key: "/repo/del.txt".into(),
        pre_state: FileSnapshotPreState::Absent,
        created_parents: Vec::new(),
        created_at_ms: 4_000,
    };
    storage
        .append_file_snapshots("sess-v5", &[cascade_snap])
        .await
        .expect("写入级联测试快照失败");
    assert!(storage.delete_session("sess-v5").await.expect("删会话失败"));
    drop(storage);

    let raw = Connection::open(&path).expect("原生连接打开失败");
    let remaining_snaps: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM file_snapshots WHERE session_id = 'sess-v5'",
            [],
            |row| row.get(0),
        )
        .expect("查快照残留失败");
    assert_eq!(remaining_snaps, 0, "删除会话必须级联清理 file_snapshots");
}

async fn seed_v6_four_tables(storage: &SqliteStorage) {
    use agent_core::{FileSnapshotPreState, FileSnapshotRecord, TurnOutcomeRecord};

    storage
        .create_session(make_session("sess-v6", "v6 会话", None, 1_000, 1_000))
        .await
        .expect("创建会话失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 0,
            run_id: "run-0-retry".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 2_900,
        })
        .await
        .expect("写 turn 0 终态失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 2,
            run_id: "run-2".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 3_500,
        })
        .await
        .expect("写 turn 2 终态失败");
    storage
        .append_messages(
            "sess-v6",
            &[
                StoredMessage {
                    id: "m0".into(),
                    session_id: "sess-v6".into(),
                    seq: 0,
                    message: text_message(Role::User, "q0"),
                    created_at_ms: 1_100,
                },
                StoredMessage {
                    id: "m1".into(),
                    session_id: "sess-v6".into(),
                    seq: 1,
                    message: text_message(Role::Assistant, "a0"),
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: "m2".into(),
                    session_id: "sess-v6".into(),
                    seq: 2,
                    message: text_message(Role::User, "q1"),
                    created_at_ms: 3_000,
                },
            ],
        )
        .await
        .expect("写消息失败");
    storage
        .append_traces(
            "sess-v6",
            &[
                TraceEntry {
                    id: "run-0-retry:step:0".into(),
                    session_id: "sess-v6".into(),
                    run_id: "run-0-retry".into(),
                    turn_seq: 0,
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
                    attempts: Vec::new(),
                    created_at_ms: 1_300,
                },
                TraceEntry {
                    id: "run-2:step:0".into(),
                    session_id: "sess-v6".into(),
                    run_id: "run-2".into(),
                    turn_seq: 2,
                    step_index: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    request_model: Some("claude-sonnet-4-5".into()),
                    model: Some("claude-sonnet-4-5".into()),
                    duration_ms: 50,
                    first_token_ms: Some(10),
                    model_duration_ms: Some(40),
                    stop_reason: Some(StopReason::ToolUse),
                    usage: TokenUsage::default(),
                    tool_calls: Vec::new(),
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    context_fingerprint: None,
                    cost_micro_usd: None,
                    attempts: Vec::new(),
                    created_at_ms: 3_200,
                },
            ],
        )
        .await
        .expect("写 Trace 失败");
    storage
        .append_file_snapshots(
            "sess-v6",
            &[
                FileSnapshotRecord {
                    id: "snap-0".into(),
                    session_id: "sess-v6".into(),
                    turn_seq: 0,
                    run_id: "run-0-retry".into(),
                    workspace_root: "/repo".into(),
                    canonical_path: "/repo/a.txt".into(),
                    relative_path: Some("a.txt".into()),
                    inside_workspace: true,
                    path_key: "/repo/a.txt".into(),
                    pre_state: FileSnapshotPreState::Absent,
                    created_parents: Vec::new(),
                    created_at_ms: 1_250,
                },
                FileSnapshotRecord {
                    id: "snap-2".into(),
                    session_id: "sess-v6".into(),
                    turn_seq: 2,
                    run_id: "run-2".into(),
                    workspace_root: "/repo".into(),
                    canonical_path: "/repo/b.txt".into(),
                    relative_path: Some("b.txt".into()),
                    inside_workspace: true,
                    path_key: "/repo/b.txt".into(),
                    pre_state: FileSnapshotPreState::Absent,
                    created_parents: Vec::new(),
                    created_at_ms: 3_150,
                },
            ],
        )
        .await
        .expect("写快照失败");
}

#[tokio::test]
async fn schema_v6_validates_turn_outcome_inputs() {
    use agent_core::TurnOutcomeRecord;

    // 入参校验与不存在会话拒绝
    let dir = TempDir::new().expect("创建临时目录失败");
    let path = dir.path().join("v6.sqlite");
    let storage = SqliteStorage::open(&path).expect("创建 v13 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);

    for bad in [
        TurnOutcomeRecord {
            session_id: "   ".into(),
            turn_seq: 0,
            run_id: "r0".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 100,
        },
        TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 0,
            run_id: "   ".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 100,
        },
        TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: u64::MAX,
            run_id: "r0".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 100,
        },
    ] {
        assert!(matches!(
            storage.record_turn_outcome(&bad).await,
            Err(CoreError::InvalidInput { .. })
        ));
    }
    assert!(matches!(
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "missing-session".into(),
                turn_seq: 0,
                run_id: "r0".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 100,
            })
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        storage.load_turn_outcomes("  ").await,
        Err(CoreError::InvalidInput { .. })
    ));
}

#[tokio::test]
async fn schema_v6_persists_redacted_turn_outcomes_and_handles_overwrite_ordering() {
    use agent_core::TurnOutcomeRecord;

    let dir = TempDir::new().expect("创建临时目录失败");
    let path = dir.path().join("v6-outcomes.sqlite");
    let storage = SqliteStorage::open(&path).expect("创建 v6 库失败");
    storage
        .create_session(make_session("sess-v6", "v6 会话", None, 1_000, 1_000))
        .await
        .expect("创建会话失败");

    let secret_err = "请求失败: Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload123.sig456 \
        key=sk-ant-api03-SECRETKEY1234567890abcdef \
        -----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0\n-----END PRIVATE KEY-----";
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 0,
            run_id: "run-0-fail".into(),
            outcome: RunOutcome::Failed {
                error: secret_err.into(),
            },
            finished_at_ms: 1_800,
        })
        .await
        .expect("写入 Failed 终态失败");

    // 裸 SQL 校验：turn_outcomes.error 绝不含明文凭据
    {
        let raw = Connection::open(&path).expect("裸连接失败");
        let (kind, raw_error): (String, Option<String>) = raw
            .query_row(
                "SELECT outcome_kind, error FROM turn_outcomes WHERE session_id = 'sess-v6' AND turn_seq = 0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("裸查 turn_outcomes 失败");
        assert_eq!(kind, "failed");
        let err_text = raw_error.expect("failed 行必须含 error 文本");
        for leak in [
            "sk-ant-api03-SECRETKEY1234567890abcdef",
            "eyJhbGciOiJIUzI1NiJ9.payload123.sig456",
            "MIIEvQIBADANBgkqhkiG9w0",
        ] {
            assert!(
                !err_text.contains(leak),
                "turn_outcomes.error 泄露明文凭据 `{leak}`: {err_text}"
            );
        }
    }

    assert_eq!(
        storage
            .get_session("sess-v6")
            .await
            .expect("读会话")
            .expect("会话存在")
            .updated_at_ms,
        1_800
    );

    // 逆序写入 turn_seq = 4 / 2，再覆盖 turn_seq = 0，核验按 turn_seq ASC 返回且无重复行
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 4,
            run_id: "run-4".into(),
            outcome: RunOutcome::MaxStepsExceeded,
            finished_at_ms: 4_500,
        })
        .await
        .expect("写入 turn 4 终态失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 2,
            run_id: "run-2".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 3_500,
        })
        .await
        .expect("写入 turn 2 终态失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 0,
            run_id: "run-0-retry".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 2_900,
        })
        .await
        .expect("覆盖 turn 0 终态失败");

    let outcomes = storage
        .load_turn_outcomes("sess-v6")
        .await
        .expect("加载回合终态失败");
    assert_eq!(
        outcomes,
        vec![
            TurnOutcomeRecord {
                session_id: "sess-v6".into(),
                turn_seq: 0,
                run_id: "run-0-retry".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 2_900,
            },
            TurnOutcomeRecord {
                session_id: "sess-v6".into(),
                turn_seq: 2,
                run_id: "run-2".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: 3_500,
            },
            TurnOutcomeRecord {
                session_id: "sess-v6".into(),
                turn_seq: 4,
                run_id: "run-4".into(),
                outcome: RunOutcome::MaxStepsExceeded,
                finished_at_ms: 4_500,
            },
        ]
    );
    assert_eq!(
        storage
            .get_session("sess-v6")
            .await
            .expect("读会话")
            .expect("会话存在")
            .updated_at_ms,
        4_500,
        "较早时间戳覆写不得倒退 sessions.updated_at_ms"
    );
    // 裸 SQL 确认：Failed 被 Completed 覆写后 error 列清空为 NULL
    let raw = Connection::open(&path).expect("裸连接失败");
    let (kind, raw_error): (String, Option<String>) = raw
        .query_row(
            "SELECT outcome_kind, error FROM turn_outcomes WHERE session_id = 'sess-v6' AND turn_seq = 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("裸查覆写行失败");
    assert_eq!(kind, "completed");
    assert_eq!(
        raw_error, None,
        "覆写为 Completed 后旧 error 必须清空为 NULL"
    );
}

#[tokio::test]
async fn schema_v6_rewinds_four_tables_atomically_validates_corrupt_rows_and_cascades() {
    use agent_core::TurnOutcomeRecord;

    let dir = TempDir::new().expect("创建临时目录失败");
    let path = dir.path().join("v6-rewind.sqlite");
    let storage = SqliteStorage::open(&path).expect("创建 v6 库失败");
    seed_v6_four_tables(&storage).await;

    // 回退到 turn_seq = 2：剩余第 0 轮消息(1200)/Trace(1300)/终态(2900)，updated_at_ms 必须取 2900
    let rewound_mid = storage
        .rewind_session_to("sess-v6", 2, 2)
        .await
        .expect("回退第 2 轮失败");
    assert_eq!(
        rewound_mid.updated_at_ms, 2_900,
        "重算 updated_at_ms 必须纳入剩余 turn_outcomes.finished_at_ms"
    );
    assert_eq!(storage.load_messages("sess-v6").await.unwrap().len(), 2);
    assert_eq!(storage.load_traces("sess-v6").await.unwrap().len(), 1);
    assert_eq!(
        storage
            .load_file_snapshots_from("sess-v6", 0)
            .await
            .unwrap()
            .len(),
        1
    );
    let remaining_outcomes = storage.load_turn_outcomes("sess-v6").await.unwrap();
    assert_eq!(remaining_outcomes.len(), 1);
    assert_eq!(remaining_outcomes[0].turn_seq, 0);

    // 首轮全清：四表全空后 updated_at_ms 安全回落 sessions.created_at_ms (1000)
    let rewound_all = storage
        .rewind_session_to("sess-v6", 0, 0)
        .await
        .expect("回退首轮失败");
    assert_eq!(rewound_all.updated_at_ms, 1_000);
    assert!(storage.load_messages("sess-v6").await.unwrap().is_empty());
    assert!(storage.load_traces("sess-v6").await.unwrap().is_empty());
    assert!(
        storage
            .load_file_snapshots_from("sess-v6", 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        storage
            .load_turn_outcomes("sess-v6")
            .await
            .unwrap()
            .is_empty()
    );

    // 损坏行校验（非法 outcome_kind、failed 缺 error、负 turn_seq）与 ON DELETE CASCADE 级联删除
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-v6".into(),
            turn_seq: 0,
            run_id: "run-corrupt".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 2_000,
        })
        .await
        .expect("写入待测记录失败");
    drop(storage);

    for (sql, expected_needle) in [
        (
            "UPDATE turn_outcomes SET outcome_kind = 'mystery' WHERE session_id = 'sess-v6'",
            "mystery",
        ),
        (
            "UPDATE turn_outcomes SET outcome_kind = 'failed', error = NULL WHERE session_id = 'sess-v6'",
            "error",
        ),
        (
            "UPDATE turn_outcomes SET turn_seq = -1, outcome_kind = 'completed', error = NULL WHERE session_id = 'sess-v6'",
            "turn_seq",
        ),
    ] {
        {
            let raw = Connection::open(&path).expect("原生连接失败");
            raw.execute(sql, []).expect("篡改损坏行失败");
        }
        let reopened = SqliteStorage::open(&path).expect("重开库失败");
        assert!(matches!(
            reopened.load_turn_outcomes("sess-v6").await,
            Err(CoreError::Storage { message }) if message.contains(expected_needle)
        ));
    }

    // 删除会话级联清理 turn_outcomes
    let storage = SqliteStorage::open(&path).expect("重开库失败");
    assert!(storage.delete_session("sess-v6").await.expect("删会话失败"));
    drop(storage);
    let raw = Connection::open(&path).expect("原生连接失败");
    let remaining_outcomes: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM turn_outcomes WHERE session_id = 'sess-v6'",
            [],
            |row| row.get(0),
        )
        .expect("查终态残留失败");
    assert_eq!(remaining_outcomes, 0, "删除会话必须级联清理 turn_outcomes");
}

fn sample_compaction(
    id: &str,
    session_id: &str,
    seqs: (u64, u64, u64),
    summary_text: &str,
    focus_prompt: Option<&str>,
    created_at_ms: i64,
) -> agent_core::CompactionRecord {
    let (anchor_turn_seq, source_max_seq, first_kept_seq) = seqs;
    agent_core::CompactionRecord {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        anchor_turn_seq,
        source_max_seq,
        first_kept_seq,
        summary_text: summary_text.to_owned(),
        details: agent_core::CompactionDetails {
            trigger_kind: agent_core::CompactionTriggerKind::Auto,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 100_000,
            tokens_after: 12_000,
            usage: Some(TokenUsage {
                input_tokens: 9_000,
                output_tokens: 1_200,
                ..TokenUsage::default()
            }),
            read_files: vec!["src/lib.rs".into()],
            modified_files: vec!["src/schema.rs".into()],
            focus_prompt: focus_prompt.map(str::to_owned),
            cost_micro_usd: None,
            active_skill_ids: Vec::new(),
        },
        created_at_ms,
    }
}

#[tokio::test]
async fn schema_v7_roundtrips_trace_context_columns() {
    // traces 新列（context_through_seq / context_hard_truncated / context_compaction_id）完整往返与损坏行拦截
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v15 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);
    storage
        .create_session(make_session("sess-v7", "v7 会话", None, 1_000, 1_000))
        .await
        .expect("建会话失败");
    let mut t0 = plain_trace("run-0:step:0", "sess-v7", 0, 1_200);
    t0.context_through_seq = Some(3);
    t0.context_hard_truncated = true;
    t0.context_compaction_id = Some("cmp-0".into());
    let t1 = plain_trace("run-0:step:1", "sess-v7", 1, 1_300);
    storage
        .append_traces("sess-v7", &[t0.clone(), t1.clone()])
        .await
        .expect("写入 v7 Trace 失败");
    let loaded = storage
        .load_traces("sess-v7")
        .await
        .expect("读取 v7 Trace 失败");
    assert_eq!(loaded, vec![t0, t1]);

    // 损坏 context_hard_truncated 必须返回 CoreError::Storage
    drop(storage);
    {
        let raw = Connection::open(&path).expect("原生连接失败");
        raw.execute(
            "UPDATE traces SET context_hard_truncated = 2 WHERE id = 'run-0:step:0'",
            [],
        )
        .expect("篡改 context_hard_truncated 失败");
    }
    let reopened = SqliteStorage::open(&path).expect("重开库失败");
    assert!(matches!(
        reopened.load_traces("sess-v7").await,
        Err(CoreError::Storage { message }) if message.contains("context_hard_truncated")
    ));
}

#[tokio::test]
async fn schema_v7_compactions_validation_redaction_ordering_and_cascade() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v7 库失败");
    storage
        .create_session(make_session("sess-cmp", "压缩会话", None, 1_000, 1_000))
        .await
        .expect("建会话失败");

    // 1. 不变量校验失败与超 i64 序号返回 InvalidInput 且不写库；不存在会话返回 Storage
    for bad in [
        sample_compaction("   ", "sess-cmp", (0, 1, 2), "有效摘要", None, 2_000),
        sample_compaction("c-bad-1", "sess-cmp", (0, 1, 2), "  \n ", None, 2_000),
        sample_compaction("c-bad-2", "sess-cmp", (2, 1, 3), "有效摘要", None, 2_000),
        sample_compaction("c-bad-3", "sess-cmp", (0, 2, 2), "有效摘要", None, 2_000),
        sample_compaction(
            "c-bad-4",
            "sess-cmp",
            (0, 1, u64::MAX),
            "有效摘要",
            None,
            2_000,
        ),
    ] {
        assert!(matches!(
            storage.append_compaction(&bad).await,
            Err(CoreError::InvalidInput { .. })
        ));
    }
    assert!(matches!(
        storage
            .append_compaction(&sample_compaction(
                "c-ghost",
                "sess-missing",
                (0, 1, 2),
                "有效摘要",
                None,
                2_000,
            ))
            .await,
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        storage.load_compactions("  ").await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(
        storage
            .load_compactions("sess-cmp")
            .await
            .unwrap()
            .is_empty()
    );

    // 2. 脱敏、updated_at_ms 推进与按 (first_kept_seq, created_at_ms, id) 排序
    let c_later = sample_compaction(
        "cmp-b",
        "sess-cmp",
        (2, 5, 6),
        "摘要含令牌 Bearer secret_tok_999 与 sk-ant-api03-COMPACTLEAK01",
        Some("保留重点含 sk-proj-FOCUSLEAK02"),
        4_000,
    );
    let c_early_2 = sample_compaction("cmp-a2", "sess-cmp", (0, 1, 2), "早检查点2", None, 3_000);
    let c_early_1 = sample_compaction("cmp-a1", "sess-cmp", (0, 1, 2), "早检查点1", None, 3_000);
    storage.append_compaction(&c_later).await.unwrap();
    storage.append_compaction(&c_early_2).await.unwrap();
    storage.append_compaction(&c_early_1).await.unwrap();

    let session = storage.get_session("sess-cmp").await.unwrap().unwrap();
    assert_eq!(session.updated_at_ms, 4_000);

    let loaded = storage.load_compactions("sess-cmp").await.unwrap();
    let ids: Vec<&str> = loaded.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["cmp-a1", "cmp-a2", "cmp-b"]);
    assert!(!loaded[2].summary_text.contains("secret_tok_999"));
    assert!(!loaded[2].summary_text.contains("COMPACTLEAK01"));
    assert!(loaded[2].summary_text.contains("[REDACTED]"));
    let focus = loaded[2].details.focus_prompt.as_deref().unwrap();
    assert!(!focus.contains("FOCUSLEAK02"));
    assert!(focus.contains("[REDACTED]"));

    // 原生 SQL 直查确认磁盘零明文密钥
    drop(storage);
    {
        let raw = Connection::open(&path).expect("原生连接失败");
        let (raw_summary, raw_details): (String, String) = raw
            .query_row(
                "SELECT summary_text, details_json FROM session_compactions WHERE id = 'cmp-b'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("直查 session_compactions 失败");
        assert!(!raw_summary.contains("COMPACTLEAK01"));
        assert!(!raw_summary.contains("secret_tok_999"));
        assert!(!raw_details.contains("FOCUSLEAK02"));
    }

    // 3. 损坏行拦截（违反序号不变量与非法 details_json）与删除会话级联清理
    let storage = SqliteStorage::open(&path).expect("重开库失败");
    assert!(matches!(
        storage.append_compaction(&c_early_1).await,
        Err(CoreError::Storage { .. })
    ));
    drop(storage);
    for sql in [
        "UPDATE session_compactions SET source_max_seq = 9 WHERE id = 'cmp-a1'",
        "UPDATE session_compactions SET source_max_seq = 1, details_json = '{bad' WHERE id = 'cmp-a1'",
    ] {
        {
            let raw = Connection::open(&path).expect("原生连接失败");
            raw.execute(sql, []).expect("篡改损坏检查点行失败");
        }
        let reopened = SqliteStorage::open(&path).expect("重开库失败");
        assert!(matches!(
            reopened.load_compactions("sess-cmp").await,
            Err(CoreError::Storage { .. })
        ));
    }

    let storage = SqliteStorage::open(&path).expect("重开库失败");
    assert!(storage.delete_session("sess-cmp").await.unwrap());
    drop(storage);
    let raw = Connection::open(&path).expect("原生连接失败");
    let count: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM session_compactions WHERE session_id = 'sess-cmp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn schema_v7_rewind_preserves_untouched_compactions_and_recalculates_updated_at() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v7 库失败");
    storage
        .create_session(make_session("sess-rw", "回退联动", None, 1_000, 1_000))
        .await
        .unwrap();

    // 构造 Turn 1 (seq 0..=1, turn_seq=0)、Turn 2 (seq 2..=5, turn_seq=2)、Turn 3 (seq 6..=7, turn_seq=6)
    let msgs: Vec<StoredMessage> = [
        (0, Role::User, "T1U", 1_100),
        (1, Role::Assistant, "T1A", 1_200),
        (2, Role::User, "T2U", 2_100),
        (3, Role::Assistant, "T2A1", 2_200),
        (4, Role::Tool, "T2T", 2_300),
        (5, Role::Assistant, "T2A2", 2_400),
        (6, Role::User, "T3U", 3_100),
        (7, Role::Assistant, "T3A", 3_200),
    ]
    .into_iter()
    .map(|(seq, role, text, ts)| StoredMessage {
        id: format!("m-{seq}"),
        session_id: "sess-rw".into(),
        seq,
        message: text_message(role, text),
        created_at_ms: ts,
    })
    .collect();
    storage.append_messages("sess-rw", &msgs).await.unwrap();

    // C1 仅摘要 Turn 1 (anchor=0, source_max=1, first_kept=2, ts=5_000)
    // C2 摘要至 Turn 2 (anchor=2, source_max=5, first_kept=6, ts=9_000)
    storage
        .append_compaction(&sample_compaction(
            "cmp-t1",
            "sess-rw",
            (0, 1, 2),
            "摘要 Turn 1",
            None,
            5_000,
        ))
        .await
        .unwrap();
    storage
        .append_compaction(&sample_compaction(
            "cmp-t2",
            "sess-rw",
            (2, 5, 6),
            "摘要 Turn 1+2",
            None,
            9_000,
        ))
        .await
        .unwrap();

    // 1. 回退 Turn 3 (from_seq=6, from_turn_seq=6)：两枚早期检查点均保留，updated_at_ms 由 C2 的 9_000 锚定
    let after_t3 = storage.rewind_session_to("sess-rw", 6, 6).await.unwrap();
    assert_eq!(after_t3.updated_at_ms, 9_000);
    let ids_after_t3: Vec<String> = storage
        .load_compactions("sess-rw")
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids_after_t3, vec!["cmp-t1", "cmp-t2"]);

    // 2. 回退 Turn 2 (from_seq=2, from_turn_seq=2)：保留 C1、删除 C2，updated_at_ms 重算为 C1 的 5_000
    let after_t2 = storage.rewind_session_to("sess-rw", 2, 2).await.unwrap();
    assert_eq!(after_t2.updated_at_ms, 5_000);
    let ids_after_t2: Vec<String> = storage
        .load_compactions("sess-rw")
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids_after_t2, vec!["cmp-t1"]);

    // 3. 回退 Turn 1 (from_seq=0, from_turn_seq=0)：检查点清空，updated_at_ms 回落 created_at_ms (1_000)
    let after_t1 = storage.rewind_session_to("sess-rw", 0, 0).await.unwrap();
    assert_eq!(after_t1.updated_at_ms, 1_000);
    assert!(
        storage
            .load_compactions("sess-rw")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn schema_v8_roundtrips_cost_and_aggregates_session_costs() {
    // 1. traces.cost_micro_usd 与 CompactionDetails.cost_micro_usd 精确往返（含 NULL 与 0 免费）
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v15 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);

    for (sid, title) in [
        ("sess-unpriced", "纯未定价"),
        ("sess-free", "免费模型"),
        ("sess-mixed", "混合与压缩"),
    ] {
        storage
            .create_session(make_session(sid, title, None, 1_000, 1_000))
            .await
            .expect("创建测试会话失败");
    }

    // 越界 cost_micro_usd (> i64::MAX) 写入返回 InvalidInput
    let mut bad_trace = plain_trace("run-bad:step:0", "sess-unpriced", 0, 1_100);
    bad_trace.cost_micro_usd = Some((i64::MAX as u64) + 1);
    assert!(matches!(
        storage.append_traces("sess-unpriced", &[bad_trace]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    let unpriced_trace = plain_trace("run-u:step:0", "sess-unpriced", 0, 1_100);
    storage
        .append_traces("sess-unpriced", std::slice::from_ref(&unpriced_trace))
        .await
        .unwrap();

    let mut free_trace = plain_trace("run-f:step:0", "sess-free", 0, 1_200);
    free_trace.cost_micro_usd = Some(0);
    storage
        .append_traces("sess-free", std::slice::from_ref(&free_trace))
        .await
        .unwrap();

    let mut priced_t0 = plain_trace("run-m:step:0", "sess-mixed", 0, 1_300);
    priced_t0.turn_seq = 0;
    priced_t0.cost_micro_usd = Some(42_500);
    let mut unpriced_t1 = plain_trace("run-m:step:1", "sess-mixed", 1, 1_400);
    unpriced_t1.turn_seq = 0;
    let mut priced_t2 = plain_trace("run-m2:step:0", "sess-mixed", 0, 2_500);
    priced_t2.turn_seq = 2;
    priced_t2.cost_micro_usd = Some(10_000);
    storage
        .append_traces(
            "sess-mixed",
            &[priced_t0.clone(), unpriced_t1.clone(), priced_t2.clone()],
        )
        .await
        .unwrap();

    let mut cmp = sample_compaction("cmp-cost", "sess-mixed", (0, 1, 2), "压缩摘要", None, 2_000);
    cmp.details.cost_micro_usd = Some(7_500);
    storage.append_compaction(&cmp).await.unwrap();

    // 验证 load_traces 与 load_compactions 精确往返
    assert_eq!(
        storage.load_traces("sess-unpriced").await.unwrap(),
        vec![unpriced_trace]
    );
    assert_eq!(
        storage.load_traces("sess-free").await.unwrap(),
        vec![free_trace]
    );
    assert_eq!(
        storage.load_traces("sess-mixed").await.unwrap(),
        vec![priced_t0, unpriced_t1, priced_t2]
    );
    assert_eq!(
        storage.load_compactions("sess-mixed").await.unwrap()[0]
            .details
            .cost_micro_usd,
        Some(7_500)
    );

    // 3. 会话累计费用聚合：NULL（未知）vs Some(0)（免费）vs traces+compactions 求和
    assert_eq!(
        storage
            .load_session_cost_micro_usd("sess-unpriced")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        storage
            .load_session_cost_micro_usd("sess-free")
            .await
            .unwrap(),
        Some(0)
    );
    assert_eq!(
        storage
            .load_session_cost_micro_usd("sess-mixed")
            .await
            .unwrap(),
        Some(60_000)
    );
    let all_costs = storage.load_all_session_costs_micro_usd().await.unwrap();
    assert_eq!(all_costs.get("sess-unpriced"), None);
    assert_eq!(all_costs.get("sess-free"), Some(&0));
    assert_eq!(all_costs.get("sess-mixed"), Some(&60_000));

    // 4. 回退截断后，已截断轮次的 Trace 费用不得继续计入会话累计费用
    storage
        .append_messages(
            "sess-mixed",
            &[
                StoredMessage {
                    id: "m0".into(),
                    session_id: "sess-mixed".into(),
                    seq: 0,
                    message: text_message(Role::User, "u0"),
                    created_at_ms: 1_050,
                },
                StoredMessage {
                    id: "m1".into(),
                    session_id: "sess-mixed".into(),
                    seq: 1,
                    message: text_message(Role::Assistant, "a0"),
                    created_at_ms: 1_300,
                },
                StoredMessage {
                    id: "m2".into(),
                    session_id: "sess-mixed".into(),
                    seq: 2,
                    message: text_message(Role::User, "u1"),
                    created_at_ms: 2_100,
                },
            ],
        )
        .await
        .unwrap();
    storage.rewind_session_to("sess-mixed", 2, 2).await.unwrap();
    assert_eq!(
        storage
            .load_session_cost_micro_usd("sess-mixed")
            .await
            .unwrap(),
        Some(50_000)
    );

    // 5. 数据库负数损坏行必须在 load_traces 与费用聚合中拦截为 CoreError::Storage
    drop(storage);
    {
        let raw = Connection::open(&path).expect("原生连接失败");
        raw.execute(
            "UPDATE traces SET cost_micro_usd = -5 WHERE id = 'run-m:step:0'",
            [],
        )
        .expect("篡改负数费用失败");
    }
    let reopened = SqliteStorage::open(&path).expect("重开库失败");
    assert!(matches!(
        reopened.load_traces("sess-mixed").await,
        Err(CoreError::Storage { message }) if message.contains("cost_micro_usd")
    ));
    assert!(matches!(
        reopened.load_session_cost_micro_usd("sess-mixed").await,
        Err(CoreError::Storage { message }) if message.contains("cost_micro_usd")
    ));
    assert!(matches!(
        reopened.load_all_session_costs_micro_usd().await,
        Err(CoreError::Storage { message }) if message.contains("cost_micro_usd")
    ));
}

#[tokio::test]
async fn cold_start_concurrent_open_succeeds_and_initializes_schema() {
    let (_dir, db_path) = temp_db_path();
    let workers = 6usize;
    let barrier = Arc::new(std::sync::Barrier::new(workers));
    let handles: Vec<_> = (0..workers)
        .map(|i| {
            let path = db_path.clone();
            let bar = Arc::clone(&barrier);
            std::thread::spawn(move || {
                bar.wait();
                SqliteStorage::open(&path)
                    .unwrap_or_else(|e| panic!("并发冷启动第 {i} 线程 open 失败：{e}"))
            })
        })
        .collect();

    let stores: Vec<SqliteStorage> = handles
        .into_iter()
        .map(|h| h.join().expect("并发 open 线程 panic"))
        .collect();
    stores[0]
        .create_session(make_session("s-cold", "并发冷启动", None, 10, 10))
        .await
        .expect("并发打开后建表写入应成功");
    let listed = stores[workers - 1]
        .list_sessions()
        .await
        .expect("任一并发实例应能读出新会话");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "s-cold");
}

#[tokio::test]
async fn rejects_corrupt_database_missing_v8_table_and_fs_open_errors() {
    // 1. 截断/非 SQLite 头损坏文件必须拒绝。
    let (_d1, trunc_path) = temp_db_path();
    std::fs::write(&trunc_path, b"SQLite format 3\0corrupt-truncated").unwrap();
    assert!(matches!(
        SqliteStorage::open(&trunc_path),
        Err(CoreError::Storage { .. })
    ));

    // 2. 传入已存在目录或父路径为普通文件时的文件系统打开失败映射。
    let (fs_dir, _) = temp_db_path();
    assert!(matches!(
        SqliteStorage::open(fs_dir.path()),
        Err(CoreError::Storage { .. })
    ));
    let file_parent = fs_dir.path().join("not_a_dir");
    std::fs::write(&file_parent, b"regular-file").unwrap();
    assert!(matches!(
        SqliteStorage::open(file_parent.join("zach-agent.sqlite")),
        Err(CoreError::Storage { .. })
    ));

    // 3. 损坏 WAL 伴生文件（有效 DB + 损坏 WAL 帧或截断主库页）。
    let (_d_wal, wal_db) = temp_db_path();
    {
        let storage = SqliteStorage::open(&wal_db).expect("初始化 DB 失败");
        storage
            .create_session(make_session("s-wal", "WAL测试", None, 1, 1))
            .await
            .unwrap();
    }
    // 截断主 DB 至 100 字节头部（不足完整页面），重开时 WAL/页面校验必失败为 CoreError::Storage。
    let mut header_only = std::fs::read(&wal_db).unwrap();
    header_only.truncate(64);
    std::fs::write(&wal_db, &header_only).unwrap();
    assert!(matches!(
        SqliteStorage::open(&wal_db),
        Err(CoreError::Storage { .. })
    ));

    // 4. user_version = 当前版本但缺失核心表（v8 schema 被人工破坏）：建连后访问缺表操作显式报错。
    let (_d_missing, missing_path) = temp_db_path();
    {
        let raw = Connection::open(&missing_path).unwrap();
        raw.execute_batch(&format!(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                model TEXT,
                workspace_root TEXT,
                approval_mode TEXT NOT NULL DEFAULT 'auto_edit',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            PRAGMA user_version = {CURRENT_SCHEMA_VERSION};"
        ))
        .unwrap();
    }
    let broken = SqliteStorage::open(&missing_path).expect("v8 同版本号建连");
    assert!(matches!(
        broken.load_traces("any").await,
        Err(CoreError::Storage { .. })
    ));
}

#[tokio::test]
async fn busy_timeout_waits_short_lock_and_same_session_concurrent_writes_stay_consistent() {
    let (_dir, db_path) = temp_db_path();
    let storage = Arc::new(SqliteStorage::open(&db_path).expect("打开数据库失败"));

    // 1. 短暂持锁 (~200ms)：busy_timeout 等待锁释放后写入应顺利成功，不直接返回 SQLITE_BUSY。
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let locker_path = db_path.clone();
    let locker = std::thread::spawn(move || {
        let mut raw = Connection::open(&locker_path).expect("原生连接失败");
        let tx = raw
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .expect("开启排他锁失败");
        tx.execute("INSERT INTO sessions (id, title, created_at_ms, updated_at_ms) VALUES ('s-lock', 'lock', 1, 1)", [])
            .unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        tx.commit().unwrap();
    });
    locked_rx.recv().unwrap();
    storage
        .create_session(make_session("s-after-wait", "等待后写入", None, 2, 2))
        .await
        .expect("短锁释放后应在 busy_timeout 内重试成功");
    locker.join().expect("短锁线程 panic");

    // 2. 同 session_id 高并发交错 append_messages / append_traces 保持全量一致。
    storage
        .create_session(make_session("s-race", "并发写", None, 10, 10))
        .await
        .unwrap();
    let mut tasks = Vec::new();
    for i in 0u64..8 {
        let st = Arc::clone(&storage);
        tasks.push(tokio::spawn(async move {
            st.append_messages(
                "s-race",
                &[StoredMessage {
                    id: format!("m-{i}"),
                    session_id: "s-race".into(),
                    seq: i,
                    message: text_message(Role::User, &format!("msg-{i}")),
                    created_at_ms: i64::try_from(100 + i).unwrap(),
                }],
            )
            .await
            .unwrap();
            st.append_traces(
                "s-race",
                &[plain_trace(
                    &format!("t-{i}"),
                    "s-race",
                    u32::try_from(i).unwrap(),
                    i64::try_from(200 + i).unwrap(),
                )],
            )
            .await
            .unwrap();
        }));
    }
    for t in tasks {
        t.await.expect("并发写入任务 panic");
    }
    assert_eq!(storage.load_messages("s-race").await.unwrap().len(), 8);
    assert_eq!(storage.load_traces("s-race").await.unwrap().len(), 8);
}

#[tokio::test]
async fn busy_timeout_expires_and_returns_storage_error_under_long_exclusive_lock() {
    let (_dir, db_path) = temp_db_path();
    // 生产默认 5000ms busy_timeout 已由 schema 单测断言；此处注入短超时覆盖真实 SQLite 锁超时路径，避免每次测试硬等 5s。
    let storage = SqliteStorage::open_with_busy_timeout(&db_path, 150).expect("打开数据库失败");

    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let locker_path = db_path.clone();
    let locker = std::thread::spawn(move || {
        let raw = Connection::open(&locker_path).expect("原生连接失败");
        raw.execute_batch("BEGIN EXCLUSIVE;")
            .expect("开启长排他锁失败");
        locked_tx.send(()).unwrap();
        let _ = release_rx.recv();
        let _ = raw.execute_batch("ROLLBACK;");
    });
    locked_rx.recv().unwrap();

    let t0 = std::time::Instant::now();
    let err = storage
        .create_session(make_session("s-timeout", "超时会话", None, 1, 1))
        .await
        .expect_err("超过 busy_timeout 的独占锁应返回 CoreError::Storage");
    let elapsed = t0.elapsed();
    let _ = release_tx.send(());
    locker.join().expect("长锁线程 panic");

    assert!(
        matches!(err, CoreError::Storage { .. }),
        "超时应返回 CoreError::Storage，实际：{err:?}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(120),
        "应等待接近 150ms busy_timeout 后再失败，实际耗时：{elapsed:?}"
    );
}

#[tokio::test]
async fn schema_v9_persists_approval_mode_without_mutating_updated_at() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v15 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);

    storage
        .create_session(SessionRecord {
            id: "sess-mode".into(),
            title: "审批模式".into(),
            model: None,
            workspace_root: Some("/repo".into()),
            approval_mode: ApprovalMode::ReadOnly,
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 2000,
        })
        .await
        .expect("创建会话失败");

    assert_eq!(
        storage
            .update_session_approval_mode("missing-id", ApprovalMode::FullAuto)
            .await
            .expect("更新不存在会话不应报存储错"),
        None
    );

    let updated = storage
        .update_session_approval_mode("sess-mode", ApprovalMode::FullAuto)
        .await
        .expect("切换审批模式失败")
        .expect("会话应存在");
    assert_eq!(updated.approval_mode, ApprovalMode::FullAuto);
    assert_eq!(
        updated.updated_at_ms, 2000,
        "切换审批模式不得修改 updated_at_ms"
    );
    drop(storage);

    let reopened = SqliteStorage::open(&path).expect("重开 v9 库失败");
    let got = reopened
        .get_session("sess-mode")
        .await
        .expect("读取会话失败")
        .expect("会话应存在");
    assert_eq!(got.approval_mode, ApprovalMode::FullAuto);
    assert_eq!(got.updated_at_ms, 2000);
    drop(reopened);

    // 验证 CHECK 约束拒绝非法 approval_mode 值。
    let raw = Connection::open(&path).expect("打开原生连接失败");
    assert!(
        raw.execute(
            "INSERT INTO sessions (id, title, model, workspace_root, approval_mode, created_at_ms, updated_at_ms)
             VALUES ('bad-mode', 'bad', NULL, NULL, 'yolo', 1, 1)",
            [],
        )
        .is_err()
    );
}

#[tokio::test]
async fn schema_v10_roundtrips_request_model_and_context_fingerprint() {
    // traces.request_model 与 traces.context_fingerprint 完整跨重开往返。
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v15 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);
    storage
        .create_session(make_session("sess-v10", "v10 会话", None, 1_000, 1_000))
        .await
        .expect("建会话失败");

    let mut t0 = plain_trace("run-0:step:0", "sess-v10", 0, 1_200);
    t0.request_model = Some("gpt-4o".into());
    t0.model = Some("gpt-4o-2024-08-06".into());
    t0.context_fingerprint = Some("0123456789abcdef0123456789abcdef".into());
    let t1 = plain_trace("run-0:step:1", "sess-v10", 1, 1_300);

    storage
        .append_traces("sess-v10", &[t0.clone(), t1.clone()])
        .await
        .expect("写入 v10 Trace 失败");
    drop(storage);

    let reopened = SqliteStorage::open(&path).expect("重开 v10 库失败");
    let loaded = reopened
        .load_traces("sess-v10")
        .await
        .expect("加载 v10 Trace 失败");
    assert_eq!(loaded, vec![t0, t1]);
}

fn test_png_bytes(width: u32, height: u32, salt: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(34);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0, salt]);
    out
}

fn test_webp_vp8x_bytes(width: u32, height: u32, salt: u8) -> Vec<u8> {
    let w = width - 1;
    let h = height - 1;
    let payload = [
        0x10,
        0,
        0,
        salt,
        (w & 0xFF) as u8,
        ((w >> 8) & 0xFF) as u8,
        ((w >> 16) & 0xFF) as u8,
        (h & 0xFF) as u8,
        ((h >> 8) & 0xFF) as u8,
        ((h >> 16) & 0xFF) as u8,
    ];
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8X");
    out.extend_from_slice(&10u32.to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

#[tokio::test]
async fn schema_v13_persists_dedup_attachments_and_same_message_duplicates() {
    use agent_core::{NewAttachment, UserAttachmentInput};

    // 空会话 seq=0 原子写入、同消息重复图 INSERT OR IGNORE、跨会话/跨来源 SHA-256 全局去重、用户正文不脱敏与回滚无残留
    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);
    for sid in ["s1", "s2"] {
        storage
            .create_session(make_session(sid, sid, None, 1_000, 1_000))
            .await
            .unwrap();
    }

    let png_bytes = test_png_bytes(120, 80, 1);
    let webp_bytes = test_webp_vp8x_bytes(64, 32, 2);
    let raw_user_text = "token sk-ant-api03-RAWUSERSECRET1234567890 保留原文";

    let missing_err = storage
        .persist_user_message_with_attachments(
            "no-such-session",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes.clone(),
            })],
            2_000,
            Box::new(|_| text_message(Role::User, "hi")),
        )
        .await
        .expect_err("不存在会话必须失败");
    assert!(matches!(missing_err, CoreError::Storage { .. }));

    let role_err = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes.clone(),
            })],
            2_000,
            Box::new(|_| text_message(Role::Assistant, "wrong role")),
        )
        .await
        .expect_err("非 User 角色消息必须拒绝");
    assert!(matches!(role_err, CoreError::InvalidInput { .. }));
    assert!(storage.load_messages("s1").await.unwrap().is_empty());

    // 同消息包含两份完全相同 PNG + 一份 WebP，INSERT OR IGNORE 必须安全落盘且返回 3 条顺序记录
    let (m0, atts0) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: png_bytes.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: png_bytes.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/webp".into(),
                    bytes: webp_bytes.clone(),
                }),
            ],
            2_000,
            Box::new(move |recs| {
                assert_eq!(recs.len(), 3);
                assert_eq!(recs[0].sha256, recs[1].sha256);
                assert_ne!(recs[0].sha256, recs[2].sha256);
                assert_eq!(recs[0].created_at_ms, 2_000);
                text_message(Role::User, raw_user_text)
            }),
        )
        .await
        .expect("同消息重复图原子落盘应成功");
    assert_eq!(m0.seq, 0);
    assert_eq!(
        m0.message.content,
        vec![ContentBlock::Text {
            text: raw_user_text.into()
        }]
    );
    assert_eq!(atts0.len(), 3);
    assert_eq!((atts0[0].width, atts0[0].height), (120, 80));
    assert_eq!((atts0[2].width, atts0[2].height), (64, 32));

    let (m_s2, atts_s2) = storage
        .persist_user_message_with_attachments(
            "s2",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes.clone(),
            })],
            2_500,
            Box::new(|_| text_message(Role::User, "dup")),
        )
        .await
        .expect("跨会话复用相同原件应成功");
    assert_eq!(m_s2.seq, 0);
    assert_eq!(atts_s2[0].sha256, atts0[0].sha256);

    // 工具读图与用户图相同字节同样全局去重只存一份，同 message_seq 重复写入工具图也不报错
    let tool_dup0 = storage
        .persist_tool_attachment(
            "s2",
            2,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes.clone(),
            },
            2_600,
        )
        .await
        .expect("工具同字节去重写入应成功");
    let tool_dup1 = storage
        .persist_tool_attachment(
            "s2",
            2,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes,
            },
            2_610,
        )
        .await
        .expect("同 message_seq 重复工具图 INSERT OR IGNORE 应安全通过");
    assert_eq!(tool_dup0.sha256, atts0[0].sha256);
    assert_eq!(tool_dup1.sha256, atts0[0].sha256);

    let att_dir = dir.path().join("attachments");
    let mut disk_files: Vec<String> = std::fs::read_dir(&att_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    disk_files.sort();
    let mut expected = vec![
        format!("{}.webp", atts0[2].sha256),
        format!("{}.png", atts0[0].sha256),
    ];
    expected.sort();
    assert_eq!(disk_files, expected);

    // 校验 SQLite 表内行数：attachment_blobs 仅 2 行，s1 msg 0 仅 2 条去重链接行，s2 仅 2 条链接行
    let raw = Connection::open(&db_path).unwrap();
    let blob_count: i64 = raw
        .query_row("SELECT COUNT(*) FROM attachment_blobs", [], |r| r.get(0))
        .unwrap();
    let s1_links: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE session_id = 's1' AND message_seq = 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let s2_links: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE session_id = 's2'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(blob_count, 2);
    assert_eq!(s1_links, 2);
    assert_eq!(s2_links, 2);
}

#[tokio::test]
async fn schema_v13_load_attachment_blob_and_in_memory_roundtrip() {
    use agent_core::{NewAttachment, UserAttachmentInput};

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    storage
        .create_session(make_session("s1", "s1", None, 1_000, 1_000))
        .await
        .unwrap();
    let png_bytes = test_png_bytes(16, 12, 1);
    let webp_bytes = test_webp_vp8x_bytes(64, 32, 2);
    let (_, atts) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: png_bytes.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/webp".into(),
                    bytes: webp_bytes,
                }),
            ],
            2_000,
            Box::new(|_| text_message(Role::User, "hi")),
        )
        .await
        .unwrap();

    let blob = storage
        .load_attachment_blob(&atts[0].sha256)
        .await
        .unwrap()
        .expect("按 sha256 加载原件应命中");
    assert_eq!(blob.media_type, "image/png");
    assert_eq!(blob.bytes, png_bytes);
    assert_eq!(storage.load_attachment_blob("../evil").await.unwrap(), None);
    assert!(matches!(
        storage.load_attachment_blob("   ").await,
        Err(CoreError::InvalidInput { .. })
    ));

    std::fs::remove_file(
        dir.path()
            .join("attachments")
            .join(format!("{}.webp", atts[1].sha256)),
    )
    .unwrap();
    assert_eq!(
        storage.load_attachment_blob(&atts[1].sha256).await.unwrap(),
        None
    );

    // open_in_memory() 内存字节映射与单/多块 SHA-256 一致性校验
    let mut parity_200 = test_png_bytes(64, 32, 7);
    parity_200.pop();
    parity_200.resize(200, 7);
    let mem = SqliteStorage::open_in_memory().expect("打开内存库失败");
    mem.create_session(make_session("ms", "mem", None, 10, 10))
        .await
        .unwrap();
    let (_, mem_atts) = mem
        .persist_user_message_with_attachments(
            "ms",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: png_bytes.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: parity_200,
                }),
            ],
            20,
            Box::new(|_| text_message(Role::User, "mem")),
        )
        .await
        .unwrap();
    assert_eq!(
        mem_atts[0].sha256,
        "b4f508e7a145f966a4fa1772bb3ecfff7b3596e710ecf47c3e04b8e44ffbcc69"
    );
    assert_eq!(
        mem_atts[1].sha256,
        "efb3560af58569e313869270a19009627abbeb5faea8f770fab52f9f2f8a4324"
    );
    assert!(matches!(
        mem.load_attachment_blob(&mem_atts[0].sha256).await.unwrap(),
        Some(agent_core::AttachmentBlob { media_type, bytes })
            if media_type == "image/png" && bytes == png_bytes
    ));
}

#[tokio::test]
async fn schema_v13_rolls_back_newly_written_blobs_without_deleting_shared_blobs() {
    use agent_core::{AttachmentCleanupReport, NewAttachment, UserAttachmentInput};

    let shared_bytes = test_png_bytes(16, 12, 1);
    let fresh_bytes = test_png_bytes(24, 18, 9);

    // 1. 文件库：写完磁盘原件后在写入 messages 时触发主键冲突，验证仅回滚新建原件且保留已存在共享原件
    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    for sid in ["s1", "s2"] {
        storage
            .create_session(make_session(sid, sid, None, 1_000, 1_000))
            .await
            .unwrap();
    }
    let (_, shared_atts) = storage
        .persist_user_message_with_attachments(
            "s2",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: shared_bytes.clone(),
            })],
            1_100,
            Box::new(|_| text_message(Role::User, "seed shared")),
        )
        .await
        .unwrap();

    // 预置 seq=0 且 id="s1:msg:1"，使下一次 seq=1 的 persist_user_message_with_attachments 落盘后在写 messages 时冲突
    storage
        .append_messages(
            "s1",
            &[StoredMessage {
                id: "s1:msg:1".into(),
                session_id: "s1".into(),
                seq: 0,
                message: text_message(Role::User, "occupied"),
                created_at_ms: 1_200,
            }],
        )
        .await
        .unwrap();

    let err = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: shared_bytes.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: fresh_bytes.clone(),
                }),
            ],
            1_300,
            Box::new(|_| text_message(Role::User, "will conflict")),
        )
        .await
        .expect_err("消息主键冲突必须回滚");
    assert!(matches!(err, CoreError::Storage { .. }));
    assert_eq!(storage.load_messages("s1").await.unwrap().len(), 1);
    let raw = Connection::open(&db_path).unwrap();
    let s1_links: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE session_id = 's1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(s1_links, 0);

    let att_dir = dir.path().join("attachments");
    let entries: Vec<String> = std::fs::read_dir(&att_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        entries,
        vec![format!("{}.png", shared_atts[0].sha256)],
        "回滚必须删除新建文件与临时文件，并完好保留 s2 共享文件"
    );
    assert!(
        storage
            .load_attachment_blob(&shared_atts[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    // 2. open_in_memory()：同源回滚不得残留内存孤儿且保留 s2 共享映射
    let mem = SqliteStorage::open_in_memory().expect("打开内存库失败");
    for sid in ["s1", "s2"] {
        mem.create_session(make_session(sid, sid, None, 10, 10))
            .await
            .unwrap();
    }
    let (_, mem_shared) = mem
        .persist_user_message_with_attachments(
            "s2",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: shared_bytes.clone(),
            })],
            20,
            Box::new(|_| text_message(Role::User, "seed")),
        )
        .await
        .unwrap();
    mem.append_messages(
        "s1",
        &[StoredMessage {
            id: "s1:msg:1".into(),
            session_id: "s1".into(),
            seq: 0,
            message: text_message(Role::User, "occupied"),
            created_at_ms: 25,
        }],
    )
    .await
    .unwrap();
    assert!(matches!(
        mem.persist_user_message_with_attachments(
            "s1",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: shared_bytes,
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: fresh_bytes,
                }),
            ],
            30,
            Box::new(|_| text_message(Role::User, "conflict")),
        )
        .await,
        Err(CoreError::Storage { .. })
    ));
    assert_eq!(
        mem.cleanup_attachments(10_000_000, &[]).await.unwrap(),
        AttachmentCleanupReport::default(),
        "内存映射回滚后不应残留孤儿键"
    );
    assert!(
        mem.load_attachment_blob(&mem_shared[0].sha256)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn schema_v13_delete_and_rewind_reclaim_unreferenced_blobs() {
    use agent_core::{NewAttachment, UserAttachmentInput};

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    let att_dir = dir.path().join("attachments");

    let b_shared = test_png_bytes(10, 10, 1);
    let b_s1_turn1 = test_png_bytes(10, 10, 2);
    let b_s2_only = test_png_bytes(10, 10, 3);
    for sid in ["s1", "s2"] {
        storage
            .create_session(make_session(sid, sid, None, 1_000, 1_000))
            .await
            .unwrap();
    }

    let (_, a_s1_t0) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: b_shared.clone(),
            })],
            1_000,
            Box::new(|_| text_message(Role::User, "t0")),
        )
        .await
        .unwrap();
    let (_, a_s1_t1) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: b_s1_turn1.clone(),
            })],
            1_100,
            Box::new(|_| text_message(Role::User, "t1")),
        )
        .await
        .unwrap();

    let (_, a_s2) = storage
        .persist_user_message_with_attachments(
            "s2",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_shared,
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_s2_only,
                }),
            ],
            1_200,
            Box::new(|_| text_message(Role::User, "s2")),
        )
        .await
        .unwrap();

    // 闭环 ①：rewind_session_to 删除 s1 Turn 1，立即删子行并回收独享原件与磁盘文件
    storage.rewind_session_to("s1", 1, 1).await.unwrap();
    assert!(!att_dir.join(format!("{}.png", a_s1_t1[0].sha256)).exists());
    assert_eq!(
        storage
            .load_attachment_blob(&a_s1_t1[0].sha256)
            .await
            .unwrap(),
        None
    );
    let (_, a_s1_t1_new) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: b_s1_turn1,
            })],
            1_300,
            Box::new(|_| text_message(Role::User, "t1-new")),
        )
        .await
        .unwrap();
    assert_eq!(a_s1_t1_new[0].sha256, a_s1_t1[0].sha256);
    assert!(
        att_dir
            .join(format!("{}.png", a_s1_t1_new[0].sha256))
            .exists()
    );

    // delete_session("s2") 回收独享 b_s2_only，保留 s1 仍活跃引用的 b_shared；再删 s1 后彻底回收 b_shared
    assert!(storage.delete_session("s2").await.unwrap());
    assert!(!att_dir.join(format!("{}.png", a_s2[1].sha256)).exists());
    assert_eq!(
        storage.load_attachment_blob(&a_s2[1].sha256).await.unwrap(),
        None
    );
    assert!(att_dir.join(format!("{}.png", a_s1_t0[0].sha256)).exists());
    assert!(
        storage
            .load_attachment_blob(&a_s1_t0[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    assert!(storage.delete_session("s1").await.unwrap());
    assert!(!att_dir.join(format!("{}.png", a_s1_t0[0].sha256)).exists());
    assert!(
        !att_dir
            .join(format!("{}.png", a_s1_t1_new[0].sha256))
            .exists()
    );
    assert_eq!(
        storage
            .load_attachment_blob(&a_s1_t0[0].sha256)
            .await
            .unwrap(),
        None
    );
}

async fn seed_v13_user_png(
    storage: &SqliteStorage,
    session_id: &str,
    pixel: u8,
    ts: i64,
) -> agent_core::SessionAttachmentRecord {
    use agent_core::{NewAttachment, UserAttachmentInput};

    let (_, recs) = storage
        .persist_user_message_with_attachments(
            session_id,
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(10, 10, pixel),
            })],
            ts,
            Box::new(|recs| {
                let rec = &recs[0];
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::ImageRef {
                        sha256: rec.sha256.clone(),
                        media_type: rec.media_type.clone(),
                        byte_size: rec.byte_size,
                        width: rec.width,
                        height: rec.height,
                    }],
                }
            }),
        )
        .await
        .expect("写入测试用户附件失败");
    recs.into_iter().next().expect("应返回一条用户附件记录")
}

async fn seed_v13_tool_png(
    storage: &SqliteStorage,
    session_id: &str,
    message_seq: u64,
    pixel: u8,
    ts: i64,
) -> agent_core::SessionAttachmentRecord {
    storage
        .persist_tool_attachment(
            session_id,
            message_seq,
            agent_core::NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(10, 10, pixel),
            },
            ts,
        )
        .await
        .expect("写入测试工具附件失败")
}

#[tokio::test]
async fn schema_v13_lru_evicts_by_session_updated_at_skips_running_and_sweeps_orphans() {
    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    let att_dir = dir.path().join("attachments");

    for (sid, ts) in [
        ("s-old", 100_000),
        ("s-mid", 200_000),
        ("s-new", 900_000),
        ("s-run", 50_000),
    ] {
        storage
            .create_session(make_session(sid, sid, None, ts, ts))
            .await
            .unwrap();
    }

    let a_old_user = seed_v13_user_png(&storage, "s-old", 10, 100_000).await;
    let a_old_tool = seed_v13_tool_png(&storage, "s-old", 1, 11, 100_000).await;
    let a_mid = seed_v13_user_png(&storage, "s-mid", 12, 200_000).await;
    let a_new = seed_v13_user_png(&storage, "s-new", 13, 900_000).await;
    let a_run = seed_v13_user_png(&storage, "s-run", 14, 50_000).await;

    // 写入孤儿与 .tmp 文件（应由第 2 层启动孤儿清扫删除）
    std::fs::write(att_dir.join("deadbeef.png"), b"orphan").unwrap();
    std::fs::write(att_dir.join("partial.png.tmp"), b"tmp").unwrap();

    let running = vec!["s-run".to_owned()];
    let single_size = a_old_user.byte_size;

    // 配额 3 张：跳过最旧但运行中的 s-run，按 sessions.updated_at_ms ASC 淘汰 s-old 的两张，并清扫孤儿与 .tmp
    let r1 = storage
        .cleanup_attachments(single_size * 3, &running)
        .await
        .unwrap();
    assert_eq!(
        (
            r1.deleted_attachments,
            r1.deleted_blobs,
            r1.deleted_orphan_files
        ),
        (2, 2, 2)
    );
    assert!(!att_dir.join("deadbeef.png").exists());
    assert!(!att_dir.join("partial.png.tmp").exists());
    assert!(!att_dir.join(format!("{}.png", a_old_user.sha256)).exists());
    assert!(!att_dir.join(format!("{}.png", a_old_tool.sha256)).exists());
    assert_eq!(
        storage
            .load_attachment_blob(&a_old_user.sha256)
            .await
            .unwrap(),
        None
    );
    assert!(att_dir.join(format!("{}.png", a_mid.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", a_new.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", a_run.sha256)).exists());

    // 配额 2 张：淘汰 s-mid，保留 s-new 与 s-run
    let r2 = storage
        .cleanup_attachments(single_size * 2, &running)
        .await
        .unwrap();
    assert_eq!((r2.deleted_attachments, r2.deleted_blobs), (1, 1));
    assert!(!att_dir.join(format!("{}.png", a_mid.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", a_new.sha256)).exists());

    // 配额 0：淘汰 s-new，s-run 仍因在运行中而被跳过保护
    let r3 = storage.cleanup_attachments(0, &running).await.unwrap();
    assert_eq!((r3.deleted_attachments, r3.deleted_blobs), (1, 1));
    assert!(!att_dir.join(format!("{}.png", a_new.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", a_run.sha256)).exists());
    assert!(
        storage
            .load_attachment_blob(&a_run.sha256)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn schema_v13_rewind_reclaims_both_origins_and_validates_tool_attachment_errors() {
    use agent_core::NewAttachment;

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    let att_dir = dir.path().join("attachments");

    let bad_empty = storage
        .persist_tool_attachment(
            " ",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(4, 4, 1),
            },
            10,
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_empty, CoreError::InvalidInput { .. }));

    let bad_missing_sess = storage
        .persist_tool_attachment(
            "no-such-session",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(4, 4, 2),
            },
            10,
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_missing_sess, CoreError::Storage { .. }));

    storage
        .create_session(make_session("s-rw", "s-rw", None, 100_000, 100_000))
        .await
        .unwrap();
    let bad_bytes = storage
        .persist_tool_attachment(
            "s-rw",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: b"not-an-image".to_vec(),
            },
            100_005,
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_bytes, CoreError::InvalidInput { .. }));
    assert!(
        !att_dir.exists() || std::fs::read_dir(&att_dir).unwrap().count() == 0,
        "错误写入不得残留任何磁盘文件"
    );

    let u0 = seed_v13_user_png(&storage, "s-rw", 20, 100_000).await;
    let u1 = seed_v13_user_png(&storage, "s-rw", 21, 100_100).await;
    let t1 = seed_v13_tool_png(&storage, "s-rw", 1, 22, 100_200).await;
    assert!(att_dir.join(format!("{}.png", u0.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", u1.sha256)).exists());
    assert!(att_dir.join(format!("{}.png", t1.sha256)).exists());

    // 回退 s-rw 到 msg_seq=1：同步删子行并回收 u1/t1 物理文件，保留 msg_seq=0 的 u0
    storage.rewind_session_to("s-rw", 1, 1).await.unwrap();
    assert!(att_dir.join(format!("{}.png", u0.sha256)).exists());
    assert!(!att_dir.join(format!("{}.png", u1.sha256)).exists());
    assert!(!att_dir.join(format!("{}.png", t1.sha256)).exists());
    assert_eq!(
        storage.load_attachment_blob(&u1.sha256).await.unwrap(),
        None
    );
    assert_eq!(
        storage.load_attachment_blob(&t1.sha256).await.unwrap(),
        None
    );
    drop(storage);

    // 验证 user_version = 12 旧库文件被直接拒绝且原文件零改写
    let (_v12_dir, v12_path) = temp_db_path();
    {
        let raw = Connection::open(&v12_path).unwrap();
        raw.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, attachment_seq_counter INTEGER NOT NULL DEFAULT 0);
             INSERT INTO sessions (id, attachment_seq_counter) VALUES ('legacy-s1', 3);
             PRAGMA user_version = 12;",
        )
        .unwrap();
    }
    let bytes_before = std::fs::read(&v12_path).unwrap();
    let v12_err = SqliteStorage::open(&v12_path)
        .err()
        .expect("v12 旧库文件必须拒绝打开");
    assert!(matches!(v12_err, CoreError::Storage { .. }));
    assert_eq!(
        std::fs::read(&v12_path).unwrap(),
        bytes_before,
        "拒绝打开 v12 旧库后不得改写原文件字节"
    );
}

#[tokio::test]
async fn schema_v13_staged_blob_grace_protection_disk_repair_and_concurrent_reclaim() {
    use agent_core::{
        MAX_TOOL_IMAGE_BYTES, NewAttachment, STAGED_ATTACHMENT_GRACE_MS, UserAttachmentInput,
        now_unix_ms,
    };

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    let att_dir = dir.path().join("attachments");

    let now_ms = now_unix_ms();
    let expired_ms = now_ms.saturating_sub(STAGED_ATTACHMENT_GRACE_MS + 5_000);

    // 1. 拆分后的限额：stage / 用户附件允许 > 5 MiB（<= 20 MiB），工具附件严格受 5 MiB 限制
    let mut over_tool_png = test_png_bytes(20, 20, 41);
    over_tool_png.resize(MAX_TOOL_IMAGE_BYTES + 1, 7);
    storage
        .create_session(make_session("s-limit", "limit", None, 1_000, 1_000))
        .await
        .unwrap();
    let staged_big = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: over_tool_png.clone(),
            },
            now_ms,
        )
        .await
        .expect("用户预暂存应放行 5 MiB + 1 的有效图");
    let tool_err = storage
        .persist_tool_attachment(
            "s-limit",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: over_tool_png,
            },
            1_001,
        )
        .await
        .expect_err("工具读图超过 MAX_TOOL_IMAGE_BYTES 必须拒绝");
    assert!(matches!(tool_err, CoreError::InvalidInput { .. }));

    // 2. ON CONFLICT 单调更新 staged_at_ms 并自动补写磁盘缺失文件；正常 Inline 入库不写 staged_at_ms
    let blob_path = att_dir.join(format!("{}.png", staged_big.sha256));
    assert!(blob_path.is_file());
    std::fs::remove_file(&blob_path).unwrap();
    assert!(!blob_path.exists());

    storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: {
                    let mut b = test_png_bytes(20, 20, 41);
                    b.resize(MAX_TOOL_IMAGE_BYTES + 1, 7);
                    b
                },
            },
            now_ms - 10_000,
        )
        .await
        .unwrap();
    assert!(blob_path.is_file(), "缺失磁盘文件必须在命中去重时自动补写");
    let raw = Connection::open(&db_path).unwrap();
    let stored_staged_ms: Option<i64> = raw
        .query_row(
            "SELECT staged_at_ms FROM attachment_blobs WHERE sha256 = ?1",
            [&staged_big.sha256],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        stored_staged_ms,
        Some(now_ms),
        "MAX 策略不得让较早 staged_at_ms 倒退"
    );

    // 3. 普通未暂存 Inline 写入保持 staged_at_ms IS NULL，删会话立即回收；宽限期内 staged blob 在并发清理/删会话/回退下均保留
    let unstaged_png = test_png_bytes(14, 14, 42);
    let (_, unstaged_recs) = storage
        .persist_user_message_with_attachments(
            "s-limit",
            vec![
                UserAttachmentInput::BlobRef {
                    sha256: staged_big.sha256.clone(),
                },
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: unstaged_png,
                }),
            ],
            1_010,
            Box::new(|_| text_message(Role::User, "mixed")),
        )
        .await
        .unwrap();
    let unstaged_sha = unstaged_recs[1].sha256.clone();
    let unstaged_staged_col: Option<i64> = raw
        .query_row(
            "SELECT staged_at_ms FROM attachment_blobs WHERE sha256 = ?1",
            [&unstaged_sha],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unstaged_staged_col, None);

    // 删除 s-limit 同时并发预暂存另一张宽限期内图片并发 cleanup_attachments(0)
    let concurrent_png = test_png_bytes(16, 16, 43);
    let expired_png = test_png_bytes(18, 18, 44);
    let expired_rec = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: expired_png,
            },
            expired_ms,
        )
        .await
        .unwrap();

    let (stage_res, del_res) = tokio::join!(
        storage.stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: concurrent_png,
            },
            now_ms + 500,
        ),
        storage.delete_session("s-limit"),
    );
    let concurrent_rec = stage_res.unwrap();
    assert!(del_res.unwrap());

    // 未暂存的 unstaged_sha 与过宽限期的 expired_rec 已被回收；宽限期内的 staged_big 与 concurrent_rec 均受保护
    assert_eq!(
        storage.load_attachment_blob(&unstaged_sha).await.unwrap(),
        None
    );
    assert_eq!(
        storage
            .load_attachment_blob(&expired_rec.sha256)
            .await
            .unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&staged_big.sha256)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        storage
            .load_attachment_blob(&concurrent_rec.sha256)
            .await
            .unwrap()
            .is_some()
    );

    // 显式 cleanup_attachments(0) 也不得淘汰宽限期内的预暂存图
    storage.cleanup_attachments(0, &[]).await.unwrap();
    assert!(
        storage
            .load_attachment_blob(&staged_big.sha256)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        storage
            .load_attachment_blob(&concurrent_rec.sha256)
            .await
            .unwrap()
            .is_some()
    );

    // 引用不存在 BlobRef 必须被拒绝
    storage
        .create_session(make_session("s-missing", "missing", None, 2_000, 2_000))
        .await
        .unwrap();
    let missing_ref_err = storage
        .persist_user_message_with_attachments(
            "s-missing",
            vec![UserAttachmentInput::BlobRef {
                sha256: "e".repeat(64),
            }],
            2_100,
            Box::new(|_| text_message(Role::User, "missing")),
        )
        .await
        .expect_err("引用缺失 BlobRef 必须返回 InvalidInput");
    assert!(matches!(missing_ref_err, CoreError::InvalidInput { .. }));
}

#[tokio::test]
async fn schema_v13_inline_null_promoted_to_staged_survives_rewind_delete_and_active_lru() {
    use agent_core::{NewAttachment, UserAttachmentInput, now_unix_ms};

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    let att_dir = dir.path().join("attachments");
    for (sid, ts) in [
        ("s-old-a", 1_000),
        ("s-lru-staged", 2_000),
        ("s-lru-normal", 3_000),
    ] {
        storage
            .create_session(make_session(sid, sid, None, ts, ts))
            .await
            .unwrap();
    }

    // 1. 会话 A 先以 Inline 提交（staged_at_ms 为 NULL）Turn 0（h_del + u_del）与 Turn 1（h_rw + u_rw）
    let b_h_del = test_png_bytes(10, 10, 81);
    let b_u_del = test_png_bytes(10, 10, 82);
    let b_h_rw = test_png_bytes(10, 10, 83);
    let b_u_rw = test_png_bytes(10, 10, 84);
    let (_, recs_t0) = storage
        .persist_user_message_with_attachments(
            "s-old-a",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_h_del.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_u_del,
                }),
            ],
            1_010,
            Box::new(|_| text_message(Role::User, "a-t0")),
        )
        .await
        .unwrap();
    let (_, recs_t1) = storage
        .persist_user_message_with_attachments(
            "s-old-a",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_h_rw.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_u_rw,
                }),
            ],
            1_020,
            Box::new(|_| text_message(Role::User, "a-t1")),
        )
        .await
        .unwrap();
    let sha_h_del = recs_t0[0].sha256.clone();
    let sha_u_del = recs_t0[1].sha256.clone();
    let sha_h_rw = recs_t1[0].sha256.clone();
    let sha_u_rw = recs_t1[1].sha256.clone();

    let raw = Connection::open(&db_path).unwrap();
    let pre_staged: Option<i64> = raw
        .query_row(
            "SELECT staged_at_ms FROM attachment_blobs WHERE sha256 = ?1",
            [&sha_h_del],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pre_staged, None, "Inline 原图初始 staged_at_ms 必须为 NULL");

    // 2. 会话 B 草稿区选中同字节图片，对 staged_at_ms IS NULL 行触发 ON CONFLICT COALESCE 写入 now_ms
    let now_ms = now_unix_ms();
    storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: b_h_del,
            },
            now_ms,
        )
        .await
        .unwrap();
    storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: b_h_rw,
            },
            now_ms,
        )
        .await
        .unwrap();

    // 3. rewind_session_to(s-old-a, 1, 1)：未暂存 u_rw 即时回收，刚转暂存的 h_rw 在宽限期内保留
    storage.rewind_session_to("s-old-a", 1, 1).await.unwrap();
    assert_eq!(storage.load_attachment_blob(&sha_u_rw).await.unwrap(), None);
    assert!(!att_dir.join(format!("{sha_u_rw}.png")).exists());
    assert!(
        storage
            .load_attachment_blob(&sha_h_rw)
            .await
            .unwrap()
            .is_some()
    );
    assert!(att_dir.join(format!("{sha_h_rw}.png")).exists());

    // 4. delete_session(s-old-a)：未暂存 u_del 即时回收，刚转暂存的 h_del 在宽限期内保留
    assert!(storage.delete_session("s-old-a").await.unwrap());
    assert_eq!(
        storage.load_attachment_blob(&sha_u_del).await.unwrap(),
        None
    );
    assert!(!att_dir.join(format!("{sha_u_del}.png")).exists());
    assert!(
        storage
            .load_attachment_blob(&sha_h_del)
            .await
            .unwrap()
            .is_some()
    );
    assert!(att_dir.join(format!("{sha_h_del}.png")).exists());

    // 5. 保留非运行会话持有宽限期 staged_at_ms 附件引用行时，cleanup_attachments(0) 不得由 LRU 删掉其引用或原件，仅淘汰未暂存会话
    let staged_lru_rec = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(10, 10, 85),
            },
            now_ms,
        )
        .await
        .unwrap();
    storage
        .persist_user_message_with_attachments(
            "s-lru-staged",
            vec![UserAttachmentInput::BlobRef {
                sha256: staged_lru_rec.sha256.clone(),
            }],
            2_010,
            Box::new(|_| text_message(Role::User, "staged-lru")),
        )
        .await
        .unwrap();
    let (_, lru_normal_recs) = storage
        .persist_user_message_with_attachments(
            "s-lru-normal",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: test_png_bytes(10, 10, 86),
            })],
            3_010,
            Box::new(|_| text_message(Role::User, "normal-lru")),
        )
        .await
        .unwrap();

    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!((report.deleted_attachments, report.deleted_blobs), (1, 1));
    assert_eq!(
        storage
            .load_attachment_blob(&lru_normal_recs[0].sha256)
            .await
            .unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&staged_lru_rec.sha256)
            .await
            .unwrap()
            .is_some()
    );
    let kept_links: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE session_id = 's-lru-staged'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        kept_links, 1,
        "宽限期内活跃引用的 session_attachments 绝不得被 LRU 提前卸载"
    );
}

#[tokio::test]
async fn schema_v13_five_round_large_image_dedup_keeps_exact_single_disk_copy() {
    use agent_core::{NewAttachment, UserAttachmentInput, now_unix_ms};
    use std::time::Instant;

    let (dir, db_path) = temp_db_path();
    let storage = SqliteStorage::open(&db_path).expect("打开 v13 库失败");
    storage
        .create_session(make_session("s-disk-bench", "bench", None, 1_000, 1_000))
        .await
        .unwrap();

    let att_dir = dir.path().join("attachments");
    let mut staged_shas = Vec::with_capacity(3);
    let mut raw_total = 0u64;
    for (idx, salt) in [71u8, 72, 73].into_iter().enumerate() {
        let mut bytes = test_png_bytes(1900, 1200, salt);
        bytes.resize(1_800_000 + idx * 100_000, salt);
        raw_total += bytes.len() as u64;
        let rec = storage
            .stage_attachment_blob(
                NewAttachment {
                    media_type: "image/png".into(),
                    bytes,
                },
                now_unix_ms(),
            )
            .await
            .unwrap();
        staged_shas.push(rec.sha256);
    }

    for round in 1..=5usize {
        let t0 = Instant::now();
        let inputs = staged_shas
            .iter()
            .map(|sha256| UserAttachmentInput::BlobRef {
                sha256: sha256.clone(),
            })
            .collect();
        storage
            .persist_user_message_with_attachments(
                "s-disk-bench",
                inputs,
                now_unix_ms() + round as i64,
                Box::new(move |_| text_message(Role::User, &format!("round-{round}"))),
            )
            .await
            .unwrap();
        let round_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let (file_count, disk_bytes) =
            std::fs::read_dir(&att_dir)
                .unwrap()
                .fold((0usize, 0u64), |(cnt, sum), entry| {
                    let meta = entry.unwrap().metadata().unwrap();
                    (cnt + usize::from(meta.is_file()), sum + meta.len())
                });
        println!(
            "[T-143 SQLITE BENCH] round={round} persist_ms={round_ms:.2} disk_files={file_count} disk_bytes={disk_bytes} raw_bytes={raw_total}"
        );
        assert_eq!((file_count, disk_bytes), (3, raw_total));
    }
}

#[tokio::test]
async fn schema_v14_persists_preset_id_validates_inputs_and_rejects_v13_database() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 Schema v14 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);

    // 1. create_session 支持 preset_id 持久化并校验非法预设 ID
    storage
        .create_session(SessionRecord {
            id: "sess-preset".into(),
            title: "预设会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/repo".into()),
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: Some("code-assistant".into()),
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        })
        .await
        .expect("创建带 preset_id 会话失败");
    storage
        .create_session(make_session("sess-plain", "无预设会话", None, 1_500, 1_500))
        .await
        .expect("创建无预设会话失败");

    for bad in ["", "   ", "\t", "bad\0id", "a\nb", "a\rb", "a\x1fb"] {
        assert!(
            matches!(
                storage
                    .create_session(SessionRecord {
                        id: "sess-invalid".into(),
                        title: "非法".into(),
                        model: None,
                        workspace_root: None,
                        approval_mode: ApprovalMode::AutoEdit,
                        preset_id: Some(bad.into()),
                        created_at_ms: 1,
                        updated_at_ms: 1,
                    })
                    .await,
                Err(CoreError::InvalidInput { .. })
            ),
            "create_session 非法 preset_id 必须拒绝：{bad:?}"
        );
        assert!(
            matches!(
                storage
                    .update_session_preset("sess-preset", Some(bad))
                    .await,
                Err(CoreError::InvalidInput { .. })
            ),
            "update_session_preset 非法 preset_id 必须拒绝：{bad:?}"
        );
    }
    assert!(matches!(
        storage
            .update_session_preset("   ", Some("code-assistant"))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    // 2. 不存在会话返回 Ok(None)
    assert_eq!(
        storage
            .update_session_preset("missing-sess", Some("code-assistant"))
            .await
            .expect("缺失会话不得报存储错"),
        None
    );

    // 3. 更新与清空 preset_id 保持 updated_at_ms 不变，rewind 也完整保留 preset_id
    let switched = storage
        .update_session_preset("sess-preset", Some("writer"))
        .await
        .expect("切换预设失败")
        .expect("会话应存在");
    assert_eq!(switched.preset_id.as_deref(), Some("writer"));
    assert_eq!(
        switched.updated_at_ms, 2_000,
        "更新预设不得修改 updated_at_ms"
    );

    let rewound = storage
        .rewind_session_to("sess-preset", 0, 0)
        .await
        .expect("回退会话应成功");
    assert_eq!(rewound.preset_id.as_deref(), Some("writer"));

    let cleared = storage
        .update_session_preset("sess-preset", None)
        .await
        .expect("清空预设失败")
        .expect("会话应存在");
    assert_eq!(cleared.preset_id, None);
    assert_eq!(
        cleared.updated_at_ms, 1_000,
        "清空预设不得修改回退后的 updated_at_ms"
    );

    let restored = storage
        .update_session_preset("sess-plain", Some("code-assistant"))
        .await
        .expect("设置预设失败")
        .expect("会话应存在");
    assert_eq!(restored.preset_id.as_deref(), Some("code-assistant"));
    assert_eq!(restored.updated_at_ms, 1_500);
    drop(storage);

    // 4. 关闭重开后持久化值保持一致
    let reopened = SqliteStorage::open(&path).expect("重开 Schema v14 库失败");
    assert_eq!(
        reopened
            .get_session("sess-preset")
            .await
            .unwrap()
            .unwrap()
            .preset_id,
        None
    );
    assert_eq!(
        reopened
            .get_session("sess-plain")
            .await
            .unwrap()
            .unwrap()
            .preset_id
            .as_deref(),
        Some("code-assistant")
    );
    let listed = reopened.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "sess-plain");
    assert_eq!(listed[0].preset_id.as_deref(), Some("code-assistant"));
    assert_eq!(listed[1].id, "sess-preset");
    assert_eq!(listed[1].preset_id, None);

    // 5. user_version = 13 旧库文件必须被拒绝且原文件零改写
    let (_v13_dir, v13_path) = temp_db_path();
    {
        let raw = Connection::open(&v13_path).unwrap();
        raw.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL);
             INSERT INTO sessions (id, title) VALUES ('legacy-v13', 'old');
             PRAGMA user_version = 13;",
        )
        .unwrap();
    }
    let bytes_before = std::fs::read(&v13_path).unwrap();
    let v13_err = SqliteStorage::open(&v13_path)
        .err()
        .expect("v13 旧库文件必须拒绝打开");
    assert!(matches!(v13_err, CoreError::Storage { .. }));
    assert_eq!(
        std::fs::read(&v13_path).unwrap(),
        bytes_before,
        "拒绝打开 v13 旧库后不得改写原文件字节"
    );
}

#[tokio::test]
async fn schema_v15_roundtrips_trace_attempts_redacts_errors_and_rejects_v14() {
    let (_dir, path) = temp_db_path();
    let storage = SqliteStorage::open(&path).expect("打开 v15 库失败");
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);

    storage
        .create_session(make_session("sess-v15", "v15 尝试轨迹", None, 1_000, 1_000))
        .await
        .expect("创建会话失败");

    // 1. 越界 attempt.duration_ms / first_token_ms 拒绝写入
    let mut bad_dur = plain_trace("run-v15-bad:step:0", "sess-v15", 0, 1_100);
    bad_dur.attempts = vec![TraceAttemptRecord {
        attempt_index: 0,
        model: "gpt-5".into(),
        status: TraceAttemptStatus::Failed,
        duration_ms: u64::MAX,
        first_token_ms: None,
        had_partial_output: false,
        error_code: Some("stream_idle_timeout".into()),
        error_message: Some("timeout".into()),
        created_at_ms: 1_100,
    }];
    assert!(matches!(
        storage.append_traces("sess-v15", &[bad_dur]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    let mut bad_ttfb = plain_trace("run-v15-bad2:step:0", "sess-v15", 0, 1_100);
    bad_ttfb.attempts = vec![TraceAttemptRecord {
        attempt_index: 0,
        model: "gpt-5".into(),
        status: TraceAttemptStatus::Failed,
        duration_ms: 100,
        first_token_ms: Some((i64::MAX as u64) + 1),
        had_partial_output: true,
        error_code: Some("stream_disconnected".into()),
        error_message: Some("drop".into()),
        created_at_ms: 1_100,
    }];
    assert!(matches!(
        storage.append_traces("sess-v15", &[bad_ttfb]).await,
        Err(CoreError::InvalidInput { .. })
    ));

    // 2. 写入含中途残字失败尝试 + 最终成功尝试的 Trace，验证落库脱敏与重开无损往返
    let mut trace = plain_trace("run-v15-ok:step:0", "sess-v15", 0, 1_200);
    trace.run_id = "run-v15-ok".into();
    trace.attempts = vec![
        TraceAttemptRecord {
            attempt_index: 0,
            model: "claude-sonnet-4-5".into(),
            status: TraceAttemptStatus::Failed,
            duration_ms: 1_520,
            first_token_ms: Some(120),
            had_partial_output: true,
            error_code: Some("stream_disconnected".into()),
            error_message: Some(
                "连接中断 Authorization: Bearer sk-ant-api03-V15SECRETTOKEN999".into(),
            ),
            created_at_ms: 1_150,
        },
        TraceAttemptRecord {
            attempt_index: 1,
            model: "claude-sonnet-4-5".into(),
            status: TraceAttemptStatus::Completed,
            duration_ms: 480,
            first_token_ms: Some(95),
            had_partial_output: false,
            error_code: None,
            error_message: None,
            created_at_ms: 1_200,
        },
    ];
    storage
        .append_traces("sess-v15", &[trace])
        .await
        .expect("写入 v15 Trace 失败");
    drop(storage);

    // 原生 SQL 直查确认 attempts_json 中绝不含明文秘钥
    {
        let raw = Connection::open(&path).expect("打开原生连接失败");
        let raw_json: String = raw
            .query_row(
                "SELECT attempts_json FROM traces WHERE id = 'run-v15-ok:step:0'",
                [],
                |r| r.get(0),
            )
            .expect("读取 attempts_json 失败");
        assert!(!raw_json.contains("V15SECRETTOKEN999"));
        assert!(raw_json.contains("[REDACTED]"));
    }

    let reopened = SqliteStorage::open(&path).expect("重开 v15 库失败");
    let loaded = reopened
        .load_traces("sess-v15")
        .await
        .expect("加载 v15 Trace 失败");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].attempts.len(), 2);
    let first = &loaded[0].attempts[0];
    assert_eq!(first.attempt_index, 0);
    assert_eq!(first.model, "claude-sonnet-4-5");
    assert_eq!(first.status, TraceAttemptStatus::Failed);
    assert_eq!(first.duration_ms, 1_520);
    assert_eq!(first.first_token_ms, Some(120));
    assert!(first.had_partial_output);
    assert_eq!(first.error_code.as_deref(), Some("stream_disconnected"));
    assert!(
        !first
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("V15SECRETTOKEN999")
    );
    assert!(
        first
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("[REDACTED]")
    );
    assert_eq!(first.created_at_ms, 1_150);

    let second = &loaded[0].attempts[1];
    assert_eq!(second.attempt_index, 1);
    assert_eq!(second.model, "claude-sonnet-4-5");
    assert_eq!(second.status, TraceAttemptStatus::Completed);
    assert_eq!(second.duration_ms, 480);
    assert_eq!(second.first_token_ms, Some(95));
    assert!(!second.had_partial_output);
    assert_eq!(second.error_code, None);
    assert_eq!(second.error_message, None);
    assert_eq!(second.created_at_ms, 1_200);

    // 3. user_version = 14 旧库文件必须被拒绝且原文件零改写
    let (_v14_dir, v14_path) = temp_db_path();
    {
        let raw = Connection::open(&v14_path).unwrap();
        raw.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL);
             INSERT INTO sessions (id, title) VALUES ('legacy-v14', 'old');
             PRAGMA user_version = 14;",
        )
        .unwrap();
    }
    let bytes_before = std::fs::read(&v14_path).unwrap();
    let v14_err = SqliteStorage::open(&v14_path)
        .err()
        .expect("v14 旧库文件必须拒绝打开");
    assert!(matches!(v14_err, CoreError::Storage { .. }));
    assert_eq!(
        std::fs::read(&v14_path).unwrap(),
        bytes_before,
        "拒绝打开 v14 旧库后不得改写原文件字节"
    );
}
