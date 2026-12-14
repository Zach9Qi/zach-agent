use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    ApprovalMode, BoxFuture, CoreError, PathAccessKind, RememberPayload, SessionRecord, Storage,
    StoredMessage, TraceEntry,
};
use agent_runtime::{
    ChatMessageRoleDto, ChatRuntime, ChatStreamEvent, InMemoryStorage, IpcErrorCode,
    RewindFileActionDto, RewindSessionInput, RunFinishedOutcomeDto, SaveSecurityPolicyInput,
    SendMessageInput, SessionIdInput, SetSessionWorkspaceInput,
};
use serde_json::json;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, anthropic_sse_tool_use, capture_channel,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

use super::support::{configure_mock, temp_dir};

struct ThreeTurnRewindFixture {
    runtime: Arc<ChatRuntime>,
    policy_in: SaveSecurityPolicyInput,
    ws1: PathBuf,
    ws2: PathBuf,
    ws1_notes: PathBuf,
    ws1_big: PathBuf,
    ws2_file: PathBuf,
    sid: String,
    canonical_ws2: String,
}

fn three_turn_rewind_replies() -> Vec<MockReply> {
    vec![
        MockReply::sse(anthropic_sse_tool_use(
            "t1_edit",
            "edit",
            json!({ "path": "notes.txt", "edits": [{ "old": "orig-v1", "new": "turn1-v2" }] }),
        )),
        MockReply::sse(anthropic_sse_tool_use(
            "t1_write",
            "write",
            json!({ "path": "nested/sub/created.txt", "content": "created-in-t1" }),
        )),
        MockReply::sse(anthropic_sse_tool_use(
            "t1_term",
            "exec",
            json!({ "command": "echo turn1-ok" }),
        )),
        MockReply::sse(anthropic_sse_text("第 1 轮完成")),
        MockReply::sse(anthropic_sse_tool_use(
            "t2_edit",
            "edit",
            json!({ "path": "notes.txt", "edits": [{ "old": "turn1-v2", "new": "turn2-v3" }] }),
        )),
        MockReply::sse(anthropic_sse_tool_use(
            "t2_big",
            "write",
            json!({ "path": "big.bin", "content": "overwritten-small" }),
        )),
        MockReply::sse(anthropic_sse_text("第 2 轮完成")),
        MockReply::sse(anthropic_sse_tool_use(
            "t3_write",
            "write",
            json!({ "path": "w2_dir/added.txt", "content": "added-in-ws2" }),
        )),
        MockReply::sse(anthropic_sse_tool_use(
            "t3_edit",
            "edit",
            json!({ "path": "w2_file.txt", "edits": [{ "old": "w2-orig", "new": "w2-mod" }] }),
        )),
        MockReply::sse(anthropic_sse_text("第 3 轮完成")),
    ]
}

async fn setup_three_turn_cross_workspace_session(tmp: &TempDir) -> ThreeTurnRewindFixture {
    let ws1 = tmp.path.join("ws1");
    let ws2 = tmp.path.join("ws2");
    std::fs::create_dir_all(&ws1).expect("创建 ws1 失败");
    std::fs::create_dir_all(&ws2).expect("创建 ws2 失败");

    let ws1_notes = ws1.join("notes.txt");
    let ws1_big = ws1.join("big.bin");
    let ws2_file = ws2.join("w2_file.txt");
    std::fs::write(&ws1_notes, "orig-v1").expect("写 ws1_notes 失败");
    std::fs::write(&ws1_big, vec![b'B'; 2 * 1024 * 1024 + 128]).expect("写 ws1_big 失败");
    std::fs::write(&ws2_file, "w2-orig").expect("写 ws2_file 失败");

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-rewind-e2e",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage),
    );
    let policy_in = SaveSecurityPolicyInput {
        default_mode: ApprovalMode::FullAuto,
        protected_paths: runtime.get_security_policy().protected_paths,
    };
    runtime
        .save_security_policy(policy_in.clone())
        .await
        .expect("保存测试安全策略失败");

    configure_mock(&runtime, three_turn_rewind_replies()).await;

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第 1 轮提问".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("Turn 1 应启动");
    cap1.wait_finished().await;
    let sid = ack1.session_id;

    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "第 2 轮提问".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("Turn 2 应启动");
    cap2.wait_finished().await;

    let ws2_summary = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: Some(ws2.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换至 ws2 失败");
    let canonical_ws2 = ws2_summary.workspace_root.expect("ws2 规范路径应存在");

    let (ch3, cap3) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "第 3 轮提问".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch3,
        )
        .await
        .expect("Turn 3 应启动");
    cap3.wait_finished().await;

    ThreeTurnRewindFixture {
        runtime,
        policy_in,
        ws1,
        ws2,
        ws1_notes,
        ws1_big,
        ws2_file,
        sid,
        canonical_ws2,
    }
}

#[tokio::test]
async fn rewind_validation_and_cross_workspace_preview_detect_terminal_exec_precisely() {
    let tmp = temp_dir("rewind-preview");
    let fx = setup_three_turn_cross_workspace_session(&tmp).await;

    assert_eq!(std::fs::read_to_string(&fx.ws1_notes).unwrap(), "turn2-v3");
    assert!(fx.ws1.join("nested/sub/created.txt").exists());
    assert_eq!(
        std::fs::read_to_string(&fx.ws1_big).unwrap(),
        "overwritten-small"
    );
    assert!(fx.ws2.join("w2_dir/added.txt").exists());
    assert_eq!(std::fs::read_to_string(&fx.ws2_file).unwrap(), "w2-mod");

    let detail = fx
        .runtime
        .get_session_detail(SessionIdInput {
            session_id: fx.sid.clone(),
        })
        .await
        .unwrap();
    let user_msgs: Vec<_> = detail
        .messages
        .iter()
        .filter(|m| m.role == ChatMessageRoleDto::User)
        .collect();
    let assistant_msg = detail
        .messages
        .iter()
        .find(|m| m.role == ChatMessageRoleDto::Assistant)
        .unwrap();
    assert_eq!(user_msgs.len(), 3);
    let msg1_id = user_msgs[0].id.clone();
    let msg2_id = user_msgs[1].id.clone();

    for bad in [
        RewindSessionInput {
            session_id: "   ".into(),
            message_id: msg1_id.clone(),
        },
        RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: "".into(),
        },
        RewindSessionInput {
            session_id: "missing-session".into(),
            message_id: msg1_id.clone(),
        },
        RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: "missing-msg".into(),
        },
        RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: assistant_msg.id.clone(),
        },
    ] {
        assert_eq!(
            fx.runtime
                .preview_rewind(bad.clone())
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            fx.runtime.rewind_session(bad).await.unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
    }

    let preview_t2 = fx
        .runtime
        .preview_rewind(RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: msg2_id,
        })
        .await
        .expect("预览 Turn 2 应成功");
    assert_eq!(preview_t2.removed_user_turns, 2);
    assert_eq!(preview_t2.subsequent_user_turns, 1);
    assert!(
        !preview_t2.has_terminal_exec,
        "Turn 2 及之后未运行 terminal_exec，不得误报 Turn 1 的终端调用"
    );
    assert_eq!(preview_t2.blocked_reason, None);

    let preview_t1 = fx
        .runtime
        .preview_rewind(RewindSessionInput {
            session_id: fx.sid,
            message_id: msg1_id,
        })
        .await
        .expect("跨工作区预览 Turn 1 应成功");
    assert_eq!(preview_t1.removed_user_turns, 3);
    assert_eq!(preview_t1.subsequent_user_turns, 2);
    assert_eq!(preview_t1.target_content, "第 1 轮提问");
    assert!(preview_t1.has_terminal_exec);
    assert_eq!(preview_t1.blocked_reason, None);
    assert_eq!(preview_t1.affected_files.len(), 5);
    assert!(
        preview_t1
            .affected_files
            .iter()
            .any(|f| { f.display_path == "notes.txt" && f.action == RewindFileActionDto::Restore })
    );
    assert!(preview_t1.affected_files.iter().any(|f| {
        f.display_path == "nested/sub/created.txt" && f.action == RewindFileActionDto::Delete
    }));
    assert!(preview_t1.affected_files.iter().any(|f| {
        f.display_path == "big.bin"
            && f.action == RewindFileActionDto::Unrestorable
            && f.unrestorable_byte_len == Some((2 * 1024 * 1024 + 128) as u64)
    }));
    assert!(preview_t1.affected_files.iter().any(|f| {
        f.display_path == "w2_dir/added.txt" && f.action == RewindFileActionDto::Delete
    }));
    assert!(
        preview_t1.affected_files.iter().any(|f| {
            f.display_path == "w2_file.txt" && f.action == RewindFileActionDto::Restore
        })
    );
}

#[tokio::test]
async fn rewind_blocks_on_denied_pattern_without_truncation_and_restores_first_turn_end_to_end() {
    let tmp = temp_dir("rewind-exec");
    let fx = setup_three_turn_cross_workspace_session(&tmp).await;
    let detail = fx
        .runtime
        .get_session_detail(SessionIdInput {
            session_id: fx.sid.clone(),
        })
        .await
        .unwrap();
    let msg1_id = detail
        .messages
        .iter()
        .find(|m| m.role == ChatMessageRoleDto::User)
        .unwrap()
        .id
        .clone();

    // Phase 1 阻断：将 w2_file.txt 加入禁用规则后预览返回 blockedReason，执行拒绝且零改盘零删库。
    let mut blocked_policy = fx.policy_in.clone();
    blocked_policy.protected_paths.push("**/w2_file.txt".into());
    fx.runtime
        .save_security_policy(blocked_policy)
        .await
        .expect("写入临时禁用策略失败");
    let blocked_preview = fx
        .runtime
        .preview_rewind(RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: msg1_id.clone(),
        })
        .await
        .expect("命中阻断规则时预览仍应返回 DTO 与 blockedReason");
    assert!(blocked_preview.blocked_reason.is_some());
    assert_eq!(blocked_preview.affected_files.len(), 5);

    let _ = fx
        .runtime
        .rewind_session(RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: msg1_id.clone(),
        })
        .await
        .expect_err("存在阻断项时 rewind_session 必须拒绝执行");
    assert_eq!(std::fs::read_to_string(&fx.ws1_notes).unwrap(), "turn2-v3");
    assert!(fx.ws1.join("nested/sub/created.txt").exists());
    assert_eq!(std::fs::read_to_string(&fx.ws2_file).unwrap(), "w2-mod");
    assert_eq!(
        fx.runtime
            .get_session_detail(SessionIdInput {
                session_id: fx.sid.clone()
            })
            .await
            .unwrap()
            .messages
            .len(),
        6,
        "Phase 1 阻断时数据库必须零截断"
    );

    // 恢复策略并写入会话记忆授权，执行回退至第 1 条用户消息。
    fx.runtime
        .save_security_policy(fx.policy_in)
        .await
        .expect("恢复测试策略失败");
    let _ = fx
        .runtime
        .session_trust()
        .apply_remember_payload(
            &fx.sid,
            Some(&fx.canonical_ws2),
            None,
            &[],
            &RememberPayload::ExternalDirectory {
                canonical_dir: fx.ws1.clone(),
                access: PathAccessKind::Read,
            },
        )
        .expect("写入会话信任失败");
    assert!(fx.runtime.session_trust().has_any_for_session(&fx.sid));

    let rewound = fx
        .runtime
        .rewind_session(RewindSessionInput {
            session_id: fx.sid.clone(),
            message_id: msg1_id,
        })
        .await
        .expect("回退至首条用户消息应成功");
    assert_eq!(rewound.restored_prompt, "第 1 轮提问");
    assert_eq!(rewound.restored_file_count, 2);
    assert_eq!(rewound.deleted_file_count, 2);
    assert_eq!(rewound.skipped_unrestorable_count, 1);
    assert!(rewound.detail.messages.is_empty());
    assert_eq!(rewound.detail.session.id, fx.sid);
    assert_eq!(
        rewound.detail.session.workspace_root.as_deref(),
        Some(fx.canonical_ws2.as_str())
    );
    assert!(!fx.runtime.session_trust().has_any_for_session(&fx.sid));

    assert_eq!(std::fs::read_to_string(&fx.ws1_notes).unwrap(), "orig-v1");
    assert!(!fx.ws1.join("nested").exists(), "新建空父目录链应被清理");
    assert_eq!(
        std::fs::read_to_string(&fx.ws1_big).unwrap(),
        "overwritten-small",
        "超限文件不自动覆盖"
    );
    assert_eq!(std::fs::read_to_string(&fx.ws2_file).unwrap(), "w2-orig");
    assert!(!fx.ws2.join("w2_dir").exists(), "ws2 新建空父目录应被清理");
}

struct FailSnapshotStorage {
    inner: InMemoryStorage,
}

impl Storage for FailSnapshotStorage {
    fn create_session<'a>(
        &'a self,
        session: SessionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions<'a>(&'a self) -> BoxFuture<'a, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }
    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        self.inner.delete_session(session_id)
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a agent_core::TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.record_turn_outcome(record)
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::TurnOutcomeRecord>, CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_approval_mode(session_id, mode)
    }
    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_preset(session_id, preset_id)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        traces: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, traces)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        _session_id: &'a str,
        _snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async {
            Err(CoreError::Storage {
                message: "注入快照持久化失败".into(),
            })
        })
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_compaction(record)
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
        self.inner.load_compactions(session_id)
    }
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
}

#[tokio::test]
async fn snapshot_flush_failure_surfaces_as_run_failed_instead_of_silent_completed() {
    let tmp = temp_dir("snap-flush-fail");
    let ws = tmp.path.join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-snap-fail",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::new(FailSnapshotStorage {
                inner: InMemoryStorage::new(),
            })),
    );
    let policy_in = SaveSecurityPolicyInput {
        default_mode: ApprovalMode::AutoEdit,
        protected_paths: runtime.get_security_policy().protected_paths,
    };
    runtime.save_security_policy(policy_in).await.unwrap();

    configure_mock(
        &runtime,
        vec![
            MockReply::sse(anthropic_sse_tool_use(
                "tu_w",
                "write",
                json!({ "path": "hello.txt", "content": "hi" }),
            )),
            MockReply::sse(anthropic_sse_text("不会到达")),
        ],
    )
    .await;

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写入文件".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("启动运行应成功");
    let envs = cap.wait_finished().await;

    let terminal = envs
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::RunFinished { outcome, error, .. } => Some((*outcome, error.clone())),
            _ => None,
        })
        .expect("应收到 RunFinished");
    assert_eq!(terminal.0, RunFinishedOutcomeDto::Failed);
    let err = terminal.1.expect("快照刷盘失败必须透出结构化错误");
    assert_eq!(err.code, IpcErrorCode::StorageError);
    assert!(err.message.contains("注入快照持久化失败"));
}

#[tokio::test]
async fn rewind_nested_parent_to_child_workspace_preserves_original_relative_denied_pattern_scope()
{
    let tmp = temp_dir("rewind-nested-ws");
    let parent_ws = tmp.path.join("repo");
    let child_ws = parent_ws.join("sub");
    let nested_private_file = child_ws.join("private/a.txt");
    let child_file = child_ws.join("b.txt");
    std::fs::create_dir_all(nested_private_file.parent().expect("应有父目录"))
        .expect("创建嵌套目录失败");
    std::fs::write(&nested_private_file, "parent-orig").expect("写 a.txt 失败");
    std::fs::write(&child_file, "child-orig").expect("写 b.txt 失败");

    let storage = Arc::new(InMemoryStorage::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-nested-ws",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage),
    );
    let mut policy_in = SaveSecurityPolicyInput {
        default_mode: ApprovalMode::AutoEdit,
        protected_paths: runtime.get_security_policy().protected_paths,
    };
    policy_in.protected_paths.push("private/**".into());
    runtime
        .save_security_policy(policy_in)
        .await
        .expect("保存测试策略失败");

    configure_mock(
        &runtime,
        vec![
            MockReply::sse(anthropic_sse_tool_use(
                "nested_t1",
                "edit",
                json!({
                    "path": "sub/private/a.txt",
                    "edits": [{ "old": "parent-orig", "new": "parent-edited" }]
                }),
            )),
            MockReply::sse(anthropic_sse_text("父工作区写入完成")),
            MockReply::sse(anthropic_sse_tool_use(
                "nested_t2",
                "edit",
                json!({
                    "path": "b.txt",
                    "edits": [{ "old": "child-orig", "new": "child-edited" }]
                }),
            )),
            MockReply::sse(anthropic_sse_text("子工作区写入完成")),
        ],
    )
    .await;

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "修改父工作区深层文件".into(),
                workspace_root: Some(parent_ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    cap1.wait_finished().await;
    let sid = ack1.session_id;

    let _ = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: Some(child_ws.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换至子工作区失败");
    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "修改子工作区文件".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("Turn 2 启动失败");
    cap2.wait_finished().await;

    assert_eq!(
        std::fs::read_to_string(&nested_private_file).expect("读 a.txt 失败"),
        "parent-edited"
    );
    assert_eq!(
        std::fs::read_to_string(&child_file).expect("读 b.txt 失败"),
        "child-edited"
    );

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .expect("读取详情失败");
    let msg1_id = detail.messages[0].id.clone();

    let preview = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg1_id.clone(),
        })
        .await
        .expect("嵌套工作区预览回退应成功");
    assert_eq!(preview.blocked_reason, None);
    assert_eq!(preview.affected_files.len(), 2);

    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid,
            message_id: msg1_id,
        })
        .await
        .expect("嵌套工作区执行回退必须与预览同源");
    assert_eq!(rewound.restored_file_count, 2);
    assert_eq!(
        std::fs::read_to_string(&nested_private_file).expect("读回退后 a.txt 失败"),
        "parent-orig"
    );
    assert_eq!(
        std::fs::read_to_string(&child_file).expect("读回退后 b.txt 失败"),
        "child-orig"
    );
}
