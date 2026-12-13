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

#[tokio::test]
async fn in_memory_storage_rejects_inline_base64_messages_and_traces() {
    use agent_core::{
        ApprovalMode, ContentBlock, CoreError, ImageSource, Message, Role, StopReason, Storage,
        TokenUsage, ToolImageRef, ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus,
        TraceToolRecord, TraceToolStatus,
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
