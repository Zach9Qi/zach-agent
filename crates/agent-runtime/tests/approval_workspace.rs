//! T-023 集成测试：按会话工作区绑定、TOCTOU 独占槽位、内置工具与审批策略闭环、
//! 多会话/过期 `runId` 防碰撞、并发 `"always"`/`"deny"` 互斥及安全前缀词法复检。

use std::collections::VecDeque;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, RiskLevel, SecretString, SessionAlwaysScope, SessionRecord,
    Storage, StoredMessage, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
    ToolProgress, ToolResultContent, TraceEntry,
};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, CancelRunInput, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent,
    CustomConnectionDto, CustomPolicyRuleDto, DEFAULT_DENIED_PATH_PATTERNS, InMemoryStorage,
    IpcErrorCode, PolicyEffectKindDto, ProtocolKindDto, ProviderPresetIdDto, ResolveApprovalInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput,
    SessionApprovalHook, SessionIdInput, SetSessionWorkspaceInput, SetTerminalShellInput,
    TerminalShellPreferenceDto, WorkspaceBoundaryDto, build_workspace_tools_and_engine,
    build_workspace_tools_and_engine_with_policy,
};
use approval_policy::{PolicyEffect, PolicyRule, RuleMatcher, ShellSyntax, WorkspaceBoundary};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tool_terminal::{ResolvedShell, ShellKind};

use agent_runtime::StreamSink;

use super::common::{
    CallbackSink, MOCK_WIN_GIT_BIN_BASH, MemoryDriver, MockShellProbe, TempDir,
    TestCredentialStore, no_proxy_client,
};

const TEST_PROFILE_NAME: &str = "Anthropic";
const TEST_MODEL: &str = "claude-sonnet-4-5";

fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("t023", tag, Some("cfg"))
}

async fn read_http_request(socket: &mut TcpStream) -> Value {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求头失败");
        assert!(n > 0, "客户端提前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 请求头非 UTF-8");
    let mut content_len = 0usize;
    for line in head.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "请求体未发完即断开");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    serde_json::from_str(&body).expect("Anthropic 请求体应为合法 JSON")
}

async fn spawn_sse_server(responses: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定 mock server 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取监听地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(responses)));

    tokio::spawn(async move {
        loop {
            let next = { queue.lock().await.pop_front() };
            let Some(sse) = next else { break };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let req = read_http_request(&mut socket).await;
                rec.lock().expect("锁中毒").push(req);
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                let _ = socket.write_all(raw.as_bytes()).await;
            });
        }
    });

    (base_url, recorded)
}

fn sse_text_turn(text: &str) -> String {
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_t\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":3}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        delta = delta
    )
}

fn sse_tool_use_turn(tool_use_id: &str, tool_name: &str, input: Value) -> String {
    let start = json!({
        "type": "content_block_start",
        "index": 0,
        "content_block": {
            "type": "tool_use",
            "id": tool_use_id,
            "name": tool_name,
            "input": {}
        }
    });
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": {
            "type": "input_json_delta",
            "partial_json": input.to_string()
        }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_u\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":8,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {start}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":4}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        start = start,
        delta = delta
    )
}

struct StreamCapture {
    events: Arc<Mutex<Vec<ChatStreamEnvelope>>>,
    approval_notify: Arc<Notify>,
    finished_notify: Arc<Notify>,
    finished_flag: Arc<AtomicBool>,
}

impl StreamCapture {
    fn snapshot(&self) -> Vec<ChatStreamEnvelope> {
        self.events.lock().expect("锁中毒").clone()
    }

    async fn wait_for_approval(&self, expected_count: usize) -> ChatStreamEnvelope {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.approval_notify.notified();
            {
                let guard = self.events.lock().expect("锁中毒");
                let approvals: Vec<&ChatStreamEnvelope> = guard
                    .iter()
                    .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
                    .collect();
                if approvals.len() >= expected_count {
                    return approvals[expected_count - 1].clone();
                }
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("等待 approval_requested 事件超时");
        }
    }

    async fn wait_finished(&self) -> Vec<ChatStreamEnvelope> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let notified = self.finished_notify.notified();
            if self.finished_flag.load(Ordering::SeqCst) {
                return self.snapshot();
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("等待 run_finished 事件超时");
        }
    }
}

fn capture_channel() -> (Arc<dyn StreamSink>, StreamCapture) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let approval_notify = Arc::new(Notify::new());
    let finished_notify = Arc::new(Notify::new());
    let finished_flag = Arc::new(AtomicBool::new(false));

    let ev_c = Arc::clone(&events);
    let app_c = Arc::clone(&approval_notify);
    let fin_c = Arc::clone(&finished_notify);
    let fin_f = Arc::clone(&finished_flag);

    let sink: Arc<dyn StreamSink> = Arc::new(CallbackSink(move |env: ChatStreamEnvelope| {
        let is_approval = matches!(env.event, ChatStreamEvent::ApprovalRequested { .. });
        let is_finished = matches!(env.event, ChatStreamEvent::RunFinished { .. });
        ev_c.lock().expect("锁中毒").push(env);
        if is_approval {
            app_c.notify_waiters();
        }
        if is_finished {
            fin_f.store(true, Ordering::SeqCst);
            fin_c.notify_waiters();
        }
        Ok(())
    }));

    (
        sink,
        StreamCapture {
            events,
            approval_notify,
            finished_notify,
            finished_flag,
        },
    )
}

async fn make_configured_runtime(
    tmp: &TempDir,
    base_url: String,
    storage: Option<Arc<dyn Storage>>,
    extra_rules: Vec<PolicyRule>,
) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t023-test",
        driver,
    ));
    let mut rt = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_policy_rules(extra_rules);
    if let Some(s) = storage {
        rt = rt.with_storage(s);
    }
    let rt = Arc::new(rt);
    rt.save_provider_profile(SaveProviderProfileInput {
        id: "mock-anthropic".into(),
        name: TEST_PROFILE_NAME.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url,
            auth_mode: Some(AuthModeDto::ApiKey),
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: Vec::new(),
        custom_models: vec![TEST_MODEL.into()],
        api_key: Some(SecretString::new("sk-ant-t023-test-key-0001")),
        clear_api_key: false,
        activate: Some(true),
        preferred_model: Some(TEST_MODEL.into()),
    })
    .await
    .expect("保存测试连接配置失败");
    rt
}

async fn configure_ask_for_mutating_tools(runtime: &ChatRuntime) {
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                file_read: BuiltinToolPolicyActionDto::Allow,
                file_list: BuiltinToolPolicyActionDto::Allow,
                file_write: BuiltinToolPolicyActionDto::Ask,
                file_edit: BuiltinToolPolicyActionDto::Ask,
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
            },
            custom_rules: Vec::new(),
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        })
        .await
        .expect("配置 ask 测试策略失败");
}

struct GatedWorkspaceStorage {
    inner: InMemoryStorage,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Storage for GatedWorkspaceStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        self.inner.create_session(session)
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, entries)
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let inner = self.inner.clone();
        let sid = session_id.to_owned();
        let ws = workspace_root.map(str::to_owned);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            inner.update_session_workspace(&sid, ws.as_deref()).await
        })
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

    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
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
async fn unbound_session_has_no_builtin_tools_and_deleted_workspace_returns_invalid_workspace() {
    let tmp = temp_dir("unbound-and-deleted");
    let (base_url, recorded) = spawn_sse_server(vec![
        sse_tool_use_turn("call_ghost", "file_read", json!({ "path": "README.md" })),
        sse_text_turn("无法读取未注册工具"),
    ])
    .await;
    let storage: Arc<dyn Storage> = Arc::new(InMemoryStorage::new());
    let runtime = make_configured_runtime(&tmp, base_url, Some(storage), Vec::new()).await;

    // 1. 未绑定工作区会话：不向模型暴露 file_* / terminal_exec 工具，幻觉调用返回 is_error: true。
    let (ch, stream) = capture_channel();
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "纯对话测试".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect("未绑定工作区纯对话应启动成功");
    assert_eq!(ack.workspace_root, None);
    let events = stream.wait_finished().await;
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { output, .. } if output.is_error
    )));
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    {
        let reqs = recorded.lock().expect("锁中毒");
        assert!(
            reqs[0].get("tools").is_none()
                || reqs[0]["tools"].as_array().is_some_and(Vec::is_empty),
            "未绑定工作区会话不得向模型暴露内置工具：{:?}",
            reqs[0].get("tools")
        );
    }

    // 2. 已有会话在 send_message 传 workspaceRoot 必须被拒（INVALID_INPUT）。
    let (ch_bad, _) = capture_channel();
    let ws = tmp.subdir("ws_ok");
    let bad_send = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id.clone()),
                content: "hi".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_bad,
        )
        .await
        .expect_err("已有会话传 workspaceRoot 必须拒绝");
    assert_eq!(bad_send.code, IpcErrorCode::InvalidInput);

    // 3. 绑定工作区后删除目录：send_message 同步返回 INVALID_WORKSPACE 且不占锁。
    let before = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取详情失败");
    let bound = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack.session_id.clone(),
            workspace_root: Some(ws.to_string_lossy().into_owned()),
        })
        .await
        .expect("绑定有效目录应成功");
    assert!(bound.workspace_root.is_some());
    assert_eq!(
        bound.updated_at_ms, before.session.updated_at_ms,
        "绑定工作区不得改写 updatedAtMs"
    );

    fs::remove_dir_all(&ws).expect("删除工作区目录失败");
    let (ch_deleted, stream_deleted) = capture_channel();
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id.clone()),
                content: "继续对话".into(),
                workspace_root: None,
            },
            ch_deleted,
        )
        .await
        .expect_err("失效工作区必须在启动前返回 INVALID_WORKSPACE");
    assert_eq!(err.code, IpcErrorCode::InvalidWorkspace);
    assert!(!runtime.is_session_active(&ack.session_id));
    assert!(stream_deleted.snapshot().is_empty());

    // 4. 非法路径（相对路径/UNC/设备路径/不存在）在 set_session_workspace 与新建会话 send_message 均返回 INVALID_WORKSPACE。
    let sessions_before = runtime.list_sessions().await.expect("列举会话失败").len();
    let reqs_before = recorded.lock().expect("锁中毒").len();
    let missing_path = tmp
        .path
        .join("never_created_dir")
        .to_string_lossy()
        .into_owned();
    for bad in [
        ".",
        "relative/dir",
        r"\\server\share\x",
        r"\\.\PhysicalDrive0",
        missing_path.as_str(),
    ] {
        let ws_err = runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: ack.session_id.clone(),
                workspace_root: Some(bad.into()),
            })
            .await
            .expect_err(&format!(
                "set_session_workspace 非法工作区 `{bad}` 必须拒绝"
            ));
        assert_eq!(ws_err.code, IpcErrorCode::InvalidWorkspace);

        let (ch_new_bad, stream_new_bad) = capture_channel();
        let new_send_err = runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "带非法工作区新建会话".into(),
                    workspace_root: Some(bad.into()),
                },
                ch_new_bad,
            )
            .await
            .expect_err(&format!(
                "新建会话 send_message 非法工作区 `{bad}` 必须拒绝"
            ));
        assert_eq!(new_send_err.code, IpcErrorCode::InvalidWorkspace);
        assert!(stream_new_bad.snapshot().is_empty());
    }
    assert_eq!(
        runtime.list_sessions().await.expect("列举会话失败").len(),
        sessions_before,
        "新建会话携带非法 workspaceRoot 失败时不得创建残留会话"
    );
    assert_eq!(
        recorded.lock().expect("锁中毒").len(),
        reqs_before,
        "非法 workspaceRoot 须在调用上游模型前直接拦截"
    );

    // 5. 清除绑定后可恢复无工作区状态。
    let cleared = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack.session_id.clone(),
            workspace_root: None,
        })
        .await
        .expect("清除工作区应成功");
    assert_eq!(cleared.workspace_root, None);
}

#[tokio::test]
async fn updating_workspace_slot_blocks_concurrent_send_delete_and_workspace_change() {
    let tmp = temp_dir("toctou-ws");
    let ws1 = tmp.subdir("ws1");
    let ws2 = tmp.subdir("ws2");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedWorkspaceStorage {
        inner: InMemoryStorage::new(),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    });
    gated
        .create_session(SessionRecord {
            id: "sess-ws-lock".into(),
            title: "工作区互斥测试".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .expect("创建测试会话失败");

    let runtime = make_configured_runtime(
        &tmp,
        "http://127.0.0.1:9".into(),
        Some(gated as Arc<dyn Storage>),
        Vec::new(),
    )
    .await;

    let rt_bg = Arc::clone(&runtime);
    let ws1_str = ws1.to_string_lossy().into_owned();
    let update_task = tokio::spawn(async move {
        rt_bg
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: "sess-ws-lock".into(),
                workspace_root: Some(ws1_str),
            })
            .await
    });
    entered.notified().await;

    // 持 UpdatingWorkspace 槽位期间：并发 send_message、delete_session、二次 set_session_workspace 一律 RUN_ALREADY_ACTIVE。
    let (ch, _) = capture_channel();
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: Some("sess-ws-lock".into()),
                    content: "并发发送".into(),
                    workspace_root: None,
                },
                ch,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert_eq!(
        runtime
            .delete_session(SessionIdInput {
                session_id: "sess-ws-lock".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert_eq!(
        runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: "sess-ws-lock".into(),
                workspace_root: Some(ws2.to_string_lossy().into_owned()),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );

    release.notify_one();
    let updated = update_task
        .await
        .expect("等待工作区更新任务失败")
        .expect("放行后更新应成功");
    assert!(updated.workspace_root.is_some());
}

#[tokio::test]
async fn concurrent_sessions_colliding_tool_use_id_stale_run_id_and_always_deny_race() {
    let tmp = temp_dir("concurrency");
    let ws1 = tmp.subdir("s1_ws");
    let ws2 = tmp.subdir("s2_ws");

    // 2 个并发会话 S1 & S2 各需要 1 次 tool_use("call_1") + 1 次最终文本响应，外加 S2 第二轮复用 "call_1"。
    let (base_url_s1, _) = spawn_sse_server(vec![
        sse_tool_use_turn(
            "call_1",
            "file_write",
            json!({ "path": "from_s1.txt", "content": "s1" }),
        ),
        sse_text_turn("s1 done"),
    ])
    .await;
    let (base_url_s2, _) = spawn_sse_server(vec![
        sse_tool_use_turn(
            "call_1",
            "file_write",
            json!({ "path": "from_s2.txt", "content": "s2" }),
        ),
        sse_text_turn("s2 run1 done"),
        sse_tool_use_turn(
            "call_1",
            "file_write",
            json!({ "path": "from_s2_run2.txt", "content": "s2-2" }),
        ),
        sse_text_turn("s2 run2 done"),
    ])
    .await;

    // 共享同一 ChatRuntime：通过两次配置切换（每轮发送前快照）分别连到独立队列服务器，避免并发请求抢序。
    let runtime = make_configured_runtime(&tmp, base_url_s1, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    let (ch1, stream1) = capture_channel();
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "S1 写文件".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("S1 启动失败");
    let req1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &req1.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "call_1"
    ));

    // 运行中调用 set_session_workspace 必须返回 RUN_ALREADY_ACTIVE。
    assert_eq!(
        runtime
            .set_session_workspace(SetSessionWorkspaceInput {
                session_id: ack1.session_id.clone(),
                workspace_root: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );

    // 切换 base_url 给 S2（S1 已拿快照继续走 base_url_s1；跨端口改源须显式传新 apiKey）。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "mock-anthropic".into(),
            name: TEST_PROFILE_NAME.into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: base_url_s2,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![TEST_MODEL.into()],
            api_key: Some(SecretString::new("sk-ant-t023-test-key-0002")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some(TEST_MODEL.into()),
        })
        .await
        .expect("创建测试会话失败");

    let (ch2, stream2) = capture_channel();
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "S2 写文件".into(),
                workspace_root: Some(ws2.to_string_lossy().into_owned()),
            },
            ch2,
        )
        .await
        .expect("S2 启动失败");
    let _req2 = stream2.wait_for_approval(1).await;

    // 1. 仅放行 S2（匹配 S2 的 runId）：S2 恢复完成，S1 仍保持挂起。
    let res2 = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack2.session_id.clone(),
            run_id: ack2.run_id.clone(),
            tool_use_id: "call_1".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("放行 S2 应成功");
    assert!(res2.resolved);
    stream2.wait_finished().await;
    assert_eq!(
        fs::read_to_string(ws2.join("from_s2.txt")).expect("读取 s2 输出失败"),
        "s2"
    );
    assert!(
        runtime.is_session_active(&ack1.session_id),
        "S2 放行不得误唤醒 S1"
    );
    assert!(!ws1.join("from_s1.txt").exists());

    // 2. 用 S2 的过期 runId 携带 "always" 撞击 S2 复用 "call_1" 的新运行：返回 { resolved: false } 且不污染规则。
    let (ch2_b, stream2_b) = capture_channel();
    let ack2_b = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack2.session_id.clone()),
                content: "S2 第二轮".into(),
                workspace_root: None,
            },
            ch2_b,
        )
        .await
        .expect("S2 第二轮启动失败");
    let _req2_b = stream2_b.wait_for_approval(1).await;
    let stale_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack2.session_id.clone(),
            run_id: ack2.run_id.clone(), // 过期 runId
            tool_use_id: "call_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("过期 runId 应幂等返回 resolved: false");
    assert!(!stale_ack.resolved);
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack2.session_id),
        "过期 runId 绝不得污染 SessionApprovalStore"
    );
    assert!(
        runtime.is_session_active(&ack2.session_id),
        "过期 runId 绝不得误放行新运行"
    );

    // 3. 同一槽位并发 "always" 与 "deny"：仅一方生效，若 "deny" 胜出则零规则泄漏。
    let barrier = Arc::new(Barrier::new(2));
    let rt_a = Arc::clone(&runtime);
    let rt_d = Arc::clone(&runtime);
    let b_a = Arc::clone(&barrier);
    let b_d = Arc::clone(&barrier);
    let sid_a = ack2.session_id.clone();
    let rid_a = ack2_b.run_id.clone();
    let sid_d = ack2.session_id.clone();
    let rid_d = ack2_b.run_id.clone();

    let h_always = tokio::task::spawn_blocking(move || {
        b_a.wait();
        rt_a.resolve_approval(ResolveApprovalInput {
            session_id: sid_a,
            run_id: rid_a,
            tool_use_id: "call_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("并发 always 调用不应出错")
        .resolved
    });
    let h_deny = tokio::task::spawn_blocking(move || {
        b_d.wait();
        rt_d.resolve_approval(ResolveApprovalInput {
            session_id: sid_d,
            run_id: rid_d,
            tool_use_id: "call_1".into(),
            decision: ApprovalDecisionDto::Deny,
            reason: Some("竞态拒绝".into()),
        })
        .expect("并发 deny 调用不应出错")
        .resolved
    });
    let (won_always, won_deny) = tokio::join!(h_always, h_deny);
    let won_always = won_always.expect("always 线程不应 panic");
    let won_deny = won_deny.expect("deny 线程不应 panic");
    assert_ne!(
        won_always, won_deny,
        "并发 always 与 deny 必须且仅有一方生效"
    );
    stream2_b.wait_finished().await;
    if won_deny {
        assert!(
            !runtime
                .session_approvals()
                .has_any_for_session(&ack2.session_id),
            "deny 胜出时绝不得泄漏 always 规则"
        );
        assert!(!ws2.join("from_s2_run2.txt").exists());
    } else {
        assert!(
            runtime
                .session_approvals()
                .has_any_for_session(&ack2.session_id)
        );
        assert_eq!(
            fs::read_to_string(ws2.join("from_s2_run2.txt")).expect("读取 s2 第二轮输出失败"),
            "s2-2"
        );
    }

    // 4. 挂起期间 cancel_run 立即中止 S1 并释放锁。
    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack1.session_id.clone(),
                run_id: Some(ack1.run_id.clone()),
            })
            .expect("取消 S1 不应失败")
            .accepted
    );
    let s1_events = stream1.wait_finished().await;
    assert!(s1_events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    )));
    assert!(!runtime.is_session_active(&ack1.session_id));
}

#[tokio::test]
async fn file_policy_always_scope_outside_high_risk_and_denied_patterns_enforced_end_to_end() {
    let tmp = temp_dir("file-policy");
    let ws1 = tmp.subdir("ws1");
    let ws2 = tmp.subdir("ws2");
    let outside_file = tmp.path.join("outside.txt");
    fs::write(&outside_file, "OUTSIDE_CONTENT").expect("写入越界测试文件失败");
    fs::write(ws1.join("README.md"), "HELLO_WS1").expect("写入 README 失败");
    fs::write(ws1.join(".env"), "API_SECRET=topsecret").expect("写入 .env 失败");

    let (base_url, _) = spawn_sse_server(vec![
        // Turn 1: file_read(inside) -> auto allow; file_read(.env) -> direct deny (no card); file_read(outside) -> high risk card
        sse_tool_use_turn("t1", "file_read", json!({ "path": "README.md" })),
        sse_tool_use_turn("t2", "file_read", json!({ "path": ".env" })),
        sse_tool_use_turn(
            "t3",
            "file_read",
            json!({ "path": outside_file.to_string_lossy() }),
        ),
        sse_tool_use_turn(
            "t4",
            "file_write",
            json!({ "path": "a.txt", "content": "A" }),
        ),
        sse_tool_use_turn(
            "t5",
            "file_write",
            json!({ "path": "b.txt", "content": "B" }),
        ),
        sse_text_turn("turn1 ok"),
        // Turn 2 (brand new session bound to ws1 while session1 still holds always rule): must NOT inherit!
        sse_tool_use_turn(
            "t7",
            "file_write",
            json!({ "path": "d.txt", "content": "D" }),
        ),
        sse_text_turn("turn2 ok"),
        // Turn 3 (session1 after switching workspace to ws2): file_write MUST ask again!
        sse_tool_use_turn(
            "t6",
            "file_write",
            json!({ "path": "c.txt", "content": "C" }),
        ),
        sse_text_turn("turn3 ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    let (ch1, stream1) = capture_channel();
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "执行文件操作".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("启动失败");

    // 第 1 张卡必须是越界 file_read (High)，README.md 与 .env 均不应弹卡。
    let card1 = stream1.wait_for_approval(1).await;
    match &card1.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            risk_level,
            ..
        } => {
            assert_eq!(tool_use_id, "t3");
            assert_eq!(tool_name, "file_read");
            assert_eq!(*risk_level, ApprovalRiskLevelDto::High);
        }
        other => panic!("预期高风险审批事件，实际：{other:?}"),
    }

    // 手造 IPC 对高风险越界读提交 decision: "always" 必须返回 INVALID_INPUT 且绝不解锁！
    let forged = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "t3".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("高风险越权 always 必须返回 INVALID_INPUT");
    assert_eq!(forged.code, IpcErrorCode::InvalidInput);
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack1.session_id),
        "被拒的高风险 always 不得写入规则"
    );

    // 改提交 "once" 才解锁并读取越界文件。
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack1.session_id.clone(),
                run_id: ack1.run_id.clone(),
                tool_use_id: "t3".into(),
                decision: ApprovalDecisionDto::Once,
                reason: None,
            })
            .expect("提交 once 失败")
            .resolved
    );

    // 第 2 张卡是工作区内 file_write (Medium)：设为 "always" 后，t5(b.txt) 免再问直接落盘！
    let card2 = stream1.wait_for_approval(2).await;
    assert!(matches!(
        &card2.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "t4" && tool_name == "file_write"
    ));
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack1.session_id.clone(),
                run_id: ack1.run_id.clone(),
                tool_use_id: "t4".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
            .expect("提交 always 失败")
            .resolved
    );

    let ev1 = stream1.wait_finished().await;
    let approval_count = ev1
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
        .count();
    assert_eq!(approval_count, 2, "t5(b.txt) 应命中内存始终允许免弹卡");
    assert_eq!(
        fs::read_to_string(ws1.join("a.txt")).expect("读取 a.txt 失败"),
        "A"
    );
    assert_eq!(
        fs::read_to_string(ws1.join("b.txt")).expect("读取 b.txt 失败"),
        "B"
    );
    // 确认 .env 被策略直拒返回 is_error: true。
    assert!(ev1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "t2" && output.is_error
    )));

    // 换新会话绑定同一 ws1：不得继承 ack1 的内存始终允许规则，file_write 仍须弹卡。
    let (ch3, stream3) = capture_channel();
    let ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "另一会话写同工作区".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch3,
        )
        .await
        .expect("创建测试会话失败");
    let card_other = stream3.wait_for_approval(1).await;
    assert!(matches!(
        &card_other.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "t7"
    ));
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack3.session_id.clone(),
                run_id: ack3.run_id.clone(),
                tool_use_id: "t7".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
            .expect("另一会话提交 always 失败")
            .resolved
    );
    stream3.wait_finished().await;
    assert!(
        runtime
            .session_approvals()
            .has_any_for_session(&ack3.session_id)
    );
    // 删除会话必须清空其内存始终允许规则。
    assert!(
        runtime
            .delete_session(SessionIdInput {
                session_id: ack3.session_id.clone(),
            })
            .await
            .expect("删除会话失败")
            .deleted
    );
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack3.session_id)
    );

    // 切换工作区到 ws2：旧会话内存始终允许规则必须清空，file_write 再次弹卡。
    runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack1.session_id.clone(),
            workspace_root: Some(ws2.to_string_lossy().into_owned()),
        })
        .await
        .expect("创建测试会话失败");
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack1.session_id)
    );

    let (ch2, stream2) = capture_channel();
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "新工作区写文件".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("创建测试会话失败");
    let card3 = stream2.wait_for_approval(1).await;
    assert!(matches!(
        &card3.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "t6"
    ));
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack1.session_id.clone(),
                run_id: ack2.run_id.clone(),
                tool_use_id: "t6".into(),
                decision: ApprovalDecisionDto::Once,
                reason: None,
            })
            .expect("新工作区提交 once 失败")
            .resolved
    );
    stream2.wait_finished().await;
    assert_eq!(
        fs::read_to_string(ws2.join("c.txt")).expect("读取 c.txt 失败"),
        "C"
    );
}

#[tokio::test]
async fn terminal_safe_prefix_recheck_cat_exact_match_high_risk_deny_and_explicit_ask_guard() {
    let tmp = temp_dir("terminal-policy");
    let ws = tmp.subdir("ws");
    let outside = tmp.subdir("outside");
    fs::write(ws.join("README.md"), "hello").expect("写入 README 失败");

    // 场景 A：安全前缀、重定向/通配符/危险参数拦截、越界 cwd、cat 精确匹配与高危直拒。
    let (base_url_a, _) = spawn_sse_server(vec![
        // 1. 高危命令直拒，不弹卡
        sse_tool_use_turn("c_hr", "terminal_exec", json!({ "command": "rm -rf /" })),
        // 2. git status (省略 cwd) 弹 Medium 卡 -> 批准 always
        sse_tool_use_turn("c_gs1", "terminal_exec", json!({ "command": "git status" })),
        // 3. git status --short (省略 cwd) -> 免卡自动放行
        sse_tool_use_turn(
            "c_gs2",
            "terminal_exec",
            json!({ "command": "git status --short" }),
        ),
        // 4. git status 带越界 cwd -> 仍弹 High 卡
        sse_tool_use_turn(
            "c_gs_out",
            "terminal_exec",
            json!({ "command": "git status", "cwd": outside.to_string_lossy() }),
        ),
        // 5. git status > .env、外层命令组 (git status) > .env 与 { git status; } > .env -> 仍弹卡
        sse_tool_use_turn(
            "c_gs_redir",
            "terminal_exec",
            json!({ "command": "git status > .env" }),
        ),
        sse_tool_use_turn(
            "c_gs_subshell_redir",
            "terminal_exec",
            json!({ "command": "(git status) > .env" }),
        ),
        sse_tool_use_turn(
            "c_gs_brace_redir",
            "terminal_exec",
            json!({ "command": "{ git status; } > .env" }),
        ),
        // 6. git diff -> 批准 always
        sse_tool_use_turn("c_gd1", "terminal_exec", json!({ "command": "git diff" })),
        // 7. git diff /* (通配符) -> 仍弹卡
        sse_tool_use_turn(
            "c_gd_glob",
            "terminal_exec",
            json!({ "command": "git diff /*" }),
        ),
        // 8. git diff --no-index a b (禁用参数) -> 仍弹卡
        sse_tool_use_turn(
            "c_gd_noindex",
            "terminal_exec",
            json!({ "command": "git diff --no-index a b" }),
        ),
        // 9. cargo test -> 批准 always，随后 --manifest-path 仍弹卡
        sse_tool_use_turn(
            "c_ct1",
            "terminal_exec",
            json!({ "command": "cargo test --version" }),
        ),
        sse_tool_use_turn(
            "c_ct_mp",
            "terminal_exec",
            json!({ "command": "cargo test --manifest-path=../Cargo.toml" }),
        ),
        sse_text_turn("prefix checks done"),
        // 第 2 轮（同会话）：cat README.md 批准 always -> 再次精确执行 cat README.md 免卡放行，
        // 而 cat .env、cat ~/.ssh/id_rsa 与 (cat README.md) > .env 均不放行
        sse_tool_use_turn(
            "c_cat1",
            "terminal_exec",
            json!({ "command": "cat README.md" }),
        ),
        sse_tool_use_turn(
            "c_cat_same",
            "terminal_exec",
            json!({ "command": "cat README.md" }),
        ),
        sse_tool_use_turn(
            "c_cat_env",
            "terminal_exec",
            json!({ "command": "cat .env" }),
        ),
        sse_tool_use_turn(
            "c_cat_ssh",
            "terminal_exec",
            json!({ "command": "cat ~/.ssh/id_rsa" }),
        ),
        sse_tool_use_turn(
            "c_cat_subshell_redir",
            "terminal_exec",
            json!({ "command": "(cat README.md) > .env" }),
        ),
        sse_text_turn("all terminal checks done"),
    ])
    .await;

    let runtime_a = make_configured_runtime(&tmp, base_url_a, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime_a).await;
    let (ch_a, stream_a) = capture_channel();
    let ack_a = runtime_a
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "终端策略检查第一轮".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_a,
        )
        .await
        .expect("创建测试会话失败");

    // 第 1 轮期望弹卡顺序（注意 c_hr 与 c_gs2 绝不弹卡！）
    let expected_turn1: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)] = &[
        (
            "c_gs1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_gs_out",
            ApprovalRiskLevelDto::High,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gs_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gs_subshell_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gs_brace_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gd1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_gd_glob",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gd_noindex",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_ct1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_ct_mp",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
    ];

    for (idx, (expected_id, expected_risk, decision)) in expected_turn1.iter().enumerate() {
        let ev = stream_a.wait_for_approval(idx + 1).await;
        match &ev.event {
            ChatStreamEvent::ApprovalRequested {
                tool_use_id,
                risk_level,
                ..
            } => {
                assert_eq!(
                    tool_use_id,
                    expected_id,
                    "第 {} 张审批卡 tool_use_id 不符",
                    idx + 1
                );
                assert_eq!(risk_level, expected_risk, "工具 {expected_id} 风险等级不符");
            }
            other => panic!("预期 approval_requested，实际：{other:?}"),
        }
        assert!(
            runtime_a
                .resolve_approval(ResolveApprovalInput {
                    session_id: ack_a.session_id.clone(),
                    run_id: ack_a.run_id.clone(),
                    tool_use_id: (*expected_id).to_owned(),
                    decision: *decision,
                    reason: None,
                })
                .expect("提交终端审批决议失败")
                .resolved
        );
    }

    let events_a = stream_a.wait_finished().await;
    assert!(events_a.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "c_hr" && output.is_error
    )));
    assert!(events_a.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "c_gs2"
    )));
    assert_eq!(
        events_a
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected_turn1.len(),
        "高危 c_hr 与已始终允许的 c_gs2 不得弹审批卡"
    );

    // 第 2 轮（同会话）：cat 精确匹配与外层子壳重定向复检。
    let (ch_a2, stream_a2) = capture_channel();
    let ack_a2 = runtime_a
        .send_message(
            SendMessageInput {
                session_id: Some(ack_a.session_id.clone()),
                content: "终端策略检查第二轮".into(),
                workspace_root: None,
            },
            ch_a2,
        )
        .await
        .expect("启动第二轮失败");

    let expected_turn2: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)] = &[
        (
            "c_cat1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_cat_env",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_cat_ssh",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_cat_subshell_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
    ];

    for (idx, (expected_id, expected_risk, decision)) in expected_turn2.iter().enumerate() {
        let ev = stream_a2.wait_for_approval(idx + 1).await;
        match &ev.event {
            ChatStreamEvent::ApprovalRequested {
                tool_use_id,
                risk_level,
                ..
            } => {
                assert_eq!(
                    tool_use_id,
                    expected_id,
                    "第 2 轮第 {} 张审批卡 tool_use_id 不符",
                    idx + 1
                );
                assert_eq!(risk_level, expected_risk, "工具 {expected_id} 风险等级不符");
            }
            other => panic!("预期 approval_requested，实际：{other:?}"),
        }
        assert!(
            runtime_a
                .resolve_approval(ResolveApprovalInput {
                    session_id: ack_a.session_id.clone(),
                    run_id: ack_a2.run_id.clone(),
                    tool_use_id: (*expected_id).to_owned(),
                    decision: *decision,
                    reason: None,
                })
                .expect("提交第二轮终端审批决议失败")
                .resolved
        );
    }

    let events_a2 = stream_a2.wait_finished().await;
    assert!(events_a2.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "c_cat_same"
    )));
    assert_eq!(
        events_a2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected_turn2.len(),
        "仅 c_cat_same 精确命中免卡，其余 cat 变体均须弹卡"
    );

    // 场景 B：基线存在显式 PolicyEffect::Ask(Medium) 时，拒绝升级 always 且即使已有内存规则也不覆盖为 Allow。
    let explicit_ask = PolicyRule {
        id: "org-explicit-ask-git-status".into(),
        effect: PolicyEffect::ask(RiskLevel::Medium),
        matcher: RuleMatcher {
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundary::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
        },
        reason: "基线显式要求每次确认 git status".into(),
    };
    let (base_url_b, _) = spawn_sse_server(vec![
        sse_tool_use_turn("e_1", "terminal_exec", json!({ "command": "git status" })),
        sse_text_turn("explicit ask ok"),
    ])
    .await;
    let runtime_b = make_configured_runtime(&tmp, base_url_b, None, vec![explicit_ask]).await;
    let (ch_b, stream_b) = capture_channel();
    let ack_b = runtime_b
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试显式 Ask".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_b,
        )
        .await
        .expect("创建测试会话失败");
    let _ev_b = stream_b.wait_for_approval(1).await;
    let err_b = runtime_b
        .resolve_approval(ResolveApprovalInput {
            session_id: ack_b.session_id.clone(),
            run_id: ack_b.run_id.clone(),
            tool_use_id: "e_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("显式 Ask 规则命中的调用必须拒绝 always 升级");
    assert_eq!(err_b.code, IpcErrorCode::InvalidInput);
    assert!(
        runtime_b
            .resolve_approval(ResolveApprovalInput {
                session_id: ack_b.session_id.clone(),
                run_id: ack_b.run_id.clone(),
                tool_use_id: "e_1".into(),
                decision: ApprovalDecisionDto::Deny,
                reason: None,
            })
            .expect("提交显式 Ask 拒绝失败")
            .resolved
    );
    stream_b.wait_finished().await;
}

struct PureCalcRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for PureCalcRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "pure_calc_tool".to_owned(),
            description: "用于验证绑定工作区后外部纯工具策略元数据的测试工具".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "expr": { "type": "string" } },
                "required": ["expr"]
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("42".to_owned())],
            is_error: false,
        })))
    }
}

struct UndeclaredRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for UndeclaredRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "undeclared_ext_tool".to_owned(),
            description: "未覆写 policy_metadata 的外部测试工具".to_owned(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ran".to_owned())],
            is_error: false,
        })))
    }
}

#[tokio::test]
async fn workspace_bound_runtime_applies_extra_tool_metadata_and_session_always_end_to_end() {
    let tmp = temp_dir("extra-tool-metadata-e2e");
    let ws = tmp.subdir("ws");
    fs::write(ws.join("ok.txt"), "hello").expect("写入测试文件失败");

    let calc_calls = Arc::new(AtomicU64::new(0));
    let undeclared_calls = Arc::new(AtomicU64::new(0));

    // Turn 1（新建会话路径）：调用 pure_calc_tool（触发 Medium 审批 -> Always 升级）；
    // Turn 2（已有会话路径）：再次调用 pure_calc_tool（由 SessionApprovalHook 自动放行免弹卡），
    //   再调用 undeclared_ext_tool 携带高危 command（直接 Deny 不弹卡不执行）与工作区内 path（Always 必被拒，Once 放行）。
    let (base_url, _) = spawn_sse_server(vec![
        sse_tool_use_turn(
            "calc_1",
            "pure_calc_tool",
            json!({ "expr": "6*7", "command": "rm -rf /" }),
        ),
        sse_text_turn("turn1 done"),
        sse_tool_use_turn(
            "calc_2",
            "pure_calc_tool",
            json!({ "expr": "21*2", "path": "../outside" }),
        ),
        sse_tool_use_turn(
            "undec_hr",
            "undeclared_ext_tool",
            json!({ "command": "rm -rf /" }),
        ),
        sse_tool_use_turn(
            "undec_safe",
            "undeclared_ext_tool",
            json!({ "path": "ok.txt" }),
        ),
        sse_text_turn("turn2 done"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t047-extra-tools",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_tools(vec![
                Arc::new(PureCalcRuntimeTool {
                    calls: Arc::clone(&calc_calls),
                }) as Arc<dyn Tool>,
                Arc::new(UndeclaredRuntimeTool {
                    calls: Arc::clone(&undeclared_calls),
                }) as Arc<dyn Tool>,
            ]),
    );
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "mock-anthropic-t047".into(),
            name: TEST_PROFILE_NAME.into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![TEST_MODEL.into()],
            api_key: Some(SecretString::new("sk-ant-t047-test-key-0001")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some(TEST_MODEL.into()),
        })
        .await
        .expect("保存连接配置失败");

    // Turn 1（新建会话绑定工作区）：pure_calc_tool 携带无关 command 不误触高危 Deny，审批升级为 Always 成功
    let (ch1, stream1) = capture_channel();
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮调用纯计算工具".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    let req1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &req1.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "calc_1"
    ));
    let res1 = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "calc_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("pure_calc_tool 升级 Always 应成功");
    assert!(res1.resolved);
    stream1.wait_finished().await;
    assert_eq!(calc_calls.load(Ordering::SeqCst), 1);

    // Turn 2（已有会话复原工作区）：
    // - calc_2 应直接由会话 Always 放行，不触发 ApprovalRequested；
    // - undec_hr 应因未声明工具回退默认命令键被直接 Deny，不触发 ApprovalRequested 且不执行；
    // - undec_safe 触发唯一一次 ApprovalRequested，拒绝 Always 升级，仅允许 Once。
    let (ch2, stream2) = capture_channel();
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第二轮复验外部工具策略".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("Turn 2 启动失败");
    let req2 = stream2.wait_for_approval(1).await;
    assert!(matches!(
        &req2.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "undec_safe"
    ));
    let err_always = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack2.session_id.clone(),
            run_id: ack2.run_id.clone(),
            tool_use_id: "undec_safe".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("未声明外部工具绝不得升级为 Always");
    assert_eq!(err_always.code, IpcErrorCode::InvalidInput);
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack2.session_id.clone(),
                run_id: ack2.run_id.clone(),
                tool_use_id: "undec_safe".into(),
                decision: ApprovalDecisionDto::Once,
                reason: None,
            })
            .expect("Once 放行应成功")
            .resolved
    );
    let events2 = stream2.wait_finished().await;
    assert_eq!(
        events2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        1,
        "Turn 2 应仅对 undec_safe 弹一次审批卡（calc_2 命中 Always 免卡，undec_hr 直接 Deny）"
    );
    assert_eq!(calc_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        undeclared_calls.load(Ordering::SeqCst),
        1,
        "undec_hr 绝不得被执行，仅 undec_safe 经 Once 后执行 1 次"
    );
}

/// T-067 A10：宿主装配随本轮 shell 快照变化——无可用 shell 不装配 `terminal_exec`，
/// 有快照时工具描述与策略命令语法取同一 `ShellKind`。
#[test]
fn workspace_assembly_follows_turn_shell_snapshot() {
    let tmp = temp_dir("shell-assembly");
    let ws_dir = tmp.workspace("ws");
    let ws = fs::canonicalize(&ws_dir).expect("规范化工作区失败");
    let ws_str = workspace_sandbox::strip_display_path(&ws)
        .to_string_lossy()
        .into_owned();
    let terminal_of = |tools: &[Arc<dyn Tool>]| {
        tools
            .iter()
            .find(|tool| tool.definition().name == "terminal_exec")
            .map(|tool| tool.definition().description)
    };

    let (tools, engine) =
        build_workspace_tools_and_engine(&ws_str, &[], None).expect("无 shell 装配失败");
    assert_eq!(
        terminal_of(&tools),
        None,
        "无可用 shell 时不得装配 terminal_exec"
    );
    assert_eq!(engine.config().command_syntax, ShellSyntax::PowerShell);

    for (shell, name, syntax) in [
        (
            ResolvedShell::new(ShellKind::Pwsh, r"C:\Program Files\PowerShell\7\pwsh.exe"),
            "PowerShell 7",
            ShellSyntax::PowerShell,
        ),
        (
            ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH),
            "Git Bash",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Sh, "/bin/sh"),
            "/bin/sh",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
            "bash",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Zsh, "/usr/bin/zsh"),
            "zsh",
            ShellSyntax::Posix,
        ),
    ] {
        let (tools, engine) =
            build_workspace_tools_and_engine(&ws_str, &[], Some(&shell)).expect("装配失败");
        let description = terminal_of(&tools).expect("有 shell 快照时必须装配 terminal_exec");
        assert!(description.contains(name), "{description}");
        assert_eq!(engine.config().command_syntax, syntax, "{:?}", shell.kind);
    }
}

/// T-068 A8-1：偏好 `gitBash` 时，工具描述、启动 kind、`PolicyConfig.command_syntax == Posix`
/// 与会话规则键（`ShellKind::GitBash`）四者一致（不依赖宿主是否真实安装 Git Bash，Linux/Windows 均运行）。
#[tokio::test]
async fn terminal_shell_preference_git_bash_aligns_description_kind_syntax_and_approval_key() {
    let tmp = temp_dir("shell-pref-a8-gitbash");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();

    // 1. 装配层：描述、启动 kind 与 command_syntax == Posix 一致，且持久化 Allow `git status*` 放行。
    let allow_git_policy = agent_runtime::PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: vec![CustomPolicyRuleDto {
            id: "allow-git-status".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundaryDto::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
            reason: "允许只读 git status".into(),
        }],
        denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
            .iter()
            .map(|p| (*p).to_owned())
            .collect(),
    };
    let git_shell = ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH);
    let (git_tools, git_engine) = build_workspace_tools_and_engine_with_policy(
        &canonical_ws,
        &allow_git_policy,
        &[],
        Some(&git_shell),
    )
    .expect("Git Bash 装配失败");
    let git_term_def = git_tools
        .iter()
        .find(|t| t.definition().name == "terminal_exec")
        .expect("应装配 terminal_exec")
        .definition();
    assert!(git_term_def.description.contains("Git Bash"));
    assert!(git_term_def.description.contains("正斜杠"));
    assert_eq!(git_engine.config().command_syntax, ShellSyntax::Posix);
    let git_status_call = ToolCallContext {
        session_id: "s-a8".into(),
        step_index: 0,
        tool_use_id: "tu-git-1".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "git status --short" }),
    };
    assert_eq!(
        git_engine.evaluate_decision(&git_status_call),
        agent_core::ToolHookDecision::Allow
    );

    // 2. ChatRuntime 端到端：下发给模型的工具描述为 Git Bash；审批授予 Always 后会话规则键绑定 ShellKind::GitBash。
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        sse_tool_use_turn(
            "tu_git_always",
            "terminal_exec",
            json!({ "command": "git status" }),
        ),
        sse_text_turn("git turn done"),
    ])
    .await;

    let probe = Arc::new(MockShellProbe::windows_all());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t068-a8-git",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_shell_probe(probe),
    );
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "mock-ant-a8-git".into(),
            name: TEST_PROFILE_NAME.into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![TEST_MODEL.into()],
            api_key: Some(SecretString::new("sk-ant-t068-a8-git-key")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some(TEST_MODEL.into()),
        })
        .await
        .unwrap();

    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        })
        .await
        .unwrap();

    let (ch1, stream1) = capture_channel();
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "在 Git Bash 下检查 git status".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .unwrap();

    let ev1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &ev1.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "tu_git_always"
    ));
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack1.session_id.clone(),
                run_id: ack1.run_id.clone(),
                tool_use_id: "tu_git_always".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
            .expect("Git Bash 下 git status 升级 Always 应成功")
            .resolved
    );
    stream1.wait_finished().await;

    {
        let reqs = recorded_reqs.lock().unwrap();
        let term_desc = reqs[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "terminal_exec")
            .and_then(|t| t["description"].as_str())
            .expect("应向模型下发 terminal_exec");
        assert!(
            term_desc.contains("Git Bash"),
            "偏好 gitBash 时工具描述必须为 Git Bash：{term_desc}"
        );
    }

    let (_, ask_engine) = build_workspace_tools_and_engine_with_policy(
        &canonical_ws,
        &agent_runtime::PersistentPolicyConfig {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        },
        &[],
        Some(&git_shell),
    )
    .unwrap();
    let probe_call = ToolCallContext {
        session_id: ack1.session_id.clone(),
        step_index: 1,
        tool_use_id: "tu-check".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "git status -s" }),
    };
    let git_hook = SessionApprovalHook::new(
        ack1.session_id.clone(),
        canonical_ws.clone(),
        Arc::clone(&ask_engine),
        Arc::clone(runtime.session_approvals()),
        Some(ShellKind::GitBash),
    );
    assert_eq!(
        git_hook.evaluate_decision(&probe_call),
        agent_core::ToolHookDecision::Allow,
        "会话规则键必须绑定在 ShellKind::GitBash"
    );
    let pwsh_hook = SessionApprovalHook::new(
        ack1.session_id.clone(),
        canonical_ws,
        Arc::clone(&ask_engine),
        Arc::clone(runtime.session_approvals()),
        Some(ShellKind::Pwsh),
    );
    assert!(
        matches!(
            pwsh_hook.evaluate_decision(&probe_call),
            agent_core::ToolHookDecision::RequireApproval { .. }
        ),
        "GitBash 下授予的规则在 Pwsh 下不得命中"
    );
}

/// T-068 A8-2：偏好 `windowsPowerShell` 且持久化策略含 `Allow terminal_exec git status*` 时，
/// T-067 的 B1 绕过串必须回落 `Ask`（独立 SSE 服务端，Linux/Windows 均运行）。
#[tokio::test]
async fn terminal_shell_preference_windows_powershell_falls_back_b1_allow_rule_to_ask() {
    let tmp = temp_dir("shell-pref-a8-ps51-b1");
    let ws = tmp.workspace("ws");
    let b1_bypass = r#"git status "x\" ; Remove-Item -Recurse src ; #""#;
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        sse_tool_use_turn("tu_ps_b1", "terminal_exec", json!({ "command": b1_bypass })),
        sse_text_turn("ps b1 turn done"),
    ])
    .await;

    let probe = Arc::new(MockShellProbe::windows_all());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t068-a8-ps51",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_shell_probe(probe),
    );
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "mock-ant-a8-ps51".into(),
            name: TEST_PROFILE_NAME.into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![TEST_MODEL.into()],
            api_key: Some(SecretString::new("sk-ant-t068-a8-ps51-key")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some(TEST_MODEL.into()),
        })
        .await
        .unwrap();

    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::WindowsPowerShell),
        })
        .await
        .unwrap();
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: vec![CustomPolicyRuleDto {
                id: "allow-git-status".into(),
                effect: PolicyEffectKindDto::Allow,
                risk_level: None,
                tool_name: Some("terminal_exec".into()),
                workspace_boundary: WorkspaceBoundaryDto::Any,
                path_pattern: None,
                command_pattern: Some("git status*".into()),
                reason: "允许只读 git status".into(),
            }],
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        })
        .await
        .unwrap();

    let (ch, stream) = capture_channel();
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证 Windows PowerShell 下 B1 回落 Ask".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .unwrap();
    let ev = stream.wait_for_approval(1).await;
    assert!(matches!(
        &ev.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "tu_ps_b1"
    ));
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: ack.session_id.clone(),
                run_id: ack.run_id.clone(),
                tool_use_id: "tu_ps_b1".into(),
                decision: ApprovalDecisionDto::Deny,
                reason: Some("B1 回落审批拒绝".into()),
            })
            .expect("提交 B1 拒绝决议失败")
            .resolved
    );
    stream.wait_finished().await;

    let reqs = recorded_reqs.lock().unwrap();
    let term_desc = reqs[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "terminal_exec")
        .and_then(|t| t["description"].as_str())
        .expect("应向模型下发 terminal_exec");
    assert!(
        term_desc.contains("Windows PowerShell 5.1"),
        "偏好 windowsPowerShell 时工具描述必须为 Windows PowerShell 5.1：{term_desc}"
    );
}

/// T-068 A8-3（Windows 专属）：设置偏好 `gitBash` 后，下一轮命令真正经宿主机 Git Bash 执行并返回输出。
#[cfg(windows)]
#[tokio::test]
async fn terminal_shell_preference_git_bash_executes_command_end_to_end_on_windows() {
    if tool_terminal::probe_git_bash(&tool_terminal::HostShellProbe).is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "Windows CI 上必须探测到 Git Bash"
        );
        return;
    }
    let live_tmp = temp_dir("shell-pref-live-gitbash");
    let live_ws = live_tmp.workspace("ws");
    let (live_url, _) = spawn_sse_server(vec![
        sse_tool_use_turn(
            "tu_live_git",
            "terminal_exec",
            json!({ "command": r#"printf '%s' "gitbash-live-ok""# }),
        ),
        sse_text_turn("live gitbash done"),
    ])
    .await;
    let live_rt = make_configured_runtime(&live_tmp, live_url, None, Vec::new()).await;
    live_rt
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .expect("本机 Git Bash 可用时应切换成功");
    let (ch_live, stream_live) = capture_channel();
    live_rt
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "用 Git Bash 输出标记".into(),
                workspace_root: Some(live_ws.to_string_lossy().into_owned()),
            },
            ch_live,
        )
        .await
        .unwrap();
    let events = stream_live.wait_finished().await;
    let tool_finished = events.iter().find_map(|ev| match &ev.event {
        ChatStreamEvent::ToolCallFinished {
            tool_use_id,
            output,
            ..
        } if tool_use_id == "tu_live_git" => Some(output),
        _ => None,
    });
    let output = tool_finished.expect("应收到 Git Bash 执行完成事件");
    assert!(!output.is_error, "Git Bash 真实执行应成功：{output:?}");
    let joined = serde_json::to_string(output).unwrap();
    assert!(joined.contains("gitbash-live-ok"), "{joined}");
}
