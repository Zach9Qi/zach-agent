#![cfg(test)]
//! `agent-runtime` 默认内存存储独占编排测试：`ChatRuntime` 在 `InMemoryStorage` 下对 `turn_outcomes` 的回退截断与 `rename_session` 参数校验，
//! 以及与 `storage-sqlite` 同场景对拍的禁存内联 Base64、附件 LRU 先 tool 后 user 与 `attachment_seq_counter` 不碰撞。
//!
//! 其余纯持久化契约（消息/Trace 原子性、压缩、计费聚合、孤儿清扫）由 `crates/storage-sqlite` 单一归属覆盖。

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

fn salted_png(salt: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(34);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&10u32.to_be_bytes());
    out.extend_from_slice(&10u32.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0, salt]);
    out
}

async fn seed_mem_user_png(
    storage: &crate::InMemoryStorage,
    session_id: &str,
    salt: u8,
    ts: i64,
) -> agent_core::SessionAttachmentRecord {
    use agent_core::{NewAttachment, Storage};

    let (_, recs) = storage
        .persist_user_message_with_attachments(
            session_id,
            vec![NewAttachment {
                filename: format!("u{salt}.png"),
                media_type: "image/png".into(),
                bytes: salted_png(salt),
            }],
            ts,
            Box::new(|recs| {
                let rec = &recs[0];
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::ImageRef {
                        attachment_id: rec.id.clone(),
                        seq_no: rec.seq_no.expect("用户附件必须含 seq_no"),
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
        .expect("写入内存用户附件失败");
    recs.into_iter().next().expect("应返回一条用户附件记录")
}

/// 与 `storage-sqlite` 的 `schema_v12_lru_evicts_tool_before_user_preserving_counter` 同场景对拍：
/// 同 `updated_at_ms` 先淘汰 tool 后 user、运行中会话避让、LRU 不重置 `attachment_seq_counter`。
#[tokio::test]
async fn in_memory_lru_evicts_tool_before_user_skips_running_and_preserves_counter() {
    use agent_core::{AttachmentOrigin, NewAttachment, Storage};

    let storage = crate::InMemoryStorage::new();
    for (sid, ts) in [("s-old", 100_000), ("s-new", 900_000), ("s-run", 50_000)] {
        storage
            .create_session(SessionRecord {
                id: sid.into(),
                title: sid.into(),
                model: None,
                workspace_root: None,
                approval_mode: agent_core::ApprovalMode::default(),
                created_at_ms: ts,
                updated_at_ms: ts,
            })
            .await
            .unwrap();
    }

    let old_user = seed_mem_user_png(&storage, "s-old", 10, 100_000).await;
    assert_eq!(old_user.seq_no, Some(1));
    let mut old_tools = Vec::new();
    for salt in [11u8, 12] {
        let rec = storage
            .persist_tool_attachment(
                "s-old",
                1,
                NewAttachment {
                    filename: format!("tool{salt}.png"),
                    media_type: "image/png".into(),
                    bytes: salted_png(salt),
                },
                100_000,
            )
            .await
            .unwrap();
        assert_eq!((rec.origin, rec.seq_no), (AttachmentOrigin::Tool, None));
        old_tools.push(rec);
    }
    seed_mem_user_png(&storage, "s-new", 13, 900_000).await;
    let run_user = seed_mem_user_png(&storage, "s-run", 14, 50_000).await;

    let running = vec!["s-run".to_owned()];
    let single = old_user.byte_size;
    let r1 = storage
        .cleanup_attachments(single * 3, &running)
        .await
        .unwrap();
    assert_eq!((r1.deleted_attachments, r1.deleted_blobs), (2, 2));
    for tool in &old_tools {
        assert_eq!(
            storage.load_attachment("s-old", &tool.id).await.unwrap(),
            None
        );
    }
    assert!(
        storage
            .load_attachment("s-old", &old_user.id)
            .await
            .unwrap()
            .is_some()
    );

    let r2 = storage
        .cleanup_attachments(single * 2, &running)
        .await
        .unwrap();
    assert_eq!((r2.deleted_attachments, r2.deleted_blobs), (1, 1));
    assert_eq!(
        storage
            .load_attachment("s-old", &old_user.id)
            .await
            .unwrap(),
        None
    );

    // 运行中会话即使最旧且超配额也不得被淘汰
    storage.cleanup_attachments(0, &running).await.unwrap();
    assert!(
        storage
            .load_attachment("s-run", &run_user.id)
            .await
            .unwrap()
            .is_some()
    );

    // LRU 清空 s-old 附件行后续发用户图，序号从 #2 续编而非与历史 #1 碰撞
    let old_u2 = seed_mem_user_png(&storage, "s-old", 15, 950_000).await;
    assert_eq!(old_u2.seq_no, Some(2));

    // inspect_attachment 与 storage-sqlite 保持完全一致：Active / 跨会话 None / LRU 淘汰后 None / blob 失联 Missing
    assert!(matches!(
        storage.inspect_attachment("s-old", &old_u2.id).await.unwrap(),
        Some(agent_core::AttachmentStatus::Active { record })
            if record.id == old_u2.id && record.sha256 == old_u2.sha256
    ));
    assert_eq!(
        storage
            .inspect_attachment("s-new", &old_u2.id)
            .await
            .unwrap(),
        None
    );
    storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(
        storage
            .inspect_attachment("s-old", &old_u2.id)
            .await
            .unwrap(),
        None
    );
    let old_u3 = seed_mem_user_png(&storage, "s-old", 16, 960_000).await;
    storage.clear_attachment_blobs_for_test();
    assert!(matches!(
        storage.inspect_attachment("s-old", &old_u3.id).await.unwrap(),
        Some(agent_core::AttachmentStatus::Missing { record }) if record.id == old_u3.id
    ));
}
