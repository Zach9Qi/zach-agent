//! T-093（ADR-0026）无头运行时全局用户终端编排、状态通道、`seq` 原子订阅、
//! 会话操作隔离保护（删除/切工作区/回退均不影响全局用户终端）与流式 SGR 脱敏集成测试。

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, ContentBlock, CoreError, Message, Role, SessionRecord, StoredMessage,
    Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolOutputChannel, ToolOutputDelta,
    ToolProgress, ToolResultContent, now_unix_ms,
};
use agent_runtime::{
    ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode, ProtocolKindDto,
    ProviderPresetIdDto, RewindSessionInput, SaveProviderProfileInput, SendMessageInput,
    SessionIdInput, SetSessionWorkspaceInput, TerminalAttachInput, TerminalCloseInput,
    TerminalCreateInput, TerminalRegistryEventDto, TerminalRegistrySink, TerminalResizeInput,
    TerminalStreamEventDto, TerminalStreamSink, TerminalWriteInput,
};
#[cfg(windows)]
use agent_runtime::{SetTerminalShellInput, TerminalShellPreferenceDto};
use serde_json::json;
use terminal_pty::MAX_INPUT_WRITE_BYTES;
use tokio::sync::Notify;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

async fn build_runtime(tag: &str) -> (TempDir, ChatRuntime) {
    let tmp = TempDir::created("term-orch", tag, Some("config"));
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-term-orch-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造测试 ChatRuntime 失败");
    #[cfg(windows)]
    {
        runtime
            .set_terminal_shell(SetTerminalShellInput {
                shell: Some(TerminalShellPreferenceDto::WindowsPowerShell),
            })
            .await
            .expect("配置 Windows 测试 shell 失败");
    }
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
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .expect("创建测试会话失败");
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
async fn terminal_create_validates_cwd_and_dimensions_and_creates_global_user_terminals() {
    let (tmp, runtime) = build_runtime("create-validate").await;
    let ws = tmp.workspace("ws-a");
    let file_path = ws.join("not-a-dir.txt");
    fs::write(&file_path, "hello").expect("写文件失败");
    let missing = ws.join("missing-dir");

    // 非法 cwd 与 0 尺寸必须被拒绝且不泄露任何存活 PTY。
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
    ] {
        let err = runtime
            .terminal_create(bad_input)
            .await
            .expect_err("非法尺寸必须返回错误");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());

    // 显式传入有效目录时规范化并剥离 Windows `\\?\` 前缀。
    let explicit = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(90),
            rows: Some(25),
        })
        .await
        .expect("显式目录创建全局用户终端应成功");
    assert_eq!(explicit.cols, 90);
    assert_eq!(explicit.rows, 25);
    let expected_ws = workspace_sandbox::canonicalize_workspace_root(&ws.to_string_lossy())
        .expect("规范化工作区");
    assert!(!explicit.cwd.starts_with(r"\\?\"));
    assert!(
        workspace_sandbox::workspace_roots_equivalent(
            Path::new(&explicit.cwd),
            Path::new(&expected_ws)
        ),
        "explicit.cwd={} 应等价于规范化工作区 {}",
        explicit.cwd,
        expected_ws
    );

    // 省略 cwd 时回退宿主默认目录。
    let default_dir = runtime
        .terminal_create(TerminalCreateInput::default())
        .await
        .expect("创建默认目录全局用户终端应成功");
    assert!(Path::new(&default_dir.cwd).is_dir());
    assert_eq!(runtime.terminal_list_sessions().unwrap().len(), 2);

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_attach_enforces_strict_seq_order_and_write_resize_close_boundaries() {
    let (tmp, runtime) = build_runtime("attach-io").await;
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

    // 写入超过 16 KiB 被拒绝。
    let oversized_err = runtime
        .terminal_write_input(TerminalWriteInput {
            terminal_id: created.terminal_id.clone(),
            data: "a".repeat(MAX_INPUT_WRITE_BYTES + 1),
        })
        .await
        .expect_err("超过 16 KiB 写键必须拒绝");
    assert_eq!(oversized_err.code, IpcErrorCode::InvalidInput);

    // 写入真实命令，核验后续所有推送事件 seq 严格大于 snapshot.seq 且单调递增。
    let marker = "T093_ATTACH_MARKER_OK";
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
                    "seq 必须严格单调大于 snapshot.seq：prev={prev}, seq={seq}"
                );
                prev = seq;
            }
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "等待回显 {marker} 超时：{combined:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // resize 0 行/列拒绝，合法尺寸成功。
    let bad_resize = runtime
        .terminal_resize(TerminalResizeInput {
            terminal_id: created.terminal_id.clone(),
            cols: 0,
            rows: 30,
        })
        .await
        .expect_err("0 列 resize 必须拒绝");
    assert_eq!(bad_resize.code, IpcErrorCode::InvalidInput);
    runtime
        .terminal_resize(TerminalResizeInput {
            terminal_id: created.terminal_id.clone(),
            cols: 120,
            rows: 40,
        })
        .await
        .expect("合法 resize 应成功");

    // close 触发注册表 Closed 并从列表移除。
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
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn global_user_terminals_survive_session_delete_workspace_change_and_rewind() {
    let (tmp, runtime) = build_runtime("global-survive").await;
    let ws_a = tmp.workspace("ws-a");
    let ws_b = tmp.workspace("ws-b");
    seed_session(&runtime, "sess-1", Some(&ws_a)).await;
    runtime
        .storage()
        .append_messages(
            "sess-1",
            &[StoredMessage {
                id: "msg-u1".into(),
                session_id: "sess-1".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "hello".into(),
                    }],
                },
                created_at_ms: now_unix_ms(),
            }],
        )
        .await
        .expect("写入用户消息失败");

    let t1 = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws_a.to_string_lossy().into_owned()),
            cols: Some(90),
            rows: Some(25),
        })
        .await
        .expect("创建终端 1 失败");
    let t2 = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws_b.to_string_lossy().into_owned()),
            cols: Some(90),
            rows: Some(25),
        })
        .await
        .expect("创建终端 2 失败");

    // 1. 切换会话工作区不影响全局用户终端
    runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: "sess-1".into(),
            workspace_root: Some(ws_b.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换工作区失败");
    assert_eq!(runtime.terminal_list_sessions().unwrap().len(), 2);

    // 2. 回退会话不影响全局用户终端
    runtime
        .rewind_session(RewindSessionInput {
            session_id: "sess-1".into(),
            message_id: "msg-u1".into(),
        })
        .await
        .expect("回退会话失败");
    assert_eq!(runtime.terminal_list_sessions().unwrap().len(), 2);

    // 3. 删除会话不影响全局用户终端
    let del = runtime
        .delete_session(SessionIdInput {
            session_id: "sess-1".into(),
        })
        .await
        .expect("删除会话失败");
    assert!(del.deleted);
    let ids: Vec<String> = runtime
        .terminal_list_sessions()
        .unwrap()
        .into_iter()
        .map(|s| s.terminal_id)
        .collect();
    assert!(ids.contains(&t1.terminal_id) && ids.contains(&t2.terminal_id));

    // 4. shutdown_terminals 一次性回收全部全局用户终端
    runtime.shutdown_terminals();
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());
}

struct SgrStreamingMockTool;

impl Tool for SgrStreamingMockTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "mock_sgr_tool".into(),
            description: "测试带安全 SGR 与跨 SGR 拆分凭据的流式输出".into(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async move {
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: "\x1b[32mPASS\x1b[0m unit_ok\nBearer \x1b[31msk-ant-\x1b[0mapi03-STREAMSECRET123456\n".into(),
            });
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("PASS unit_ok".into())],
                is_error: false,
                display_text: Some("\x1b[32mPASS\x1b[0m unit_ok".into()),
            })
        })
    }
}

#[tokio::test]
async fn streaming_tool_sgr_deltas_preserve_clean_color_and_redact_split_secrets() {
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu_sgr", "mock_sgr_tool", json!({})),
        anthropic_sse_text("完成"),
    ])
    .await;

    let tmp = TempDir::created("term-orch", "sgr-stream", Some("config"));
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-sgr-stream-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造运行时失败")
        .with_tools(vec![Arc::new(SgrStreamingMockTool) as Arc<dyn Tool>]);
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-sgr".into(),
            name: "Anthropic SGR".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some("sk-ant-sgr-test-key".into()),
            clear_api_key: false,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            model_overrides: Default::default(),
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("保存测试连接配置失败");

    let (ch, stream) = capture_channel(None);
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行彩色流式工具".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("发起对话失败");
    stream.wait_finished().await;

    let delta_text: String = stream
        .snapshot()
        .into_iter()
        .filter_map(|env| match env.event {
            ChatStreamEvent::ToolOutputDelta { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(
        delta_text.contains("\x1b[32mPASS\x1b[0m unit_ok\n"),
        "安全行应保留 SGR 绿色：{delta_text:?}"
    );
    assert!(
        !delta_text.contains("STREAMSECRET") && delta_text.contains("[REDACTED]"),
        "跨 SGR 拆分的敏感凭据行必须脱敏：{delta_text:?}"
    );
}

async fn wait_arc_exclusive<T>(arc: &Arc<T>, timeout: Duration, label: &str) {
    let deadline = tokio::time::Instant::now() + timeout;
    while Arc::strong_count(arc) > 1 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label} 未在限定时间内退出释放引用，当前 strong_count={}",
            Arc::strong_count(arc)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn terminal_watch_status_replaces_previous_watcher_and_shutdown_stops_attach_forwarder() {
    let (tmp, runtime) = build_runtime("watch-replace-shutdown").await;
    let ws = tmp.workspace("ws-watch");

    // 1. 连续两次调用 terminal_watch_status：第一代 watcher 必须立即退出释放 sink1，不再转发后续事件。
    let sink1 = Arc::new(RecordingRegistrySink::default());
    let _ = runtime
        .terminal_watch_status(Arc::clone(&sink1) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("第一次订阅状态应成功");
    assert_eq!(Arc::strong_count(&sink1), 2);

    let sink2 = Arc::new(RecordingRegistrySink::default());
    let _ = runtime
        .terminal_watch_status(Arc::clone(&sink2) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("第二次订阅状态应成功");
    wait_arc_exclusive(
        &sink1,
        Duration::from_secs(5),
        "第一代 terminal_watch_status watcher",
    )
    .await;

    let created = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(80),
            rows: Some(24),
        })
        .await
        .expect("创建终端失败");
    sink2
        .wait_for(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Created { session }
                    if session.terminal_id == created.terminal_id
            )
        })
        .await;
    assert!(
        sink1.snapshot().is_empty(),
        "被替换的第一代 watcher 不得再收到后续注册表事件：{:?}",
        sink1.snapshot()
    );

    // 2. terminal_attach 建立转发任务后，shutdown_terminals 必须同时终止 attach 转发任务与当前 watcher。
    let stream_sink = Arc::new(RecordingStreamSink::default());
    let _snap = runtime
        .terminal_attach(
            TerminalAttachInput {
                terminal_id: created.terminal_id.clone(),
            },
            Arc::clone(&stream_sink) as Arc<dyn TerminalStreamSink>,
        )
        .await
        .expect("attach 应成功");
    assert_eq!(Arc::strong_count(&stream_sink), 2);

    runtime.shutdown_terminals();
    wait_arc_exclusive(
        &stream_sink,
        Duration::from_secs(5),
        "terminal_attach 转发任务",
    )
    .await;
    wait_arc_exclusive(
        &sink2,
        Duration::from_secs(5),
        "第二代 terminal_watch_status watcher",
    )
    .await;
}
