#![cfg(test)]
//! 文件快照钩子缓冲/刷盘、回退边界条件及轮末强刷错误透出回归测试。

use std::sync::Arc;
use std::sync::atomic::Ordering;

use agent_core::{BoxFuture, CoreError, SessionRecord, Storage, StoredMessage, TraceEntry};

use crate::dto::{ChatStreamEvent, IpcErrorCode, RunFinishedOutcomeDto};

use super::super::ChatRuntime;
use super::super::registry::{RunTerminalGuard, StreamEmitter};
use super::{MapCredentials, TempTestDir, build_test_runtime, collect_channel};

struct ToggleFailStorage {
    inner: super::super::InMemoryStorage,
    fail_snapshots: std::sync::atomic::AtomicBool,
}

impl ToggleFailStorage {
    fn new() -> Self {
        Self {
            inner: super::super::InMemoryStorage::new(),
            fail_snapshots: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl Storage for ToggleFailStorage {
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
        mode: agent_core::ApprovalMode,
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
        session_id: &'a str,
        snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if self.fail_snapshots.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(CoreError::Storage {
                    message: "模拟快照表写入失败".into(),
                })
            });
        }
        self.inner.append_file_snapshots(session_id, snapshots)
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
async fn snapshot_hook_rejects_unanchored_record_skips_on_event_db_writes_and_retains_on_flush_error()
 {
    use agent_core::{
        AgentEvent, CapturedFileChange, FileSnapshotPreState, FileSnapshotRecorder, Hook,
        RunOutcome, TokenUsage, ToolCallContext, ToolOutput, ToolResultContent,
    };

    let storage = Arc::new(ToggleFailStorage::new());
    storage
        .create_session(SessionRecord {
            id: "s-snap".into(),
            title: "快照测试".into(),
            model: None,
            workspace_root: Some("/ws".into()),
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .await
        .expect("创建测试会话失败");

    let hook = super::super::TurnFileSnapshotHook::new(
        "s-snap".into(),
        "run-snap".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
    );

    let sample_change = |bytes: &[u8]| CapturedFileChange {
        workspace_root: "/ws".into(),
        canonical_path: "/ws/a.txt".into(),
        relative_path: Some("a.txt".into()),
        inside_workspace: true,
        path_key: "/ws/a.txt".into(),
        pre_state: FileSnapshotPreState::Bytes(bytes.to_vec()),
        created_parents: Vec::new(),
    };

    // 1. 未锚定 turn_seq 前调用 record_file_change 必须显式报错且绝不落入 turn_seq = 0。
    let err = hook
        .record_file_change(sample_change(b"before-anchor"))
        .expect_err("未收到 UserMessagePersisted 锚点前必须拒绝记录快照");
    assert!(err.to_string().contains("turn_seq"));
    assert_eq!(hook.pending_count(), 0);

    // 2. 其他会话的 UserMessagePersisted 不得误锚定当前会话。
    hook.on_event(&AgentEvent::UserMessagePersisted {
        session_id: "other-session".into(),
        message_id: "other-session:msg:1".into(),
        turn_seq: 1,
        created_at_ms: 1100,
    })
    .await;
    assert!(
        hook.record_file_change(sample_change(b"still-unanchored"))
            .is_err()
    );

    // 3. 收到本会话 UserMessagePersisted 后锚定 turn_seq = 4，同路径多次写入只留首次原状。
    hook.on_event(&AgentEvent::UserMessagePersisted {
        session_id: "s-snap".into(),
        message_id: "s-snap:msg:4".into(),
        turn_seq: 4,
        created_at_ms: 1200,
    })
    .await;
    hook.record_file_change(sample_change(b"first-bytes"))
        .expect("首次记录应成功");
    hook.record_file_change(sample_change(b"second-bytes"))
        .expect("同路径二次记录应幂等去重");
    assert_eq!(hook.pending_count(), 1);

    // 4. on_event(RunFinished) 绝不执行写库。
    hook.on_event(&AgentEvent::RunFinished {
        session_id: "s-snap".into(),
        outcome: RunOutcome::Completed,
        usage: TokenUsage::default(),
        finished_at_ms: 1300,
    })
    .await;
    assert_eq!(hook.pending_count(), 1);
    assert!(
        storage
            .load_file_snapshots_from("s-snap", 0)
            .await
            .unwrap()
            .is_empty(),
        "on_event(RunFinished) 绝不能偷偷写库"
    );

    // 5. after_tool 刷盘失败时向上透出错误并完整保留缓冲。
    storage.fail_snapshots.store(true, Ordering::SeqCst);
    let call = ToolCallContext {
        session_id: "s-snap".into(),
        step_index: 0,
        tool_use_id: "tu-1".into(),
        tool_name: "write".into(),
        arguments: serde_json::json!({}),
    };
    let mut output = ToolOutput {
        content: vec![ToolResultContent::Text("ok".into())],
        is_error: false,
        display_text: None,
    };
    let flush_err = hook
        .after_tool(&call, &mut output)
        .await
        .expect_err("写库失败必须向上透出");
    assert!(flush_err.to_string().contains("模拟快照表写入失败"));
    assert_eq!(hook.pending_count(), 1, "刷盘失败后不得丢弃未落盘缓冲");

    // 6. 存储恢复后显式 flush().await 成功落盘并清空缓冲，且内容保持首次原状与正确 turn_seq。
    storage.fail_snapshots.store(false, Ordering::SeqCst);
    hook.flush().await.expect("重试刷盘应成功");
    assert_eq!(hook.pending_count(), 0);
    let persisted = storage
        .load_file_snapshots_from("s-snap", 4)
        .await
        .expect("查询快照失败");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].turn_seq, 4);
    assert_eq!(
        persisted[0].pre_state,
        FileSnapshotPreState::Bytes(b"first-bytes".to_vec())
    );
}

async fn seed_unbound_rewind_edge_session(
    runtime: &ChatRuntime,
    sid: &str,
    missing_ws: &std::path::Path,
) {
    use agent_core::{ContentBlock, FileSnapshotPreState, FileSnapshotRecord, Message, Role};

    runtime
        .storage()
        .create_session(SessionRecord {
            id: sid.into(),
            title: "边界测试".into(),
            model: None,
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 3000,
        })
        .await
        .expect("创建边界测试会话失败");
    runtime
        .storage()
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
                    created_at_ms: 1100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:1"),
                    session_id: sid.into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::ToolUse {
                            id: "tu-term-old".into(),
                            name: "exec".into(),
                            input: serde_json::json!({ "command": "echo old" }),
                        }],
                    },
                    created_at_ms: 1200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮".into(),
                        }],
                    },
                    created_at_ms: 2100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮回复".into(),
                        }],
                    },
                    created_at_ms: 2200,
                },
            ],
        )
        .await
        .expect("写入边界测试消息失败");

    let missing_file = missing_ws.join("lost.txt");
    runtime
        .storage()
        .append_file_snapshots(
            sid,
            &[FileSnapshotRecord {
                id: "run-2:snap:0".into(),
                session_id: sid.into(),
                turn_seq: 2,
                run_id: "run-2".into(),
                workspace_root: missing_ws.to_string_lossy().into_owned(),
                canonical_path: missing_file.to_string_lossy().into_owned(),
                relative_path: Some("lost.txt".into()),
                inside_workspace: true,
                path_key: workspace_sandbox::snapshot_path_key(&missing_file),
                pre_state: FileSnapshotPreState::Bytes(b"old".to_vec()),
                created_parents: Vec::new(),
                created_at_ms: 2150,
            }],
        )
        .await
        .expect("写入边界测试快照失败");
}

#[tokio::test]
async fn rewind_ops_handle_missing_workspace_dir_unbound_session_running_slot_and_message_terminal_fallback()
 {
    use crate::dto::RewindSessionInput;
    use agent_core::{ContentBlock, FileSnapshotPreState, FileSnapshotRecord, Message, Role};

    let dir = TempTestDir::new("rewind-edge");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let sid = "s-rewind-edge";
    let missing_ws = dir.path().join("deleted-ws");

    // 创建未绑定工作区（workspace_root = None）的会话，含两轮消息且无 Trace：
    // 第 1 轮消息里含 terminal_exec ToolUse；第 2 轮不含 terminal_exec；第 2 轮含一条指向已删目录的快照。
    seed_unbound_rewind_edge_session(&runtime, sid, &missing_ws).await;

    // 1. 活跃 Running 槽位存在时 preview_rewind 与 rewind_session 均返回 RUN_ALREADY_ACTIVE。
    {
        let (_cancel, _broker) = runtime
            .sessions
            .runs()
            .try_acquire(sid, "run-busy")
            .unwrap();
        let req = RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        };
        assert_eq!(
            runtime.preview_rewind(req.clone()).await.unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            runtime.rewind_session(req).await.unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        runtime.sessions.runs().release(sid, "run-busy");
    }

    // 2. 回退第 2 轮（无 Trace，但第 1 轮 messages 含 terminal_exec）：hasTerminalExec 必须为 false，
    //    且因快照指向的 deleted-ws 不存在，preview_rewind 返回 blockedReason，rewind_session 报 INVALID_WORKSPACE 且零删库。
    let p2 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect("失效目录应经 preview_rewind 的 blockedReason 返回");
    assert!(
        !p2.has_terminal_exec,
        "seq >= target_seq 过滤不得误报第 1 轮消息中的 terminal_exec"
    );
    assert!(p2.blocked_reason.is_some());
    assert_eq!(p2.affected_files.len(), 1);

    let err = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect_err("历史工作区目录不存在时 rewind_session 必须拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidWorkspace);
    assert_eq!(
        runtime.storage().load_messages(sid).await.unwrap().len(),
        4,
        "拒绝执行时不得截断消息表"
    );

    // 3. 回退第 1 轮：即使无 Trace，兜底扫描 messages(seq >= 0) 必须检测到 terminal_exec。
    let p1 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:0"),
        })
        .await
        .unwrap();
    assert!(
        p1.has_terminal_exec,
        "无 Trace 时应从 messages(seq >= target_seq) 检出 terminal_exec"
    );
    assert_eq!(p1.removed_user_turns, 2);
    assert_eq!(p1.subsequent_user_turns, 1);

    // 4. 即使当前会话已解绑工作区（workspace_root = None），只要历史快照目录恢复存在即可通过预检无死锁。
    std::fs::create_dir_all(&missing_ws).unwrap();
    let canon_ws = std::fs::canonicalize(&missing_ws).unwrap();
    let canon_file = workspace_sandbox::strip_display_path(&canon_ws).join("lost.txt");
    // 写入与规范目录匹配的新快照并验证解绑会话仍可直接回退第 2 轮。
    runtime
        .storage()
        .rewind_session_to(sid, 2, 2)
        .await
        .unwrap();
    runtime
        .storage()
        .append_messages(
            sid,
            &[StoredMessage {
                id: format!("{sid}:msg:2"),
                session_id: sid.into(),
                seq: 2,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "第二轮重写".into(),
                    }],
                },
                created_at_ms: 2500,
            }],
        )
        .await
        .unwrap();
    runtime
        .storage()
        .append_file_snapshots(
            sid,
            &[FileSnapshotRecord {
                id: "run-3:snap:0".into(),
                session_id: sid.into(),
                turn_seq: 2,
                run_id: "run-3".into(),
                workspace_root: workspace_sandbox::strip_display_path(&canon_ws)
                    .to_string_lossy()
                    .into_owned(),
                canonical_path: canon_file.to_string_lossy().into_owned(),
                relative_path: Some("lost.txt".into()),
                inside_workspace: true,
                path_key: workspace_sandbox::snapshot_path_key(&canon_file),
                pre_state: FileSnapshotPreState::Bytes(b"restored-while-unbound".to_vec()),
                created_parents: Vec::new(),
                created_at_ms: 2550,
            }],
        )
        .await
        .unwrap();
    let p2_unbound = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .unwrap();
    assert_eq!(p2_unbound.blocked_reason, None);
    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect("解绑工作区会话按快照自身工作区目录应成功回退");
    assert_eq!(rewound.restored_file_count, 1);
    assert_eq!(
        std::fs::read_to_string(&canon_file).unwrap(),
        "restored-while-unbound"
    );
}

async fn spawn_static_complete_anthropic_provider() -> Arc<dyn agent_core::ModelProvider> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地监听地址失败")
    );
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_flush\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"完成正文\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len(),
            );
            let _ = socket.write_all(raw.as_bytes()).await;
        }
    });

    let creds = MapCredentials::with_key("anthropic", "sk-test-flush");
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest Client 失败");
    let config = provider_anthropic::AnthropicConfig {
        base_url,
        ..provider_anthropic::AnthropicConfig::default()
    };
    Arc::new(provider_anthropic::AnthropicProvider::with_client(
        config, creds, client,
    ))
}

#[tokio::test]
async fn spawn_background_turn_surfaces_end_of_turn_flush_failure_when_core_returns_ok() {
    use agent_core::{
        AgentEvent, AgentRuntime, CapturedFileChange, ContentBlock, FileSnapshotPreState,
        FileSnapshotRecorder, Hook, Message, Role, TurnRequest,
    };

    let storage = Arc::new(ToggleFailStorage::new());
    storage
        .create_session(SessionRecord {
            id: "s-ok-flush-fail".into(),
            title: "轮末刷盘失败测试".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/ws".into()),
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .await
        .expect("创建测试会话失败");
    storage.fail_snapshots.store(true, Ordering::SeqCst);

    let snapshot_hook = Arc::new(super::super::TurnFileSnapshotHook::new(
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
    ));
    // 模拟已有未刷盘缓冲（例如工具落盘后、after_tool 执行前遇取消导致轮内未刷盘），
    // 而本次 agent_runtime 返回 Ok(RunResult { outcome: Completed })。
    snapshot_hook
        .on_event(&AgentEvent::UserMessagePersisted {
            session_id: "s-ok-flush-fail".into(),
            message_id: "s-ok-flush-fail:msg:0".into(),
            turn_seq: 0,
            created_at_ms: 1100,
        })
        .await;
    snapshot_hook
        .record_file_change(CapturedFileChange {
            workspace_root: "/ws".into(),
            canonical_path: "/ws/pending.txt".into(),
            relative_path: Some("pending.txt".into()),
            inside_workspace: true,
            path_key: "/ws/pending.txt".into(),
            pre_state: FileSnapshotPreState::Bytes(b"orig".to_vec()),
            created_parents: Vec::new(),
        })
        .expect("缓冲快照应成功");
    assert_eq!(snapshot_hook.pending_count(), 1);

    let runs = Arc::new(super::super::RunRegistry::new());
    let (cancel_source, _broker) = runs
        .try_acquire("s-ok-flush-fail", "run-ok-flush")
        .expect("抢占运行槽位失败");
    let (ch, events) = collect_channel();
    let emitter = Arc::new(StreamEmitter::new(
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        ch,
    ));
    let guard = RunTerminalGuard::new(
        Arc::clone(&runs),
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        Arc::clone(&emitter),
    );
    let provider = spawn_static_complete_anthropic_provider().await;
    let agent_runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let mut req = TurnRequest::new(
        "s-ok-flush-fail",
        "claude-sonnet-4-5",
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "仅纯文本回复".into(),
            }],
        }],
    );
    req.run_id = Some("run-ok-flush".into());

    let handle = super::super::turn_runner::spawn_background_turn(
        agent_runtime,
        req,
        cancel_source,
        super::super::LiveModelProgressTracker::new(),
        Some(Arc::clone(&snapshot_hook)),
        emitter,
        guard,
    );
    handle.await.expect("后台任务不应 panic");

    assert_eq!(runs.active_slot_count(), 0, "结束时必须释放 Running 槽位");
    assert_eq!(
        snapshot_hook.pending_count(),
        1,
        "轮末刷盘失败时必须保留未落盘快照缓冲"
    );
    let finished = events
        .lock()
        .expect("锁中毒")
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::RunFinished {
                outcome,
                usage,
                error,
                ..
            } => Some((*outcome, *usage, error.clone())),
            _ => None,
        })
        .expect("应发出 RunFinished");
    assert_eq!(
        finished.0,
        RunFinishedOutcomeDto::Failed,
        "内核返回 Ok 但轮末快照强刷失败必须转为 Failed 而非吞错返回 Completed"
    );
    assert_eq!(finished.1.input_tokens, 10);
    assert_eq!(finished.1.output_tokens, 5);
    let err = finished.2.expect("应携带结构化存储错误");
    assert_eq!(err.code, IpcErrorCode::StorageError);
    assert!(err.message.contains("模拟快照表写入失败"));
}
