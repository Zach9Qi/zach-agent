#![cfg(test)]
//! `agent-runtime` 默认内存存储独占编排测试：`ChatRuntime` 在 `InMemoryStorage` 下对 `turn_outcomes` 的回退截断与 `rename_session` 参数校验。
//!
//! 纯持久化契约（消息/Trace 原子性、压缩、计费聚合、附件与 LRU）由 `crates/storage-sqlite` 单一归属覆盖。

use std::sync::Arc;

use agent_core::{
    ContentBlock, Message, Role, RunOutcome, SessionRecord, StoredMessage, TurnOutcomeRecord,
};

use crate::IpcErrorCode;
use crate::dto::{RenameSessionInput, RewindSessionInput, RunFinishedOutcomeDto, SessionIdInput};

use super::{MapCredentials, TempTestDir, build_test_runtime};

#[tokio::test]
async fn in_memory_runtime_rewind_truncates_turn_outcomes_and_rename_enforces_validation() {
    let dir = TempTestDir::new("mem-runtime");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let storage = runtime.sessions.storage();

    storage
        .create_session(SessionRecord {
            id: "s-mem".into(),
            title: "初始标题".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .unwrap();

    // rename_session 参数校验：空白、控制字符、超 120 标量值与缺失会话均返回 INVALID_INPUT；合法重命名 trim 且不改 updatedAtMs。
    for bad_title in ["", "   \t ", "行1\n行2", "空\0字符", &"字".repeat(121)] {
        let err = runtime
            .rename_session(RenameSessionInput {
                session_id: "s-mem".into(),
                title: bad_title.to_owned(),
            })
            .await
            .expect_err("非法标题必须被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    let exact_120 = "测".repeat(120);
    let renamed = runtime
        .rename_session(RenameSessionInput {
            session_id: "s-mem".into(),
            title: format!("  {exact_120}  "),
        })
        .await
        .unwrap();
    assert_eq!(renamed.title, exact_120);
    assert_eq!(renamed.updated_at_ms, 1_000);

    let msg = |id: &str, seq: u64, role: Role, text: &str, ts: i64| StoredMessage {
        id: id.into(),
        session_id: "s-mem".into(),
        seq,
        message: Message {
            role,
            content: vec![ContentBlock::Text { text: text.into() }],
        },
        created_at_ms: ts,
    };
    storage
        .append_messages(
            "s-mem",
            &[
                msg("s-mem:msg:0", 0, Role::User, "第一轮", 1_100),
                msg("s-mem:msg:1", 1, Role::Assistant, "答1", 1_200),
                msg("s-mem:msg:2", 2, Role::User, "第二轮", 3_000),
                msg("s-mem:msg:3", 3, Role::Assistant, "答2", 3_100),
            ],
        )
        .await
        .unwrap();
    for (turn_seq, run_id, outcome, finished_at_ms) in [
        (0, "r0", RunOutcome::Cancelled, 2_500),
        (2, "r2", RunOutcome::Completed, 3_600),
    ] {
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "s-mem".into(),
                turn_seq,
                run_id: run_id.into(),
                outcome,
                finished_at_ms,
            })
            .await
            .unwrap();
    }

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: "s-mem".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(detail.messages[1].created_at_ms, 2_500);

    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-mem".into(),
            message_id: "s-mem:msg:2".into(),
        })
        .await
        .unwrap();
    assert_eq!(rewound.detail.session.updated_at_ms, 2_500);
    assert_eq!(rewound.detail.messages.len(), 2);
    assert_eq!(storage.load_turn_outcomes("s-mem").await.unwrap().len(), 1);
}
