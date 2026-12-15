#![cfg(test)]
//! `agent-runtime` 默认内存存储独占编排测试：`ChatRuntime` 在 `InMemoryStorage` 下对 `turn_outcomes` 的回退截断与 `rename_session` 参数校验，
//! 以及与 `storage-sqlite` Schema v13 同场景对拍的禁存内联 Base64、同消息/跨会话去重、删除/回退回收与 LRU 避让运行中会话。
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
            preset_id: None,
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
        TokenUsage, ToolImageRef, ToolOutput, ToolResultContent, TraceAttemptRecord,
        TraceAttemptStatus, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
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
            preset_id: None,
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
                content: vec![ToolResultContent::ImageRef(ToolImageRef {
                    sha256: "b".repeat(64),
                    media_type: "image/png".into(),
                    width: 12,
                    height: 12,
                    byte_size: 50,
                })],
                is_error: false,
                display_text: Some("token=parity_tok_56".into()),
            },
            duration_ms: 5,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: vec![TraceAttemptRecord {
            attempt_index: 0,
            model: "claude-sonnet-4-5".into(),
            status: TraceAttemptStatus::Failed,
            duration_ms: 42,
            first_token_ms: Some(12),
            had_partial_output: true,
            error_code: Some("stream_disconnected".into()),
            error_message: Some("Bearer parity_attempt_secret_99".into()),
            created_at_ms: 1_750,
        }],
        created_at_ms: 1_800,
    };
    storage.append_traces("s-b64", &[safe_trace]).await.unwrap();
    let loaded = storage.load_traces("s-b64").await.unwrap();
    let out = &loaded[0].tool_calls[0].output;
    assert!(matches!(
        &out.content[0],
        ToolResultContent::ImageRef(ToolImageRef {
            sha256,
            media_type,
            width: 12,
            height: 12,
            byte_size: 50,
        }) if sha256 == &"b".repeat(64) && media_type == "image/png"
    ));
    assert_eq!(out.display_text.as_deref(), Some("token=[REDACTED]"));
    let attempt_err = loaded[0].attempts[0].error_message.as_deref().unwrap_or("");
    assert!(!attempt_err.contains("parity_attempt_secret_99"));
    assert!(attempt_err.contains("[REDACTED]"));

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
        attempts: Vec::new(),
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
    use agent_core::{NewAttachment, Storage, UserAttachmentInput};

    let (_, recs) = storage
        .persist_user_message_with_attachments(
            session_id,
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(salt),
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
        .expect("写入内存用户附件失败");
    recs.into_iter().next().expect("应返回一条用户附件记录")
}

/// 与 `storage-sqlite` 的 `schema_v13_lru_evicts_by_session_updated_at_skips_running_and_sweeps_orphans` 同场景对拍：
/// 按 `sessions.updated_at_ms ASC` 淘汰最旧会话并避让运行中会话。
#[tokio::test]
async fn in_memory_lru_evicts_by_session_updated_at_and_skips_running_sessions() {
    use agent_core::{NewAttachment, Storage};

    let storage = crate::InMemoryStorage::new();
    for (sid, ts) in [
        ("s-old", 100_000),
        ("s-mid", 200_000),
        ("s-new", 900_000),
        ("s-run", 50_000),
    ] {
        storage
            .create_session(SessionRecord {
                id: sid.into(),
                title: sid.into(),
                model: None,
                workspace_root: None,
                approval_mode: agent_core::ApprovalMode::default(),
                preset_id: None,
                created_at_ms: ts,
                updated_at_ms: ts,
            })
            .await
            .unwrap();
    }

    let old_user = seed_mem_user_png(&storage, "s-old", 10, 100_000).await;
    let old_tool = storage
        .persist_tool_attachment(
            "s-old",
            1,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(11),
            },
            100_000,
        )
        .await
        .unwrap();
    let mid_user = seed_mem_user_png(&storage, "s-mid", 12, 200_000).await;
    let new_user = seed_mem_user_png(&storage, "s-new", 13, 900_000).await;
    let run_user = seed_mem_user_png(&storage, "s-run", 14, 50_000).await;

    let running = vec!["s-run".to_owned()];
    let single = old_user.byte_size;
    let r1 = storage
        .cleanup_attachments(single * 3, &running)
        .await
        .unwrap();
    assert_eq!((r1.deleted_attachments, r1.deleted_blobs), (2, 2));
    assert_eq!(
        storage
            .load_attachment_blob(&old_user.sha256)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        storage
            .load_attachment_blob(&old_tool.sha256)
            .await
            .unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&mid_user.sha256)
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
            .load_attachment_blob(&mid_user.sha256)
            .await
            .unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&new_user.sha256)
            .await
            .unwrap()
            .is_some()
    );

    // 运行中会话即使最旧且超配额也不得被淘汰
    storage.cleanup_attachments(0, &running).await.unwrap();
    assert!(
        storage
            .load_attachment_blob(&run_user.sha256)
            .await
            .unwrap()
            .is_some()
    );
}

/// 与 `storage-sqlite` Schema v13 对拍：同消息重复图去重、跨会话共享、回退与删除立即回收零引用 blob。
#[tokio::test]
async fn in_memory_dedup_same_message_and_reclaims_shared_blobs_on_delete_and_rewind() {
    use agent_core::{NewAttachment, Storage, UserAttachmentInput};

    let storage = crate::InMemoryStorage::new();
    for sid in ["s1", "s2"] {
        storage
            .create_session(SessionRecord {
                id: sid.into(),
                title: sid.into(),
                model: None,
                workspace_root: None,
                approval_mode: agent_core::ApprovalMode::default(),
                preset_id: None,
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
    }

    let (_, dup_recs) = storage
        .persist_user_message_with_attachments(
            "s1",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(30),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(30),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(31),
                }),
            ],
            100,
            Box::new(|recs| Message {
                role: Role::User,
                content: recs
                    .iter()
                    .map(|r| ContentBlock::ImageRef {
                        sha256: r.sha256.clone(),
                        media_type: r.media_type.clone(),
                        byte_size: r.byte_size,
                        width: r.width,
                        height: r.height,
                    })
                    .collect(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(dup_recs.len(), 3);
    assert_eq!(dup_recs[0].sha256, dup_recs[1].sha256);

    let turn1 = seed_mem_user_png(&storage, "s1", 32, 200).await;
    let shared_tool = storage
        .persist_tool_attachment(
            "s2",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(30),
            },
            300,
        )
        .await
        .unwrap();
    assert_eq!(shared_tool.sha256, dup_recs[0].sha256);

    storage.rewind_session_to("s1", 1, 1).await.unwrap();
    assert_eq!(
        storage.load_attachment_blob(&turn1.sha256).await.unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&dup_recs[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    assert!(storage.delete_session("s1").await.unwrap());
    assert_eq!(
        storage
            .load_attachment_blob(&dup_recs[2].sha256)
            .await
            .unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&dup_recs[0].sha256)
            .await
            .unwrap()
            .is_some()
    );

    assert!(storage.delete_session("s2").await.unwrap());
    assert_eq!(
        storage
            .load_attachment_blob(&dup_recs[0].sha256)
            .await
            .unwrap(),
        None
    );
}

/// 与 `storage-sqlite` 对拍：预暂存宽限期保护、并发暂存+回收、过期回收、`BlobRef` 提交与 5 MiB/20 MiB 限额拆分。
#[tokio::test]
async fn in_memory_staged_blob_grace_protection_and_concurrent_reclaim_parity() {
    use agent_core::{
        CoreError, MAX_TOOL_IMAGE_BYTES, NewAttachment, STAGED_ATTACHMENT_GRACE_MS, Storage,
        UserAttachmentInput, now_unix_ms,
    };

    let storage = crate::InMemoryStorage::new();
    storage
        .create_session(SessionRecord {
            id: "s-mem-stage".into(),
            title: "stage".into(),
            model: None,
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    let now_ms = now_unix_ms();
    let expired_ms = now_ms.saturating_sub(STAGED_ATTACHMENT_GRACE_MS + 5_000);

    let mut over_tool_png = salted_png(51);
    over_tool_png.resize(MAX_TOOL_IMAGE_BYTES + 1, 9);
    let staged_big = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: over_tool_png.clone(),
            },
            now_ms,
        )
        .await
        .expect("内存实现用户预暂存应放行 5 MiB + 1 的有效图");
    let tool_err = storage
        .persist_tool_attachment(
            "s-mem-stage",
            0,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: over_tool_png,
            },
            20,
        )
        .await
        .expect_err("内存实现工具读图超过 5 MiB 必须拒绝");
    assert!(matches!(tool_err, CoreError::InvalidInput { .. }));

    // 混用 BlobRef + Inline 提交后删除会话并发起并发暂存与清理：
    // 未暂存与过宽限期图即时回收；宽限期内 staged 图全部保留。
    let (_, recs) = storage
        .persist_user_message_with_attachments(
            "s-mem-stage",
            vec![
                UserAttachmentInput::BlobRef {
                    sha256: staged_big.sha256.clone(),
                },
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(52),
                }),
            ],
            30,
            Box::new(|recs| Message {
                role: Role::User,
                content: recs
                    .iter()
                    .map(|r| ContentBlock::ImageRef {
                        sha256: r.sha256.clone(),
                        media_type: r.media_type.clone(),
                        byte_size: r.byte_size,
                        width: r.width,
                        height: r.height,
                    })
                    .collect(),
            }),
        )
        .await
        .unwrap();
    let unstaged_sha = recs[1].sha256.clone();

    let expired_rec = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(53),
            },
            expired_ms,
        )
        .await
        .unwrap();

    let (stage_res, del_res) = tokio::join!(
        storage.stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(54),
            },
            now_ms + 500,
        ),
        storage.delete_session("s-mem-stage"),
    );
    let concurrent_rec = stage_res.unwrap();
    assert!(del_res.unwrap());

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
}

#[tokio::test]
async fn in_memory_inline_null_promoted_to_staged_survives_rewind_delete_and_active_lru() {
    use agent_core::{NewAttachment, Storage, UserAttachmentInput, now_unix_ms};

    let storage = crate::InMemoryStorage::new();
    for (sid, ts) in [
        ("s-mem-old-a", 1_000),
        ("s-mem-lru-staged", 2_000),
        ("s-mem-lru-normal", 3_000),
    ] {
        storage
            .create_session(SessionRecord {
                id: sid.into(),
                title: sid.into(),
                model: None,
                workspace_root: None,
                approval_mode: agent_core::ApprovalMode::default(),
                preset_id: None,
                created_at_ms: ts,
                updated_at_ms: ts,
            })
            .await
            .unwrap();
    }

    let b_h_del = salted_png(81);
    let b_h_rw = salted_png(83);
    let (_, recs_t0) = storage
        .persist_user_message_with_attachments(
            "s-mem-old-a",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_h_del.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(82),
                }),
            ],
            1_010,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "t0".into() }],
            }),
        )
        .await
        .unwrap();
    let (_, recs_t1) = storage
        .persist_user_message_with_attachments(
            "s-mem-old-a",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: b_h_rw.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: salted_png(84),
                }),
            ],
            1_020,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "t1".into() }],
            }),
        )
        .await
        .unwrap();
    let (sha_h_del, sha_u_del) = (recs_t0[0].sha256.clone(), recs_t0[1].sha256.clone());
    let (sha_h_rw, sha_u_rw) = (recs_t1[0].sha256.clone(), recs_t1[1].sha256.clone());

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

    // rewind 立即回收未暂存 u_rw，保留转暂存的 h_rw；delete 立即回收未暂存 u_del，保留转暂存的 h_del
    storage
        .rewind_session_to("s-mem-old-a", 1, 1)
        .await
        .unwrap();
    assert_eq!(storage.load_attachment_blob(&sha_u_rw).await.unwrap(), None);
    assert!(
        storage
            .load_attachment_blob(&sha_h_rw)
            .await
            .unwrap()
            .is_some()
    );

    assert!(storage.delete_session("s-mem-old-a").await.unwrap());
    assert_eq!(
        storage.load_attachment_blob(&sha_u_del).await.unwrap(),
        None
    );
    assert!(
        storage
            .load_attachment_blob(&sha_h_del)
            .await
            .unwrap()
            .is_some()
    );

    // 非运行会话持有宽限期 staged_at_ms 引用时，cleanup_attachments(0) 仅淘汰未暂存会话，跳过宽限期引用与原件
    let staged_lru_rec = storage
        .stage_attachment_blob(
            NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(85),
            },
            now_ms,
        )
        .await
        .unwrap();
    storage
        .persist_user_message_with_attachments(
            "s-mem-lru-staged",
            vec![UserAttachmentInput::BlobRef {
                sha256: staged_lru_rec.sha256.clone(),
            }],
            2_010,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "staged".into(),
                }],
            }),
        )
        .await
        .unwrap();
    let (_, normal_lru_recs) = storage
        .persist_user_message_with_attachments(
            "s-mem-lru-normal",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: salted_png(86),
            })],
            3_010,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "normal".into(),
                }],
            }),
        )
        .await
        .unwrap();

    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!((report.deleted_attachments, report.deleted_blobs), (1, 1));
    assert_eq!(
        storage
            .load_attachment_blob(&normal_lru_recs[0].sha256)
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
}

/// 与 `storage-sqlite` 的 `schema_v14_persists_preset_id_validates_inputs_and_rejects_v13_database` 同场景对拍：
/// 验证 `InMemoryStorage` 对 `preset_id` 持久化、`update_session_preset` 不改 `updated_at_ms`、缺失返回 `Ok(None)` 与非法入参校验完全一致。
#[tokio::test]
async fn in_memory_update_session_preset_parity_with_sqlite_v14() {
    use agent_core::{ApprovalMode, CoreError, Storage};

    let storage = crate::InMemoryStorage::new();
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
        .create_session(SessionRecord {
            id: "sess-plain".into(),
            title: "无预设会话".into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1_500,
            updated_at_ms: 1_500,
        })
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

    assert_eq!(
        storage
            .update_session_preset("missing-sess", Some("code-assistant"))
            .await
            .expect("缺失会话不得报错"),
        None
    );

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
    assert_eq!(cleared.updated_at_ms, 1_000);

    let restored = storage
        .update_session_preset("sess-plain", Some("code-assistant"))
        .await
        .expect("设置预设失败")
        .expect("会话应存在");
    assert_eq!(restored.preset_id.as_deref(), Some("code-assistant"));
    assert_eq!(restored.updated_at_ms, 1_500);

    assert_eq!(
        storage
            .get_session("sess-preset")
            .await
            .unwrap()
            .unwrap()
            .preset_id,
        None
    );
    assert_eq!(
        storage
            .get_session("sess-plain")
            .await
            .unwrap()
            .unwrap()
            .preset_id
            .as_deref(),
        Some("code-assistant")
    );
}
