//! T-089（ADR-0026）无头运行时终端编排、四类生命周期清理、状态通道、`seq` 原子订阅与 `ToolTerminalBound` 集成测试。

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelSource, CancelToken, ContentBlock, CoreError, Message, Role, SessionRecord,
    StoredMessage, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolOutputChannel,
    ToolOutputDelta, ToolPolicyMetadata, ToolProgress, ToolResultContent, now_unix_ms,
};
use agent_runtime::{
    ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode, ProtocolKindDto,
    ProviderPresetIdDto, RewindSessionInput, SaveProviderProfileInput, SendMessageInput,
    SessionIdInput, SetSessionWorkspaceInput, TerminalAttachInput, TerminalCloseInput,
    TerminalCommandStateDto, TerminalCreateInput, TerminalListInput, TerminalRegistryEventDto,
    TerminalRegistrySink, TerminalResizeInput, TerminalRoleDto, TerminalStreamEventDto,
    TerminalStreamSink, TerminalWriteInput,
};
use serde_json::json;
use terminal_pty::{
    CreateSessionOptions, MAX_INPUT_WRITE_BYTES, SanitizerConfig, TerminalRole, resolve_host_shell,
};
use tokio::sync::Notify;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn build_runtime(tag: &str) -> (TempDir, ChatRuntime) {
    let tmp = TempDir::created("term-orch", tag, Some("config"));
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-term-orch-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造测试 ChatRuntime 失败");
    (tmp, runtime)
}

async fn seed_session(runtime: &ChatRuntime, session_id: &str, workspace_root: Option<&Path>) {
    let now = now_unix_ms();
    let ws = workspace_root.map(|p| {
        workspace_sandbox::canonicalize_workspace_root(&p.to_string_lossy()).expect("规范化目录")
    });
    runtime
        .storage()
        .create_session(SessionRecord {
            id: session_id.to_owned(),
            title: format!("测试会话 {session_id}"),
            model: Some("claude-sonnet-4-5".to_owned()),
            workspace_root: ws,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .expect("创建测试会话失败");
}

fn spawn_agent_pty(runtime: &ChatRuntime, session_id: &str, cwd: &Path) -> String {
    let shell = resolve_host_shell(terminal_pty::ShellPreference::Auto)
        .resolved
        .expect("宿主机应至少存在一个可用 shell");
    let canonical =
        workspace_sandbox::canonicalize_workspace_root(&cwd.to_string_lossy()).expect("规范化目录");
    let meta = runtime
        .pty_manager()
        .create_session(CreateSessionOptions {
            session_id: Some(session_id.to_owned()),
            role: TerminalRole::Agent,
            shell,
            cwd: canonical.into(),
            cols: Some(100),
            rows: Some(30),
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        })
        .expect("创建 Agent PTY 失败");
    meta.terminal_id
}

#[derive(Default)]
struct RecordingStreamSink {
    events: Mutex<Vec<TerminalStreamEventDto>>,
    notify: Notify,
}

impl RecordingStreamSink {
    fn snapshot(&self) -> Vec<TerminalStreamEventDto> {
        self.events.lock().expect("流记录锁中毒").clone()
    }
}

impl TerminalStreamSink for RecordingStreamSink {
    fn send(&self, event: TerminalStreamEventDto) -> Result<(), String> {
        self.events.lock().expect("流记录锁中毒").push(event);
        self.notify.notify_waiters();
        Ok(())
    }
}

#[derive(Default)]
struct RecordingRegistrySink {
    events: Mutex<Vec<TerminalRegistryEventDto>>,
    notify: Notify,
}

impl RecordingRegistrySink {
    fn snapshot(&self) -> Vec<TerminalRegistryEventDto> {
        self.events.lock().expect("注册表记录锁中毒").clone()
    }

    async fn wait_for<F>(&self, timeout: Duration, mut pred: F) -> TerminalRegistryEventDto
    where
        F: FnMut(&TerminalRegistryEventDto) -> bool,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(found) = self.snapshot().into_iter().find(|ev| pred(ev)) {
                return found;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("等待注册表事件超时");
        }
    }
}

impl TerminalRegistrySink for RecordingRegistrySink {
    fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String> {
        self.events.lock().expect("注册表记录锁中毒").push(event);
        self.notify.notify_waiters();
        Ok(())
    }
}

#[tokio::test]
async fn terminal_create_enforces_user_role_validates_cwd_and_inherits_session_workspace() {
    let (tmp, runtime) = build_runtime("create-validate");
    let ws = tmp.workspace("ws-a");
    let file_path = ws.join("not-a-dir.txt");
    fs::write(&file_path, "hello").expect("写文件失败");
    let missing = ws.join("missing-dir");

    // 非法 cwd、0 尺寸、空白或不存在的 sessionId 必须被拒绝且不泄露任何存活 PTY。
    for bad_cwd in [
        "",
        "   ",
        "relative/dir",
        "/tmp/bad\0cwd",
        "/tmp/bad\ncwd",
        file_path.to_str().expect("UTF-8"),
        missing.to_str().expect("UTF-8"),
    ] {
        let err = runtime
            .terminal_create(TerminalCreateInput {
                cwd: Some(bad_cwd.to_owned()),
                ..TerminalCreateInput::default()
            })
            .await
            .expect_err(&format!("非法 cwd `{bad_cwd}` 必须被拒绝"));
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    for bad_input in [
        TerminalCreateInput {
            cols: Some(0),
            ..TerminalCreateInput::default()
        },
        TerminalCreateInput {
            rows: Some(0),
            ..TerminalCreateInput::default()
        },
        TerminalCreateInput {
            session_id: Some("   ".into()),
            ..TerminalCreateInput::default()
        },
        TerminalCreateInput {
            session_id: Some("sess-does-not-exist".into()),
            ..TerminalCreateInput::default()
        },
    ] {
        let err = runtime
            .terminal_create(bad_input)
            .await
            .expect_err("非法尺寸或缺失会话必须返回错误");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert!(
        runtime
            .terminal_list_sessions(TerminalListInput::default())
            .unwrap()
            .is_empty()
    );

    // 绑定工作区的会话省略 cwd 时继承其规范化 workspace_root 且固定 role = User。
    seed_session(&runtime, "sess-ws", Some(&ws)).await;
    let bound = runtime
        .terminal_create(TerminalCreateInput {
            session_id: Some("sess-ws".into()),
            cwd: None,
            cols: Some(90),
            rows: Some(25),
        })
        .await
        .expect("继承工作区创建 User 终端应成功");
    assert_eq!(bound.role, TerminalRoleDto::User);
    assert_eq!(bound.session_id.as_deref(), Some("sess-ws"));
    assert_eq!(bound.cols, 90);
    assert_eq!(bound.rows, 25);
    let expected_ws = workspace_sandbox::canonicalize_workspace_root(&ws.to_string_lossy())
        .expect("规范化工作区");
    assert!(!bound.cwd.starts_with(r"\\?\"));
    assert!(
        workspace_sandbox::workspace_roots_equivalent(
            Path::new(&bound.cwd),
            Path::new(&expected_ws)
        ),
        "bound.cwd={} 应等价于规范化工作区 {}",
        bound.cwd,
        expected_ws
    );

    // 全局终端省略 sessionId 与 cwd 时回退宿主默认目录。
    let global = runtime
        .terminal_create(TerminalCreateInput::default())
        .await
        .expect("创建全局 User 终端应成功");
    assert_eq!(global.role, TerminalRoleDto::User);
    assert_eq!(global.session_id, None);
    assert!(Path::new(&global.cwd).is_dir());

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_attach_enforces_strict_seq_order_and_write_resize_close_boundaries() {
    let (tmp, runtime) = build_runtime("attach-io");
    let ws = tmp.workspace("ws-io");

    let reg_sink = Arc::new(RecordingRegistrySink::default());
    let initial = runtime
        .terminal_watch_status(Arc::clone(&reg_sink) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("订阅状态应成功");
    assert!(initial.is_empty());

    let created = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(80),
            rows: Some(24),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("创建终端失败");
    reg_sink
        .wait_for(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Created { session }
                    if session.terminal_id == created.terminal_id
            )
        })
        .await;

    let stream_sink = Arc::new(RecordingStreamSink::default());
    let snapshot = runtime
        .terminal_attach(
            TerminalAttachInput {
                terminal_id: created.terminal_id.clone(),
            },
            Arc::clone(&stream_sink) as Arc<dyn TerminalStreamSink>,
        )
        .await
        .expect("attach 应成功");
    assert_eq!(snapshot.terminal_id, created.terminal_id);

    // 写入超过 16 KiB 被拒绝且不落盘。
    let oversized_err = runtime
        .terminal_write_input(TerminalWriteInput {
            terminal_id: created.terminal_id.clone(),
            data: "a".repeat(MAX_INPUT_WRITE_BYTES + 1),
        })
        .await
        .expect_err("超过 16 KiB 写键必须拒绝");
    assert_eq!(oversized_err.code, IpcErrorCode::InvalidInput);

    // 写入真实命令，核验后续所有推送事件 seq 严格大于 snapshot.seq 且单调递增。
    let marker = "T089_ATTACH_MARKER_OK";
    runtime
        .terminal_write_input(TerminalWriteInput {
            terminal_id: created.terminal_id.clone(),
            data: format!("echo {marker}\r"),
        })
        .await
        .expect("写键应成功");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let events = stream_sink.snapshot();
        let combined: String = events
            .iter()
            .filter_map(|ev| match ev {
                TerminalStreamEventDto::Data { data, .. } => Some(data.as_str()),
                TerminalStreamEventDto::Exited { .. } => None,
            })
            .collect();
        if combined.contains(marker) {
            let mut prev = snapshot.seq;
            for ev in &events {
                let seq = match ev {
                    TerminalStreamEventDto::Data { seq, .. }
                    | TerminalStreamEventDto::Exited { seq, .. } => *seq,
                };
                assert!(
                    seq > prev,
                    "流事件 seq ({seq}) 必须严格大于前序/快照 seq ({prev})"
                );
                prev = seq;
            }
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "等待终端输出 marker 超时，已收事件：{events:?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    // 调整尺寸并核验 0 行/列拒绝及注册表 Updated 推送。
    assert_eq!(
        runtime
            .terminal_resize(TerminalResizeInput {
                terminal_id: created.terminal_id.clone(),
                cols: 0,
                rows: 30,
            })
            .await
            .expect_err("cols == 0 必须拒绝")
            .code,
        IpcErrorCode::InvalidInput
    );
    runtime
        .terminal_resize(TerminalResizeInput {
            terminal_id: created.terminal_id.clone(),
            cols: 120,
            rows: 40,
        })
        .await
        .expect("resize 应成功");
    reg_sink
        .wait_for(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Updated { session }
                    if session.terminal_id == created.terminal_id
                        && session.cols == 120
                        && session.rows == 40
            )
        })
        .await;

    // 关闭终端后推送 Closed，再次写入/attach 返回 INVALID_INPUT。
    runtime
        .terminal_close(TerminalCloseInput {
            terminal_id: created.terminal_id.clone(),
        })
        .await
        .expect("close 应成功");
    reg_sink
        .wait_for(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Closed { terminal_id }
                    if terminal_id == &created.terminal_id
            )
        })
        .await;
    assert_eq!(
        runtime
            .terminal_write_input(TerminalWriteInput {
                terminal_id: created.terminal_id.clone(),
                data: "echo after-close\r".into(),
            })
            .await
            .expect_err("关闭后写键必须失败")
            .code,
        IpcErrorCode::InvalidInput
    );
    wait_arc_unique(
        &stream_sink,
        Duration::from_secs(3),
        "terminal_close 后 terminal_attach 转发任务必须退出并释放 sink",
    )
    .await;

    runtime.shutdown_terminals();
}

async fn wait_arc_unique<T>(arc: &Arc<T>, timeout: Duration, msg: &str) {
    let deadline = tokio::time::Instant::now() + timeout;
    while Arc::strong_count(arc) > 1 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{msg}（当前 strong_count={}）",
            Arc::strong_count(arc)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn attach_task_exits_and_releases_sink_after_natural_process_exit() {
    let (tmp, runtime) = build_runtime("attach-exit-release");
    let ws = tmp.workspace("ws-exit");

    let created = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(80),
            rows: Some(24),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("创建终端失败");

    let stream_sink = Arc::new(RecordingStreamSink::default());
    let _snapshot = runtime
        .terminal_attach(
            TerminalAttachInput {
                terminal_id: created.terminal_id.clone(),
            },
            Arc::clone(&stream_sink) as Arc<dyn TerminalStreamSink>,
        )
        .await
        .expect("attach 应成功");
    assert!(
        Arc::strong_count(&stream_sink) >= 2,
        "活跃终端 attach 后转发任务必须持有 stream_sink"
    );

    runtime
        .terminal_write_input(TerminalWriteInput {
            terminal_id: created.terminal_id.clone(),
            data: "exit\r".into(),
        })
        .await
        .expect("写入 exit 命令失败");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if stream_sink
            .snapshot()
            .iter()
            .any(|ev| matches!(ev, TerminalStreamEventDto::Exited { .. }))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "自然退出后必须经 terminal_attach 收到 Exited 事件"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    wait_arc_unique(
        &stream_sink,
        Duration::from_secs(3),
        "终端自然退出后 terminal_attach 转发任务必须退出并释放 sink",
    )
    .await;

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_list_sessions_strictly_isolates_other_sessions() {
    let (tmp, runtime) = build_runtime("list-isolation");
    let ws = tmp.workspace("ws-iso");
    seed_session(&runtime, "sess-1", Some(&ws)).await;
    seed_session(&runtime, "sess-2", Some(&ws)).await;

    let agent_s1 = spawn_agent_pty(&runtime, "sess-1", &ws);
    let agent_s2 = spawn_agent_pty(&runtime, "sess-2", &ws);
    let user_s1 = runtime
        .terminal_create(TerminalCreateInput {
            session_id: Some("sess-1".into()),
            cwd: Some(ws.to_string_lossy().into_owned()),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("建 s1 用户终端")
        .terminal_id;
    let user_s2 = runtime
        .terminal_create(TerminalCreateInput {
            session_id: Some("sess-2".into()),
            cwd: Some(ws.to_string_lossy().into_owned()),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("建 s2 用户终端")
        .terminal_id;
    let user_global = runtime
        .terminal_create(TerminalCreateInput {
            session_id: None,
            cwd: Some(ws.to_string_lossy().into_owned()),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("建全局用户终端")
        .terminal_id;

    let s1_ids: Vec<String> = runtime
        .terminal_list_sessions(TerminalListInput {
            session_id: Some("sess-1".into()),
        })
        .expect("列举 sess-1")
        .into_iter()
        .map(|s| s.terminal_id)
        .collect();
    assert!(s1_ids.contains(&agent_s1));
    assert!(s1_ids.contains(&user_s1));
    assert!(s1_ids.contains(&user_global));
    assert!(
        !s1_ids.contains(&agent_s2) && !s1_ids.contains(&user_s2),
        "sess-1 列表绝不能泄露 sess-2 终端：{s1_ids:?}"
    );

    let all = runtime
        .terminal_list_sessions(TerminalListInput { session_id: None })
        .expect("列举全部");
    assert_eq!(all.len(), 5);

    assert_eq!(
        runtime
            .terminal_list_sessions(TerminalListInput {
                session_id: Some("  ".into()),
            })
            .expect_err("空白 sessionId 必须拒绝")
            .code,
        IpcErrorCode::InvalidInput
    );

    runtime.shutdown_terminals();
}

async fn seed_rewind_anchor(runtime: &ChatRuntime, session_id: &str) {
    runtime
        .storage()
        .append_messages(
            session_id,
            &[StoredMessage {
                id: format!("{session_id}:msg:0"),
                session_id: session_id.into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "检查工作区".into(),
                    }],
                },
                created_at_ms: now_unix_ms(),
            }],
        )
        .await
        .expect("写入锚点消息失败");
}

#[tokio::test]
async fn rewind_delete_and_workspace_change_clean_up_ptys_per_adr_0026() {
    let (tmp, runtime) = build_runtime("lifecycle-cleanups");
    let ws_a = tmp.workspace("ws-a");
    let ws_b = tmp.workspace("ws-b");
    seed_session(&runtime, "sess-main", Some(&ws_a)).await;
    seed_session(&runtime, "sess-other", Some(&ws_a)).await;
    seed_rewind_anchor(&runtime, "sess-main").await;

    let reg_sink = Arc::new(RecordingRegistrySink::default());
    let _ = runtime
        .terminal_watch_status(Arc::clone(&reg_sink) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("订阅状态失败");

    // 1. rewind_session：终止本会话 Agent PTY，保留本会话 User PTY、全局 User PTY 及其他会话 Agent PTY。
    let agent_before_rewind = spawn_agent_pty(&runtime, "sess-main", &ws_a);
    let agent_other = spawn_agent_pty(&runtime, "sess-other", &ws_a);
    let user_bound = runtime
        .terminal_create(TerminalCreateInput {
            session_id: Some("sess-main".into()),
            cwd: Some(ws_a.to_string_lossy().into_owned()),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("建会话 User PTY")
        .terminal_id;
    let user_global = runtime
        .terminal_create(TerminalCreateInput {
            session_id: None,
            cwd: Some(ws_a.to_string_lossy().into_owned()),
            ..TerminalCreateInput::default()
        })
        .await
        .expect("建全局 User PTY")
        .terminal_id;

    let _rewind = runtime
        .rewind_session(RewindSessionInput {
            session_id: "sess-main".into(),
            message_id: "sess-main:msg:0".into(),
        })
        .await
        .expect("rewind_session 应成功");

    let after_rewind: Vec<String> = runtime
        .terminal_list_sessions(TerminalListInput::default())
        .unwrap()
        .into_iter()
        .map(|s| s.terminal_id)
        .collect();
    assert!(
        !after_rewind.contains(&agent_before_rewind),
        "rewind_session 必须终止本会话 Agent PTY"
    );
    assert!(after_rewind.contains(&user_bound));
    assert!(after_rewind.contains(&user_global));
    assert!(after_rewind.contains(&agent_other));

    // 2. set_session_workspace：重复设相同工作区保留 Agent PTY；切换工作区或清空工作区终止旧 Agent PTY。
    let agent_ws_a = spawn_agent_pty(&runtime, "sess-main", &ws_a);
    let _same = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: "sess-main".into(),
            workspace_root: Some(ws_a.to_string_lossy().into_owned()),
        })
        .await
        .expect("设置等价工作区应成功");
    assert!(
        runtime.pty_manager().get_session_meta(&agent_ws_a).is_ok(),
        "重复设置等价工作区不得误杀现有 Agent PTY"
    );

    let _switched = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: "sess-main".into(),
            workspace_root: Some(ws_b.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换工作区至 ws-b 应成功");
    assert!(
        runtime.pty_manager().get_session_meta(&agent_ws_a).is_err(),
        "切换工作区后必须关闭旧工作区 Agent PTY"
    );
    assert!(
        runtime.pty_manager().get_session_meta(&user_bound).is_ok(),
        "切换工作区不得强杀用户 User PTY"
    );

    let agent_ws_b = spawn_agent_pty(&runtime, "sess-main", &ws_b);
    let _cleared = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: "sess-main".into(),
            workspace_root: None,
        })
        .await
        .expect("清空工作区应成功");
    assert!(
        runtime.pty_manager().get_session_meta(&agent_ws_b).is_err(),
        "清空工作区后必须关闭会话 Agent PTY"
    );

    // 3. delete_session：终止本会话 Agent PTY，并将绑定本会话的 User PTY 解绑为全局（推送 Updated，不杀进程）。
    let agent_before_delete = spawn_agent_pty(&runtime, "sess-main", &ws_b);
    let ack = runtime
        .delete_session(SessionIdInput {
            session_id: "sess-main".into(),
        })
        .await
        .expect("delete_session 应成功");
    assert!(ack.deleted);

    assert!(
        runtime
            .pty_manager()
            .get_session_meta(&agent_before_delete)
            .is_err(),
        "delete_session 必须终止本会话 Agent PTY"
    );
    let unbound_meta = runtime
        .pty_manager()
        .get_session_meta(&user_bound)
        .expect("delete_session 必须保留绑定该会话的 User PTY 存活");
    assert_eq!(
        unbound_meta.session_id, None,
        "delete_session 必须将绑定该会话的 User PTY 解绑为全局"
    );
    reg_sink
        .wait_for(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Updated { session }
                    if session.terminal_id == user_bound && session.session_id.is_none()
            )
        })
        .await;

    // 4. shutdown_terminals：回收剩余所有活跃 PTY，并中止全部 terminal_watch_status 后台监听任务。
    assert!(
        Arc::strong_count(&reg_sink) >= 2,
        "shutdown_terminals 前状态监听任务必须处于运行态并持有 reg_sink"
    );
    runtime.shutdown_terminals();
    assert!(
        runtime
            .terminal_list_sessions(TerminalListInput::default())
            .unwrap()
            .is_empty()
    );
    wait_arc_unique(
        &reg_sink,
        Duration::from_secs(3),
        "shutdown_terminals 必须取消状态监听任务并释放 TerminalRegistrySink",
    )
    .await;
}

#[tokio::test]
async fn watch_status_pushes_awaiting_input_for_silent_running_command() {
    let (tmp, runtime) = build_runtime("awaiting-input");
    let ws = tmp.workspace("ws-await");
    seed_session(&runtime, "sess-await", Some(&ws)).await;

    let reg_sink = Arc::new(RecordingRegistrySink::default());
    let _ = runtime
        .terminal_watch_status(Arc::clone(&reg_sink) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("订阅状态失败");

    let agent_tid = spawn_agent_pty(&runtime, "sess-await", &ws);
    let pty = Arc::clone(runtime.pty_manager());
    let tid_run = agent_tid.clone();
    let cancel = CancelSource::new();
    let token = cancel.token();
    let sleep_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 6"
    } else {
        "sleep 6"
    };
    let run_handle = tokio::spawn(async move {
        let _ = pty
            .run_agent_command(&tid_run, sleep_cmd, Duration::from_secs(10), token, None)
            .await;
    });

    // 命令静默运行超过 3s 后，watcher 必须主动推送 awaitingInput: true 的 Updated 事件。
    let ev = reg_sink
        .wait_for(Duration::from_secs(10), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Updated { session }
                    if session.terminal_id == agent_tid
                        && matches!(session.command_state, TerminalCommandStateDto::Running { .. })
                        && session.awaiting_input
            )
        })
        .await;
    assert!(matches!(ev, TerminalRegistryEventDto::Updated { .. }));

    cancel.cancel();
    let _ = run_handle.await;
    runtime.shutdown_terminals();
}

struct BindingMockTool {
    terminal_id: String,
}

impl Tool for BindingMockTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "mock_pty_exec".to_owned(),
            description: "测试终端绑定流事件的模拟工具".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(agent_core::SessionAlwaysScope::ToolName)
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let tid = self.terminal_id.clone();
        Box::pin(async move {
            progress.bind_terminal(tid);
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: "pty-line-1\n".into(),
            });
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("exit_code: 0".into())],
                is_error: false,
            })
        })
    }
}

#[tokio::test]
async fn tool_progress_bind_terminal_emits_ordered_tool_terminal_bound_and_never_exposes_write_input_tool()
 {
    let (base_url, _recorded) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu-pty-1", "mock_pty_exec", json!({})),
        anthropic_sse_text("已完成终端执行"),
    ])
    .await;

    let (tmp, base_runtime) = build_runtime("tool-terminal-bound");
    let runtime = Arc::new(base_runtime.with_tools(vec![Arc::new(BindingMockTool {
        terminal_id: "term_42".into(),
    })]));

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-term-test".into(),
            name: "Anthropic Mock".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: Some(agent_core::SecretString::new("sk-ant-term-test-key")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
            model_context_windows: Default::default(),
        })
        .await
        .expect("保存测试配置失败");

    // 核验内置工作区工具清单绝不向 Agent 暴露自由写键工具 terminal_write_input。
    let ws = tmp.workspace("ws-tools");
    let ws_str = ws.to_string_lossy().into_owned();
    let (ws_tools, _) = agent_runtime::build_workspace_tools_and_engine(&ws_str, &[], None)
        .expect("装配工作区工具失败");
    assert!(
        ws_tools
            .iter()
            .all(|t| t.definition().name != "terminal_write_input"),
        "Agent 工具清单严禁注册 terminal_write_input"
    );

    let (sink, captured) = capture_channel(Some(Arc::clone(&runtime)));
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "运行模拟终端工具".into(),
                workspace_root: None,
            },
            sink,
        )
        .await
        .expect("发起对话失败");
    handle.await.expect("后台轮次任务失败");
    let events = captured.wait_finished().await;

    let started_pos = events
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu-pty-1"))
        .expect("应包含 tool_call_started");
    let bound_pos = events
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ToolTerminalBound {
                    step_index: 0,
                    tool_use_id,
                    terminal_id,
                } if tool_use_id == "tu-pty-1" && terminal_id == "term_42"
            )
        })
        .expect(
            "应包含 tool_terminal_bound { stepIndex: 0, toolUseId: tu-pty-1, terminalId: term_42 }",
        );
    let delta_pos = events
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolOutputDelta { tool_use_id, text, .. } if tool_use_id == "tu-pty-1" && text.contains("pty-line-1")))
        .expect("应包含 tool_output_delta");
    let finished_pos = events
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "tu-pty-1"))
        .expect("应包含 tool_call_finished");

    assert!(
        started_pos < bound_pos && bound_pos < delta_pos && delta_pos < finished_pos,
        "事件序必须满足 started({started_pos}) < bound({bound_pos}) < delta({delta_pos}) < finished({finished_pos})"
    );
}
