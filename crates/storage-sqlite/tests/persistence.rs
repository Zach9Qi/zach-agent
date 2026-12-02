//! 文件库重开恢复、Schema 版本、事务回滚、入参校验与跨句柄并发读写。
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_core::{Storage, TokenUsage};
use common::{
    assert_invalid_input, assert_storage_err, raw_conn, rich_messages, session, temp_db,
    text_message, trace,
};
use storage_sqlite::{CURRENT_SCHEMA_VERSION, SqliteStorage};

#[tokio::test(flavor = "multi_thread")]
async fn reopen_restores_sessions_messages_traces_and_updated_at() {
    let db = temp_db();
    let messages_a = rich_messages("sess_a", 0, 2_000);
    let traces_a = vec![
        trace("sess_a", "tr_a_1", 1, 2_600),
        trace("sess_a", "tr_a_0", 0, 2_500),
    ];
    {
        let storage = SqliteStorage::open(&db.path).unwrap();
        storage
            .create_session(session("sess_a", 1_000, 1_000))
            .await
            .unwrap();
        storage
            .create_session(session("sess_b", 1_100, 1_100))
            .await
            .unwrap();
        storage
            .append_messages("sess_a", &messages_a)
            .await
            .unwrap();
        storage.append_traces("sess_a", &traces_a).await.unwrap();
        storage
            .append_messages("sess_b", &[text_message("sess_b", 0, "hello", 1_500)])
            .await
            .unwrap();
    }

    let storage = SqliteStorage::open(&db.path).unwrap();
    let sessions = storage.list_sessions().await.unwrap();
    let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["sess_a", "sess_b"], "按 updated_at_ms 降序");
    assert_eq!(
        sessions[0].updated_at_ms, 2_600,
        "Trace 批的最新时间戳推进 updated_at_ms"
    );
    assert_eq!(sessions[1].updated_at_ms, 1_500);

    let got = storage.get_session("sess_a").await.unwrap().unwrap();
    assert_eq!(got.title, "会话 sess_a");
    assert_eq!(got.model.as_deref(), Some("claude-test"));
    assert_eq!(got.created_at_ms, 1_000);
    assert!(storage.get_session("sess_missing").await.unwrap().is_none());

    assert_eq!(storage.load_messages("sess_a").await.unwrap(), messages_a);
    let loaded_traces = storage.load_traces("sess_a").await.unwrap();
    assert_eq!(
        loaded_traces,
        vec![traces_a[1].clone(), traces_a[0].clone()],
        "step_index 升序"
    );
    assert!(
        storage
            .load_messages("sess_missing")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        storage
            .load_traces("sess_missing")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn append_never_moves_updated_at_backwards() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage
        .create_session(session("s", 1_000, 5_000))
        .await
        .unwrap();
    storage
        .append_messages("s", &[text_message("s", 0, "old", 3_000)])
        .await
        .unwrap();
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        5_000
    );
    storage
        .append_messages(
            "s",
            &[
                text_message("s", 1, "a", 7_000),
                text_message("s", 2, "b", 6_000),
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        7_000,
        "取批内最大 created_at_ms"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn list_sessions_breaks_ties_by_created_desc_then_id_asc() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    for record in [
        session("c", 100, 900),
        session("b", 200, 900),
        session("a", 200, 900),
        session("z", 50, 1_000),
    ] {
        storage.create_session(record).await.unwrap();
    }
    let ids: Vec<String> = storage
        .list_sessions()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["z", "a", "b", "c"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_future_schema_version_without_touching_data() {
    let db = temp_db();
    {
        let storage = SqliteStorage::open(&db.path).unwrap();
        storage.create_session(session("keep", 1, 1)).await.unwrap();
    }
    raw_conn(&db.path)
        .pragma_update(None, "user_version", 99)
        .unwrap();

    assert_storage_err(SqliteStorage::open(&db.path));

    let conn = raw_conn(&db.path);
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99, "拒绝打开时不得改写版本号");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sessions WHERE id = 'keep'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1, "既有数据保持不变");
}

#[tokio::test(flavor = "multi_thread")]
async fn reopen_is_idempotent_and_enables_wal_and_foreign_keys() {
    let db = temp_db();
    {
        let storage = SqliteStorage::open(&db.path).unwrap();
        storage.create_session(session("s", 1, 1)).await.unwrap();
        storage
            .append_messages("s", &[text_message("s", 0, "first", 10)])
            .await
            .unwrap();
    }
    for _ in 0..2 {
        let storage = SqliteStorage::open(&db.path).unwrap();
        assert_eq!(
            storage.load_messages("s").await.unwrap().len(),
            1,
            "重复迁移不清空数据"
        );
        // 外键在本连接上生效：向不存在的会话追加必须失败。
        assert_storage_err(
            storage
                .append_messages("ghost", &[text_message("ghost", 0, "x", 1)])
                .await,
        );
    }

    let conn = raw_conn(&db.path);
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        mode.to_ascii_lowercase(),
        "wal",
        "WAL 为持久化属性，重开后仍生效"
    );
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(tables, ["messages", "sessions", "traces"]);
    let indexes: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        indexes,
        [
            "idx_messages_session_seq",
            "idx_sessions_updated",
            "idx_traces_session_step"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_negative_schema_version() {
    let db = temp_db();
    drop(SqliteStorage::open(&db.path).unwrap());
    raw_conn(&db.path)
        .pragma_update(None, "user_version", -1)
        .unwrap();
    assert_storage_err(SqliteStorage::open(&db.path));
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_message_batch_rolls_back_entirely() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();
    storage
        .append_messages("s", &[text_message("s", 0, "existing", 10)])
        .await
        .unwrap();

    // 第 1 条合法，第 2 条与既有 seq=0 冲突：整批回滚。
    let mut conflicting = text_message("s", 0, "dup", 99);
    conflicting.id = "s:msg:dup".to_owned();
    assert_storage_err(
        storage
            .append_messages("s", &[text_message("s", 1, "new", 99), conflicting])
            .await,
    );
    // 批内主键重复同样整批回滚。
    assert_storage_err(
        storage
            .append_messages(
                "s",
                &[text_message("s", 5, "a", 99), {
                    let mut m = text_message("s", 6, "b", 99);
                    m.id = "s:msg:5".to_owned();
                    m
                }],
            )
            .await,
    );

    let loaded = storage.load_messages("s").await.unwrap();
    assert_eq!(loaded.len(), 1, "第 1 条也不得残留");
    assert_eq!(loaded[0].seq, 0);
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        10,
        "回滚后 updated_at_ms 不变"
    );

    // 会话不存在：外键失败。
    assert_storage_err(
        storage
            .append_messages("ghost", &[text_message("ghost", 0, "x", 1)])
            .await,
    );
    assert!(storage.load_messages("ghost").await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_trace_batch_rolls_back_entirely() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();
    storage
        .append_traces("s", &[trace("s", "tr_0", 0, 10)])
        .await
        .unwrap();

    assert_storage_err(
        storage
            .append_traces("s", &[trace("s", "tr_1", 1, 99), trace("s", "tr_0", 2, 99)])
            .await,
    );
    assert_storage_err(
        storage
            .append_traces("ghost", &[trace("ghost", "tr_g", 0, 1)])
            .await,
    );

    let loaded = storage.load_traces("s").await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, "tr_0");
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        10
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_input_is_rejected_before_touching_the_database() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();

    assert_invalid_input(storage.create_session(session("  ", 1, 1)).await);
    assert_invalid_input(
        storage
            .append_messages(" \t", &[text_message(" \t", 0, "x", 1)])
            .await,
    );
    assert_invalid_input(storage.append_traces("", &[]).await);
    assert_invalid_input(storage.load_messages("").await);
    assert_invalid_input(storage.load_traces(" ").await);
    assert_invalid_input(storage.get_session("").await);

    // 批内 session_id 不一致：即便前一条合法也整体拒绝。
    assert_invalid_input(
        storage
            .append_messages(
                "s",
                &[
                    text_message("s", 0, "ok", 1),
                    text_message("other", 1, "x", 1),
                ],
            )
            .await,
    );
    assert_invalid_input(
        storage
            .append_traces("s", &[trace("other", "tr", 0, 1)])
            .await,
    );

    // u64 超出 i64::MAX。
    assert_invalid_input(
        storage
            .append_messages("s", &[text_message("s", u64::MAX, "x", 1)])
            .await,
    );
    let mut long = trace("s", "tr_long", 0, 1);
    long.duration_ms = u64::try_from(i64::MAX).unwrap() + 1;
    assert_invalid_input(storage.append_traces("s", &[long]).await);
    let mut tokens = trace("s", "tr_tok", 0, 1);
    tokens.usage = TokenUsage {
        input_tokens: 1,
        output_tokens: 1,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        reasoning_tokens: None,
        total_tokens: Some(u64::MAX),
    };
    assert_invalid_input(storage.append_traces("s", &[tokens]).await);

    assert!(storage.load_messages("s").await.unwrap().is_empty());
    assert!(storage.load_traces("s").await.unwrap().is_empty());

    // 边界值 i64::MAX 本身合法。
    let max_seq = u64::try_from(i64::MAX).unwrap();
    storage
        .append_messages("s", &[text_message("s", max_seq, "edge", 1)])
        .await
        .unwrap();
    assert_eq!(storage.load_messages("s").await.unwrap()[0].seq, max_seq);

    // 空批是无操作。
    storage.append_messages("s", &[]).await.unwrap();
    storage.append_traces("s", &[]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_session_id_is_a_storage_error() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();
    assert_storage_err(storage.create_session(session("s", 2, 2)).await);
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .created_at_ms,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_writers_and_readers_across_handles_stay_consistent() {
    const SESSIONS: u64 = 6;
    const BATCHES: u64 = 10;
    const PER_BATCH: u64 = 3;

    let db = temp_db();
    let writer = Arc::new(SqliteStorage::open(&db.path).unwrap());
    // 第二个独立连接模拟另一个进程/窗口，同时读写同一文件。
    let other = Arc::new(SqliteStorage::open(&db.path).unwrap());
    for i in 0..SESSIONS {
        writer
            .create_session(session(&format!("s{i}"), 1, 1))
            .await
            .unwrap();
    }

    let mut tasks = Vec::new();
    for i in 0..SESSIONS {
        let handle = if i % 2 == 0 {
            Arc::clone(&writer)
        } else {
            Arc::clone(&other)
        };
        tasks.push(tokio::spawn(async move {
            let sid = format!("s{i}");
            for b in 0..BATCHES {
                let batch: Vec<_> = (0..PER_BATCH)
                    .map(|k| {
                        let seq = b * PER_BATCH + k;
                        text_message(&sid, seq, "m", i64::try_from(seq).unwrap() + 10)
                    })
                    .collect();
                handle.append_messages(&sid, &batch).await.unwrap();
                let tr = trace(
                    &sid,
                    &format!("{sid}:tr:{b}"),
                    u32::try_from(b).unwrap(),
                    10,
                );
                handle.append_traces(&sid, &[tr]).await.unwrap();
            }
        }));
    }
    for i in 0..SESSIONS {
        let handle = if i % 2 == 0 {
            Arc::clone(&other)
        } else {
            Arc::clone(&writer)
        };
        tasks.push(tokio::spawn(async move {
            let sid = format!("s{i}");
            for _ in 0..BATCHES {
                let loaded = handle.load_messages(&sid).await.unwrap();
                // 读者只能看到整批：条数必为批大小的整数倍且 seq 连续。
                assert_eq!(loaded.len() as u64 % PER_BATCH, 0);
                for (idx, m) in loaded.iter().enumerate() {
                    assert_eq!(m.seq, idx as u64);
                }
                handle.list_sessions().await.unwrap();
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }

    for i in 0..SESSIONS {
        let sid = format!("s{i}");
        let loaded = writer.load_messages(&sid).await.unwrap();
        assert_eq!(loaded.len() as u64, BATCHES * PER_BATCH);
        assert_eq!(other.load_traces(&sid).await.unwrap().len() as u64, BATCHES);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn append_dropped_while_waiting_for_lock_is_rolled_back() {
    let db = temp_db();
    let storage = SqliteStorage::open(&db.path).unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();

    // 另一个连接占住写锁，本连接的 BEGIN IMMEDIATE 在 busy_timeout 内等待。
    let blocker = raw_conn(&db.path);
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let dropped = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        storage.append_messages("s", &[text_message("s", 0, "orphan", 50)]),
    )
    .await;
    assert!(dropped.is_err(), "持锁期间写入应仍在等待");
    blocker.execute_batch("ROLLBACK").unwrap();

    // 同一实例的下一次操作要等后台任务释放互斥锁，此时它已拿到写锁并因调用方放弃而回滚。
    assert!(
        storage.load_messages("s").await.unwrap().is_empty(),
        "被放弃的批次不得落盘"
    );
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        1
    );
    storage
        .append_messages("s", &[text_message("s", 0, "retry", 60)])
        .await
        .unwrap();
    assert_eq!(
        storage.load_messages("s").await.unwrap().len(),
        1,
        "重试不与孤儿批 seq 冲突"
    );
}

#[test]
fn concurrent_first_open_of_a_new_file_migrates_exactly_once() {
    const OPENERS: usize = 8;
    let db = temp_db();
    let barrier = Arc::new(std::sync::Barrier::new(OPENERS));
    let handles: Vec<_> = (0..OPENERS)
        .map(|_| {
            let path = db.path.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                SqliteStorage::open(&path).map(drop)
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap().unwrap();
    }

    let conn = raw_conn(&db.path);
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 3);
}

#[test]
fn rejected_future_version_keeps_rollback_journal_mode() {
    let db = temp_db();
    {
        let conn = raw_conn(&db.path);
        conn.execute_batch("CREATE TABLE future_only (x INTEGER); PRAGMA user_version = 99;")
            .unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "delete");
    }
    assert_storage_err(SqliteStorage::open(&db.path));

    let wal = db.path.with_extension("db-wal");
    assert!(!wal.exists(), "拒绝打开时不得生成 WAL 文件");
    let conn = raw_conn(&db.path);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        mode.to_ascii_lowercase(),
        "delete",
        "拒绝打开时不得改日志模式"
    );
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1, "不得建 v1 表");
}

#[tokio::test(flavor = "multi_thread")]
async fn trace_append_dropped_while_waiting_for_lock_is_rolled_back() {
    let db = temp_db();
    let storage = SqliteStorage::open(&db.path).unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();

    let blocker = raw_conn(&db.path);
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let dropped = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        storage.append_traces("s", &[trace("s", "tr_orphan", 0, 50)]),
    )
    .await;
    assert!(dropped.is_err(), "持锁期间写入应仍在等待");
    blocker.execute_batch("ROLLBACK").unwrap();

    assert!(
        storage.load_traces("s").await.unwrap().is_empty(),
        "被放弃的 Trace 批次不得落盘"
    );
    assert_eq!(
        storage
            .get_session("s")
            .await
            .unwrap()
            .unwrap()
            .updated_at_ms,
        1
    );
    storage
        .append_traces("s", &[trace("s", "tr_orphan", 0, 60)])
        .await
        .unwrap();
    assert_eq!(
        storage.load_traces("s").await.unwrap().len(),
        1,
        "重试不与孤儿批主键冲突"
    );
}
