//! 桌面壳装配集成测试：验证 `ChatRuntime` 与 `SqliteStorage`、`KeychainCredentialStore`、
//! `TauriChannelSink`（含通道发送失败/前端关闭时的槽位释放）协同工作。
//! （无头对话运行时行为测试归属 `crates/agent-runtime/tests/chat_bridge.rs`。）

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, SecretString, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolProgress, ToolResultContent,
};
use agent_runtime::{
    AuthModeDto, ChatMessageRoleDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent,
    CustomConnectionDto, IpcErrorCode, ProtocolKindDto, ProviderPresetIdDto, RenameSessionInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput, SessionIdInput, StreamSink,
};
use serde_json::{Value, json};
use storage_sqlite::SqliteStorage;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zach_agent_lib::{KeychainCredentialStore, KeychainDriver, TauriChannelSink};

use super::common::{MemoryDriver, TempDir, no_proxy_client};

const TEST_CUSTOM_PROFILE_ID: &str = "anthropic-mock";
const TEST_PROFILE_NAME: &str = "Anthropic";
const TEST_MODEL: &str = "claude-sonnet-4-5";

fn anthropic_profile_input(
    model: &str,
    base_url: String,
    auth_mode: AuthModeDto,
    api_key: Option<SecretString>,
    clear_api_key: bool,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: TEST_CUSTOM_PROFILE_ID.into(),
        name: TEST_PROFILE_NAME.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url,
            auth_mode: Some(auth_mode),
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: Vec::new(),
        custom_models: vec![model.into()],
        api_key,
        clear_api_key,
        activate: Some(true),
        preferred_model: Some(model.into()),
    }
}

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("chat-bridge", tag, Some("config"))
}

fn make_sqlite_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-bridge-sqlite-test",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开测试 SQLite 失败"));
    let rt = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造测试 ChatRuntime 失败")
        .with_storage(storage);
    (Arc::new(rt), driver)
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    body: String,
}

enum MockResponse {
    Sse(String),
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求头失败");
        assert!(n > 0, "客户端在发送完整请求头前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 请求头非 UTF-8");
    let mut content_len: usize = 0;
    for line in head.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "客户端在发送完整请求体前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    RecordedRequest { body }
}

async fn spawn_mock_server(
    responses: Vec<MockResponse>,
) -> (String, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("获取监听地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(responses)));

    tokio::spawn(async move {
        loop {
            let next = {
                let mut q = queue.lock().await;
                q.pop_front()
            };
            let Some(resp) = next else {
                break;
            };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let req = read_http_request(&mut socket).await;
                rec.lock().expect("记录锁中毒").push(req);
                match resp {
                    MockResponse::Sse(body) => {
                        let raw = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(raw.as_bytes()).await;
                    }
                }
            });
        }
    });

    (base_url, recorded)
}

fn sse_event(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

fn sse_text_turn(text: &str) -> String {
    [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_1","model":"claude-sonnet-4-5","usage":{"input_tokens":10,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat()
}

fn sse_thinking_and_text_turn(
    thinking: &str,
    signature: &str,
    redacted_data: &str,
    text: &str,
) -> String {
    [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_t","model":"claude-sonnet-4-5","usage":{"input_tokens":20,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":thinking}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":signature}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":redacted_data}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":1}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":text}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":2}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":12}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat()
}

struct CapturedStream {
    envelopes: Arc<Mutex<Vec<ChatStreamEnvelope>>>,
    finished: Arc<Notify>,
    done: Arc<AtomicBool>,
}

fn capture_channel(runtime: Arc<ChatRuntime>) -> (Arc<dyn StreamSink>, CapturedStream) {
    let envelopes = Arc::new(Mutex::new(Vec::new()));
    let finished = Arc::new(Notify::new());
    let done = Arc::new(AtomicBool::new(false));
    let env_c = Arc::clone(&envelopes);
    let fin_c = Arc::clone(&finished);
    let done_c = Arc::clone(&done);
    let ch = Channel::new(move |body| {
        if let InvokeResponseBody::Json(raw) = body {
            let env: ChatStreamEnvelope =
                serde_json::from_str(&raw).expect("通道载荷应可反序列化为 ChatStreamEnvelope");
            let is_terminal = matches!(env.event, ChatStreamEvent::RunFinished { .. });
            if is_terminal {
                assert!(
                    !runtime.is_session_active(&env.session_id),
                    "收到 run_finished 时会话运行槽位必须已释放"
                );
            }
            env_c.lock().expect("事件锁中毒").push(env);
            if is_terminal {
                done_c.store(true, Ordering::SeqCst);
                fin_c.notify_waiters();
            }
        }
        Ok(())
    });
    (
        Arc::new(TauriChannelSink::new(ch)),
        CapturedStream {
            envelopes,
            finished,
            done,
        },
    )
}

async fn wait_finish(cap: &CapturedStream) {
    if !cap.done.load(Ordering::SeqCst) {
        tokio::time::timeout(Duration::from_secs(5), cap.finished.notified())
            .await
            .expect("等待 run_finished 超时");
    }
}

struct StaticTool {
    name: &'static str,
    text: &'static str,
}

impl Tool for StaticTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.into(),
            description: "测试工具".into(),
            input_schema: json!({"type": "object"}),
            strict: None,
        }
    }

    fn execute(
        &self,
        _ctx: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let text = self.text.to_owned();
        Box::pin(async move {
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text(text)],
                is_error: false,
            })
        })
    }
}

#[tokio::test]
async fn sqlite_persistence_recovers_after_restart_and_enforces_rename_and_delete_rules() {
    let tmp = temp_dir("sqlite-restart");
    assert!(!tmp.db_path().parent().unwrap().exists());

    let (base_url, recorded) = spawn_mock_server(vec![
        MockResponse::Sse(sse_thinking_and_text_turn(
            "第一轮推理",
            "sig_persist_turn_1",
            "redacted_persist_turn_1",
            "第一轮正式回复",
        )),
        MockResponse::Sse(sse_text_turn("重启后的第二轮回复")),
    ])
    .await;

    let session_id: String;
    let updated_at_before_rename: i64;
    {
        let (runtime, _) = make_sqlite_runtime(&tmp);
        runtime
            .save_provider_profile(anthropic_profile_input(
                TEST_MODEL,
                base_url.clone(),
                AuthModeDto::ApiKey,
                Some(SecretString::new("sk-ant-sqlite-restart-123")),
                false,
            ))
            .await
            .unwrap();

        let (sink, _events) = capture_channel(Arc::clone(&runtime));
        let (ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: "你好，请记住这个项目".into(),
                    workspace_root: None,
                },
                sink,
            )
            .await
            .unwrap();
        handle.await.unwrap();
        session_id = ack.session_id;

        let list = runtime.list_sessions().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, session_id);
        assert!(!list[0].is_active);
        updated_at_before_rename = list[0].updated_at_ms;

        // 重命名校验：空白、控制字符、超 120 标量值与缺失会话均返回 INVALID_INPUT。
        for bad_title in [
            "".to_owned(),
            "   \t ".to_owned(),
            "第一行\n第二行".to_owned(),
            "含空字符\0标题".to_owned(),
            "字".repeat(121),
        ] {
            let err = runtime
                .rename_session(RenameSessionInput {
                    session_id: session_id.clone(),
                    title: bad_title.clone(),
                })
                .await
                .expect_err(&format!("应拒绝非法标题 {bad_title:?}"));
            assert_eq!(err.code, IpcErrorCode::InvalidInput);
        }

        let missing_rename = runtime
            .rename_session(RenameSessionInput {
                session_id: "non-existent".into(),
                title: "合法标题".into(),
            })
            .await
            .unwrap_err();
        assert_eq!(missing_rename.code, IpcErrorCode::InvalidInput);

        // 恰好 120 个 Unicode 标量值允许通过，且首尾空白被 trim。
        let exact_120 = "测".repeat(120);
        let renamed_120 = runtime
            .rename_session(RenameSessionInput {
                session_id: session_id.clone(),
                title: format!("  {exact_120}  "),
            })
            .await
            .unwrap();
        assert_eq!(renamed_120.title, exact_120);
        assert_eq!(
            renamed_120.updated_at_ms, updated_at_before_rename,
            "重命名不得改写 updatedAtMs"
        );

        let renamed = runtime
            .rename_session(RenameSessionInput {
                session_id: session_id.clone(),
                title: "  持久化重启恢复验证  ".into(),
            })
            .await
            .unwrap();
        assert_eq!(renamed.title, "持久化重启恢复验证");
        assert_eq!(renamed.updated_at_ms, updated_at_before_rename);
    }

    // 模拟桌面应用重启：构造全新 ChatRuntime 并重新打开同一 SQLite 文件。
    let (restarted, _) = make_sqlite_runtime(&tmp);
    restarted
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-sqlite-restart-123")),
            false,
        ))
        .await
        .unwrap();

    let restored_list = restarted.list_sessions().await.unwrap();
    assert_eq!(restored_list.len(), 1);
    assert_eq!(restored_list[0].id, session_id);
    assert_eq!(restored_list[0].title, "持久化重启恢复验证");
    assert_eq!(restored_list[0].updated_at_ms, updated_at_before_rename);

    let detail = restarted
        .get_session_detail(SessionIdInput {
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.session.title, "持久化重启恢复验证");
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[0].content, "你好，请记住这个项目");
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[1].content, "第一轮正式回复");
    let detail_json = serde_json::to_string(&detail).unwrap();
    assert!(
        !detail_json.contains("sig_persist_turn_1")
            && !detail_json.contains("redacted_persist_turn_1"),
        "SessionDetailDto 绝不得泄露 Thinking.opaque 与 RedactedThinking.opaque"
    );

    // 重启后续发第 2 轮，验证底层 SQLite 完整保留了 Thinking.opaque 并随历史回传给上游。
    let (sink2, _events2) = capture_channel(Arc::clone(&restarted));
    let (_ack2, handle2) = restarted
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "继续上一轮".into(),
                workspace_root: None,
            },
            sink2,
        )
        .await
        .unwrap();
    handle2.await.unwrap();

    {
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(
            reqs[1].body.contains("sig_persist_turn_1")
                && reqs[1].body.contains("redacted_persist_turn_1"),
            "重启后续轮应从 SQLite 恢复完整 IR 含 Thinking.opaque 与 RedactedThinking 供上游回放"
        );
    }

    // 级联删除与幂等语义。
    let first_del = restarted
        .delete_session(SessionIdInput {
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    assert!(first_del.deleted);

    let second_del = restarted
        .delete_session(SessionIdInput {
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    assert!(
        !second_del.deleted,
        "重复删除缺失会话应幂等返回 deleted: false"
    );

    let missing_detail = restarted
        .get_session_detail(SessionIdInput {
            session_id: session_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(missing_detail.code, IpcErrorCode::InvalidInput);
}

#[tokio::test]
async fn mock_tool_run_projects_per_step_intermediate_and_final_text_from_sqlite() {
    let tmp = temp_dir("trace-step-text");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-bridge-tool-sqlite-test",
        driver,
    ));
    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开 SQLite 失败"));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage)
            .with_tools(vec![Arc::new(StaticTool {
                name: "read_file",
                text: "文件内容正常",
            }) as Arc<dyn Tool>]),
    );
    let step0_sse = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_step0","model":"claude-sonnet-4-5","usage":{"input_tokens":15,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"先读一下 README。"}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_035","name":"read_file","input":{}}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"README.md\"}"}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":1}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":8}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat();
    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::Sse(step0_sse),
        MockResponse::Sse(sse_text_turn("已核验完成，一切正常。")),
    ])
    .await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-tool-sqlite-test")),
            false,
        ))
        .await
        .unwrap();

    let (sink, captured) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "检查 README".into(),
                workspace_root: None,
            },
            sink,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured).await;

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .expect("读取会话详情失败");
    assert_eq!(detail.messages.len(), 2);
    let assistant = &detail.messages[1];
    assert_eq!(
        assistant.content,
        "先读一下 README。\n\n已核验完成，一切正常。"
    );
    assert_eq!(assistant.steps.len(), 2);
    assert_eq!(
        assistant.steps[0].text.as_deref(),
        Some("先读一下 README。")
    );
    assert_eq!(
        assistant.steps[1].text.as_deref(),
        Some("已核验完成，一切正常。")
    );
}

#[tokio::test]
async fn tauri_channel_sink_streams_events_and_releases_slot_when_channel_errors() {
    let tmp = temp_dir("channel-sink-error");
    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::Sse(sse_text_turn("正常流式转发")),
        MockResponse::Sse(sse_text_turn("通道关闭后仍安全收尾")),
    ])
    .await;
    let (runtime, _) = make_sqlite_runtime(&tmp);
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-channel-sink-test")),
            false,
        ))
        .await
        .unwrap();

    // 1. 正常通道：`TauriChannelSink` 按序转发事件并正常收尾。
    let (sink, captured) = capture_channel(Arc::clone(&runtime));
    let (ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第一轮".into(),
                workspace_root: None,
            },
            sink,
        )
        .await
        .expect("发起第 1 轮失败");
    handle.await.expect("第 1 轮后台任务异常退出");
    let envelopes = captured.envelopes.lock().expect("事件锁中毒").clone();
    assert!(envelopes.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    assert!(!runtime.is_session_active(&ack.session_id));

    // 2. 前端关闭/通道发送失败：每次 send 均返回 tauri::Error，后台任务不得 panic 且必须释放会话槽位。
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_c = Arc::clone(&attempts);
    let failing_channel = Channel::<ChatStreamEnvelope>::new(move |_body| {
        attempts_c.fetch_add(1, Ordering::SeqCst);
        Err(tauri::Error::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "simulated closed frontend channel",
        )))
    });
    let failing_sink: Arc<dyn StreamSink> = Arc::new(TauriChannelSink::new(failing_channel));
    let (_ack2, handle2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(ack.session_id.clone()),
                content: "第二轮".into(),
                workspace_root: None,
            },
            failing_sink,
        )
        .await
        .expect("发起第 2 轮失败");
    handle2.await.expect("通道关闭时后台任务绝不得 panic");
    assert!(
        attempts.load(Ordering::SeqCst) >= 1,
        "TauriChannelSink 应实际触发底层 Channel 发送"
    );
    assert!(
        !runtime.is_session_active(&ack.session_id),
        "通道发送失败收尾后会话运行槽位必须已释放"
    );
}
