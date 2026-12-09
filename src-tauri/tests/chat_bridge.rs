//! T-012 对话桥接与最小运行时行为集成测试。
//!
//! 全程使用本地 `TcpListener` mock server、内存/故障 `KeychainDriver` 与临时配置目录，
//! 零外网请求、不读写宿主机真实钥匙串与用户配置目录。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, Context, ContextInput, CoreError, CredentialStore, PreparedContext,
    SecretString, SessionRecord, Storage, StoredMessage, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus,
};
use serde_json::{Value, json};
use storage_sqlite::SqliteStorage;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zach_agent_lib::{
    AuthModeDto, CancelRunInput, ChatMessageRoleDto, ChatRuntime, ChatStreamEnvelope,
    ChatStreamEvent, CustomConnectionDto, InMemoryStorage, IpcErrorCode, KeychainCredentialStore,
    KeychainDriver, PlatformDto, ProtocolKindDto, ProviderPresetIdDto, ProviderStoreConfig,
    RenameSessionInput, RewindFileActionDto, RewindSessionInput, RunFinishedOutcomeDto,
    SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput, SessionAlwaysGrant,
    SessionIdInput, SetSessionWorkspaceInput, ToolCallStatusDto, ToolResultContentDto,
    TraceStepStatusDto, profile_credential_key,
};

const TEST_CUSTOM_PROFILE_ID: &str = "anthropic-mock";
const TEST_PROFILE_NAME: &str = "Anthropic";
const TEST_MODEL: &str = "claude-sonnet-4-5";

fn anthropic_profile_input(
    model: &str,
    base_url: impl Into<String>,
    auth_mode: AuthModeDto,
    api_key: Option<SecretString>,
    clear_api_key: bool,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: TEST_CUSTOM_PROFILE_ID.to_owned(),
        name: TEST_PROFILE_NAME.to_owned(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: base_url.into(),
            auth_mode: Some(auth_mode),
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: Vec::new(),
        custom_models: vec![model.to_owned()],
        api_key,
        clear_api_key,
        activate: Some(true),
        preferred_model: Some(model.to_owned()),
    }
}

use super::common::{FaultDriver, MemoryDriver, TempDir, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("bridge", tag, Some("nested"))
}

fn make_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-bridge-test",
        driver.clone(),
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败"),
    );
    (runtime, driver)
}

#[derive(Debug, Clone)]
struct RecordedHttpRequest {
    headers: HashMap<String, String>,
    body: String,
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedHttpRequest {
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
    let mut headers = HashMap::new();
    for line in head.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "请求体未发完即关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    RecordedHttpRequest { headers, body }
}

enum MockResponse {
    Sse(String),
    Error {
        status: u16,
        body: String,
    },
    /// 发送完 `first_chunk` 后立刻断开连接，模拟流中途断连。
    MidStreamDrop(String),
    /// 发送完 `first_chunk` 后等待信号放行，用于并发重入、取消与 abort 测试。
    GatedSse {
        first_chunk: String,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        tail_chunk: String,
    },
}

async fn spawn_mock_server(
    responses: Vec<MockResponse>,
) -> (String, Arc<Mutex<Vec<RecordedHttpRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地监听地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(responses)));

    tokio::spawn(async move {
        loop {
            let next_resp = {
                let mut q = queue.lock().await;
                q.pop_front()
            };
            let Some(resp) = next_resp else {
                break;
            };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let recorded_req = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let req = read_http_request(&mut socket).await;
                recorded_req.lock().expect("记录请求锁中毒").push(req);
                match resp {
                    MockResponse::Sse(sse) => {
                        let raw = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        );
                        let _ = socket.write_all(raw.as_bytes()).await;
                    }
                    MockResponse::Error { status, body } => {
                        let raw = format!(
                            "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(raw.as_bytes()).await;
                    }
                    MockResponse::MidStreamDrop(first_chunk) => {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
                        let chunk = format!("{:x}\r\n{}\r\n", first_chunk.len(), first_chunk);
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(chunk.as_bytes()).await;
                        let _ = socket.flush().await;
                        // 不发 0\r\n\r\n 直接关闭 TCP 连接，制造流中途断连。
                        drop(socket);
                    }
                    MockResponse::GatedSse {
                        first_chunk,
                        entered,
                        release,
                        tail_chunk,
                    } => {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
                        let first = format!("{:x}\r\n{}\r\n", first_chunk.len(), first_chunk);
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(first.as_bytes()).await;
                        let _ = socket.flush().await;
                        entered.notify_waiters();
                        release.notified().await;
                        let tail = format!("{:x}\r\n{}\r\n0\r\n\r\n", tail_chunk.len(), tail_chunk);
                        let _ = socket.write_all(tail.as_bytes()).await;
                    }
                }
            });
        }
    });

    (base_url, recorded)
}

fn sse_text_turn(text: &str) -> String {
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{}\"}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        text
    )
}

fn sse_thinking_and_text_turn(
    thinking: &str,
    signature: &str,
    redacted_data: &str,
    text: &str,
) -> String {
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_think\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":15,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"thinking_delta\",\"thinking\":\"{}\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"signature_delta\",\"signature\":\"{}\"}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{{\"type\":\"redacted_thinking\",\"data\":\"{}\"}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":1}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":2,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":2,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{}\"}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":2}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":25}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        thinking, signature, redacted_data, text
    )
}

fn sse_tool_use_turn(tool_id: &str) -> String {
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_tool\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":8,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"{}\",\"name\":\"demo_tool\",\"input\":{{}}}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":4}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        tool_id
    )
}

struct CapturedStream {
    envelopes: Arc<Mutex<Vec<ChatStreamEnvelope>>>,
    raw_jsons: Arc<Mutex<Vec<String>>>,
    finished: Arc<Notify>,
    lock_active_at_finish: Arc<AtomicBool>,
}

fn capture_channel(runtime: Arc<ChatRuntime>) -> (Channel<ChatStreamEnvelope>, CapturedStream) {
    let envelopes = Arc::new(Mutex::new(Vec::new()));
    let raw_jsons = Arc::new(Mutex::new(Vec::new()));
    let finished = Arc::new(Notify::new());
    let lock_active_at_finish = Arc::new(AtomicBool::new(false));

    let env_clone = Arc::clone(&envelopes);
    let raw_clone = Arc::clone(&raw_jsons);
    let fin_clone = Arc::clone(&finished);
    let lock_flag = Arc::clone(&lock_active_at_finish);

    let channel = Channel::new(move |body: InvokeResponseBody| {
        if let InvokeResponseBody::Json(raw) = body {
            let parsed: ChatStreamEnvelope = serde_json::from_str(&raw).expect("通道 JSON 无效");
            let is_finish = matches!(parsed.event, ChatStreamEvent::RunFinished { .. });
            if is_finish {
                // 在收到 run_finished 的同一回调瞬间检查会话锁是否已经释放！
                if runtime.is_session_active(&parsed.session_id) {
                    lock_flag.store(true, Ordering::SeqCst);
                }
            }
            raw_clone.lock().expect("捕获原始流锁中毒").push(raw);
            env_clone.lock().expect("捕获信封锁中毒").push(parsed);
            if is_finish {
                fin_clone.notify_waiters();
            }
        }
        Ok(())
    });

    (
        channel,
        CapturedStream {
            envelopes,
            raw_jsons,
            finished,
            lock_active_at_finish,
        },
    )
}

async fn wait_finish(captured: &CapturedStream) {
    // 必须先注册 notified 监听并调用 enable()，再检查 envelopes，避免后台线程在两步之间
    // 触发 notify_waiters 导致丢唤醒超时。
    let notified = captured.finished.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    let already_done = captured
        .envelopes
        .lock()
        .expect("读取捕获信封锁中毒")
        .iter()
        .any(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }));
    if !already_done {
        tokio::time::timeout(Duration::from_secs(5), notified)
            .await
            .expect("等待 run_finished 超时");
    }
}

#[tokio::test]
async fn first_run_status_returns_platform_defaults_and_unconfigured_key() {
    let tmp = temp_dir("first-run");
    let (runtime, driver) = make_runtime(&tmp);

    let status = runtime.get_runtime_status().await;
    assert_eq!(status.platform, PlatformDto::current());
    assert_eq!(status.active_profile_id, None);
    assert_eq!(status.active_model, None);
    assert!(status.profiles.is_empty());
    assert_eq!(status.max_steps, None);
    assert_eq!(status.provider_presets.len(), 7);
    assert_eq!(
        status.provider_presets[0].id,
        ProviderPresetIdDto::Anthropic
    );
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);
    assert!(!tmp.providers_path().exists());

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "未配置任何服务商时发送".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect_err("未配置服务商时发送应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);

    let json_text = serde_json::to_string(&status).unwrap();
    assert!(!json_text.contains("apiKey\""));
    assert!(!json_text.contains("secret"));
}

#[tokio::test]
async fn save_provider_profile_persists_atomically_without_secrets_and_supports_retain_and_clear() {
    let tmp = temp_dir("config-persist");
    let (runtime, driver) = make_runtime(&tmp);

    let input = anthropic_profile_input(
        "claude-opus-4-1",
        "https://gateway.example.com/anthropic/",
        AuthModeDto::Bearer,
        Some(SecretString::new("sk-ant-secret-1")),
        false,
    );
    let debug_text = format!("{input:?}");
    assert!(!debug_text.contains("sk-ant-secret-1"));
    assert!(debug_text.contains("[REDACTED]"));

    let saved = runtime.save_provider_profile(input).await.unwrap();
    assert_eq!(
        saved.active_profile_id.as_deref(),
        Some(TEST_CUSTOM_PROFILE_ID)
    );
    assert_eq!(saved.active_model.as_deref(), Some("claude-opus-4-1"));
    let saved_mock = saved
        .profiles
        .iter()
        .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
        .expect("应包含已保存的自定义配置");
    assert_eq!(saved_mock.preset, ProviderPresetIdDto::Custom);
    assert_eq!(saved_mock.base_url, "https://gateway.example.com/anthropic");
    assert_eq!(
        saved_mock.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert!(saved_mock.api_key_configured);

    // 验证磁盘文件存在、无密钥明文、不含 maxSteps、父目录无残留临时文件
    let disk_text = std::fs::read_to_string(tmp.providers_path()).expect("应写入 providers.json");
    assert!(!disk_text.contains("sk-ant-secret-1"));
    assert!(!disk_text.contains("apiKey"));
    assert!(!disk_text.contains("maxSteps"));
    let parsed_disk: ProviderStoreConfig = serde_json::from_str(&disk_text).unwrap();
    assert_eq!(parsed_disk.active_model.as_deref(), Some("claude-opus-4-1"));
    let parent_files: Vec<String> = std::fs::read_dir(tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(parent_files, vec!["providers.json"]);

    // 重建 runtime 应自动恢复磁盘配置与钥匙串状态
    let reloaded = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-bridge-test",
            driver.clone(),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let reloaded_status = reloaded.get_runtime_status().await;
    assert_eq!(
        reloaded_status.active_model.as_deref(),
        Some("claude-opus-4-1")
    );
    let reloaded_mock = reloaded_status
        .profiles
        .iter()
        .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
        .unwrap();
    assert_eq!(
        reloaded_mock.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert!(reloaded_mock.api_key_configured);

    // 仅改 model 且省略 apiKey 时保留既有密钥
    let updated = runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://gateway.example.com/anthropic",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    assert_eq!(updated.active_model.as_deref(), Some("claude-sonnet-4-5"));
    assert!(
        updated
            .profiles
            .iter()
            .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
            .unwrap()
            .api_key_configured
    );
    let cred_key = profile_credential_key(TEST_CUSTOM_PROFILE_ID);
    assert_eq!(
        driver
            .get_password("zach-agent-bridge-test", &cred_key)
            .unwrap(),
        "sk-ant-secret-1"
    );

    // 传入 clearApiKey: true 后密钥删除且 apiKeyConfigured == false
    let cleared = runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://gateway.example.com/anthropic",
            AuthModeDto::ApiKey,
            None,
            true,
        ))
        .await
        .unwrap();
    assert!(
        !cleared
            .profiles
            .iter()
            .find(|p| p.id == TEST_CUSTOM_PROFILE_ID)
            .unwrap()
            .api_key_configured
    );
    assert!(matches!(
        driver.get_password("zach-agent-bridge-test", &cred_key),
        Err(keyring::Error::NoEntry)
    ));
}

#[tokio::test]
async fn save_provider_profile_rejects_invalid_inputs_without_side_effects() {
    let tmp = temp_dir("config-invalid");
    let (runtime, driver) = make_runtime(&tmp);

    // 先写入一组有效基线
    runtime
        .save_provider_profile(anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-baseline-1")),
            false,
        ))
        .await
        .unwrap();
    let baseline_disk = std::fs::read_to_string(tmp.providers_path()).unwrap();
    let calls_before = driver.calls.load(Ordering::SeqCst);

    let invalid_cases = vec![
        // 空串 / 纯空白 apiKey
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("")),
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("   \t\n ")),
            false,
        ),
        // 非空 apiKey 与 clearApiKey: true 互斥
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-new-2")),
            true,
        ),
        // 非 http/https 协议
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "file:///etc/passwd",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "ftp://api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        // 空 host / 畸形 URL
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https:///v1",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "http://",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        // 内嵌凭据段
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://user:pass@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://user@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://:pass@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        anthropic_profile_input(
            "claude-sonnet-4-5",
            "https://@api.example.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
        // 空模型名
        anthropic_profile_input(
            "   ",
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ),
    ];

    for bad in invalid_cases {
        let err = runtime
            .save_provider_profile(bad)
            .await
            .expect_err("非法配置必须被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput, "错误详情：{err:?}");
        assert!(!err.retryable);
    }

    // 钥匙串与磁盘文件均未被改写
    assert_eq!(driver.calls.load(Ordering::SeqCst), calls_before);
    assert_eq!(
        std::fs::read_to_string(tmp.providers_path()).unwrap(),
        baseline_disk
    );
    assert_eq!(
        driver
            .get_password(
                "zach-agent-bridge-test",
                &profile_credential_key(TEST_CUSTOM_PROFILE_ID)
            )
            .unwrap(),
        "sk-ant-baseline-1"
    );
}

#[tokio::test]
async fn send_message_streams_ordered_events_isolates_thinking_opaque_and_allows_immediate_continuation()
 {
    let tmp = temp_dir("multi-turn");
    let (runtime, _) = make_runtime(&tmp);

    let (base_url, recorded) = spawn_mock_server(vec![
        MockResponse::Sse(sse_thinking_and_text_turn(
            "推理过程文本",
            "sig_opaque_must_not_leak_001",
            "redacted_opaque_must_not_leak_002",
            "第一轮回复",
        )),
        MockResponse::Sse(sse_text_turn("第二轮回复")),
        MockResponse::Sse(sse_text_turn("第三轮立刻续聊")),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-key-001")),
            false,
        ))
        .await
        .unwrap();

    // 第 1 轮：sessionId = null
    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好，第一句".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .unwrap();
    wait_finish(&cap1).await;

    assert!(
        !cap1.lock_active_at_finish.load(Ordering::SeqCst),
        "run_finished 到达前必须已释放会话锁"
    );
    let envs1 = cap1.envelopes.lock().unwrap().clone();
    let seqs1: Vec<u64> = envs1.iter().map(|e| e.seq).collect();
    assert_eq!(seqs1, (0..envs1.len() as u64).collect::<Vec<_>>());
    assert!(
        envs1
            .iter()
            .all(|e| e.session_id == ack1.session_id && e.run_id == ack1.run_id)
    );
    assert!(matches!(envs1[0].event, ChatStreamEvent::RunStarted));
    let (committed_msg_id, committed_created_at) = match &envs1[1].event {
        ChatStreamEvent::UserMessageCommitted {
            message_id,
            turn_seq,
            created_at_ms,
        } => {
            assert_eq!(*turn_seq, 0);
            assert!(*created_at_ms > 0);
            (message_id.clone(), *created_at_ms)
        }
        other => panic!("第 2 条流事件应为 UserMessageCommitted，实际：{other:?}"),
    };
    assert!(matches!(
        &envs1[2].event,
        ChatStreamEvent::StepStarted {
            step_index: 0,
            model: Some(model),
        } if !model.is_empty()
    ));
    let detail_after_turn1 = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .expect("读取首轮会话详情失败");
    assert_eq!(detail_after_turn1.messages[0].id, committed_msg_id);
    assert_eq!(
        detail_after_turn1.messages[0].created_at_ms,
        committed_created_at
    );
    let live_finished_at = envs1
        .iter()
        .find_map(|e| match e.event {
            ChatStreamEvent::RunFinished { finished_at_ms, .. } => Some(finished_at_ms),
            _ => None,
        })
        .expect("应发出 RunFinished");
    assert_eq!(
        detail_after_turn1.messages[1].created_at_ms, live_finished_at,
        "实时 RunFinished.finished_at_ms 必须与历史投影助手时间毫秒级一致"
    );
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: Some(model),
            usage,
            ..
        } if !model.is_empty() && usage.input_tokens == 15
    )));
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ThinkingDelta { delta, .. } if delta == "推理过程文本"
    )));
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::TextDelta { delta, .. } if delta == "第一轮回复"
    )));
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::StepFinished { step_index: 0, usage, .. } if usage.input_tokens == 15
    )));
    // 加密推理块只投影为位置提示：第 1 轮 SSE 的 redacted_thinking 位于 block 1。
    let redacted: Vec<&ChatStreamEnvelope> = envs1
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::RedactedThinking { .. }))
        .collect();
    assert_eq!(redacted.len(), 1);
    assert!(matches!(
        redacted[0].event,
        ChatStreamEvent::RedactedThinking {
            step_index: 0,
            block_index: 1
        }
    ));
    assert_eq!(
        envs1
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs1.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            error: None,
            ..
        }
    ));

    // 所有发往前端的原始 JSON 不得含签名、ModelCompleted 或任何结构化密文字段；
    // `redacted_thinking` 事件标签本身允许出现（T-019 起作为位置提示下发）。
    let joined_raw1 = cap1.raw_jsons.lock().unwrap().join("\n");
    assert!(joined_raw1.contains("\"type\":\"redacted_thinking\""));
    for forbidden in [
        "sig_opaque_must_not_leak_001",
        "redacted_opaque_must_not_leak_002",
        "signature",
        "model_completed",
        "\"opaque\"",
        "\"payload\"",
        "\"item_id\"",
        "\"data\"",
    ] {
        assert!(
            !joined_raw1.contains(forbidden),
            "流式 DTO 泄露了禁止字段 `{forbidden}`：{joined_raw1}"
        );
    }

    // 第 2 轮：携带同一 sessionId，并在收到 run_finished 的同一回调立即唤醒第 3 轮验证不误报 RUN_ALREADY_ACTIVE
    let turn3_ready = Arc::new(Notify::new());
    let turn3_ready_cb = Arc::clone(&turn3_ready);
    let runtime_cb = Arc::clone(&runtime);
    let lock_leaked_turn2 = Arc::new(AtomicBool::new(false));
    let lock_leaked_turn2_cb = Arc::clone(&lock_leaked_turn2);

    let ch2 = Channel::new(move |body: InvokeResponseBody| {
        if let InvokeResponseBody::Json(raw) = body {
            let parsed: ChatStreamEnvelope = serde_json::from_str(&raw).unwrap();
            if matches!(parsed.event, ChatStreamEvent::RunFinished { .. }) {
                if runtime_cb.is_session_active(&parsed.session_id) {
                    lock_leaked_turn2_cb.store(true, Ordering::SeqCst);
                }
                turn3_ready_cb.notify_one();
            }
        }
        Ok(())
    });

    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "继续第二句".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .unwrap();
    assert_eq!(ack2.session_id, ack1.session_id);
    assert_ne!(ack2.run_id, ack1.run_id);

    // 收到第 2 轮 run_finished 瞬间立刻发起第 3 轮，绝不报 RUN_ALREADY_ACTIVE
    tokio::time::timeout(Duration::from_secs(5), turn3_ready.notified())
        .await
        .expect("等待第 2 轮完成超时");
    assert!(!lock_leaked_turn2.load(Ordering::SeqCst));

    let (ch3, cap3) = capture_channel(Arc::clone(&runtime));
    let ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "立刻第三句".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .expect("收到 run_finished 后立刻续聊不应误报 RUN_ALREADY_ACTIVE");
    assert_eq!(ack3.session_id, ack1.session_id);
    wait_finish(&cap3).await;

    // 检查 mock server 收到的第 2 轮请求：包含第 1 轮用户消息、助手 thinking+signature、redacted_thinking 与文本
    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 3);
    assert_eq!(
        reqs[0].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-valid-key-001")
    );
    let body2: Value = serde_json::from_str(&reqs[1].body).unwrap();
    let messages2 = body2["messages"].as_array().unwrap();
    assert_eq!(messages2.len(), 3);
    assert_eq!(messages2[0]["role"], "user");
    assert_eq!(messages2[1]["role"], "assistant");
    let assistant_blocks = messages2[1]["content"].as_array().unwrap();
    assert!(
        assistant_blocks.iter().any(|b| b["type"] == "thinking"
            && b["thinking"] == "推理过程文本"
            && b["signature"] == "sig_opaque_must_not_leak_001"),
        "第 2 轮必须向模型回传带签名的 thinking 块：{assistant_blocks:?}"
    );
    assert!(
        assistant_blocks
            .iter()
            .any(|b| b["type"] == "redacted_thinking"
                && b["data"] == "redacted_opaque_must_not_leak_002"),
        "第 2 轮必须回传 redacted_thinking 块：{assistant_blocks:?}"
    );

    // 切换为 Bearer 模式指向新本地端口时须显式传新 apiKey，应发送 Authorization: Bearer 头而非 x-api-key
    let (bearer_url, bearer_recorded) =
        spawn_mock_server(vec![MockResponse::Sse(sse_text_turn("bearer ok"))]).await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            bearer_url,
            AuthModeDto::Bearer,
            Some(SecretString::new("sk-ant-valid-key-001")),
            false,
        ))
        .await
        .unwrap();
    let (ch_bearer, cap_bearer) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证 bearer".into(),
                workspace_root: None,
            },
            ch_bearer,
        )
        .await
        .unwrap();
    wait_finish(&cap_bearer).await;
    let bearer_reqs = bearer_recorded.lock().unwrap().clone();
    assert_eq!(bearer_reqs.len(), 1);
    assert_eq!(
        bearer_reqs[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-valid-key-001")
    );
    assert!(!bearer_reqs[0].headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn send_message_synchronously_rejects_precheck_failures_and_reentry() {
    let tmp = temp_dir("sync-reject");
    let (runtime, _) = make_runtime(&tmp);

    // 1. 空消息被同步拒绝且无 Channel 事件、不建会话
    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "   \n ".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect_err("空白消息应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());

    // 2. 已保存服务商但缺失密钥返回 MISSING_API_KEY，不建空会话、不发 run_finished
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect_err("缺失密钥应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::MissingApiKey);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());

    // 2b. 钥匙串内仅存纯空白字符串时同步返回 MISSING_API_KEY 且状态视作未配置
    let blank_driver = Arc::new(MemoryDriver::default());
    let blank_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-blank",
        Arc::clone(&blank_driver) as Arc<dyn KeychainDriver>,
    ));
    let blank_runtime = Arc::new(
        ChatRuntime::with_components(tmp.path.join("blank-cfg"), blank_creds, no_proxy_client())
            .unwrap(),
    );
    blank_runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    blank_driver
        .set_password(
            "zach-agent-blank",
            &profile_credential_key(TEST_CUSTOM_PROFILE_ID),
            "   \t\n ",
        )
        .unwrap();
    assert!(!blank_runtime.get_runtime_status().await.profiles[0].api_key_configured);
    let (ch_blank, cap_blank) = capture_channel(Arc::clone(&blank_runtime));
    let err_blank = blank_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
            },
            ch_blank,
        )
        .await
        .expect_err("空白密钥条目应同步返回 MISSING_API_KEY");
    assert_eq!(err_blank.code, IpcErrorCode::MissingApiKey);
    assert!(cap_blank.envelopes.lock().unwrap().is_empty());
    assert!(
        blank_runtime
            .storage()
            .list_sessions()
            .await
            .unwrap()
            .is_empty()
    );

    // 3. 钥匙串故障返回 CREDENTIAL_ERROR，不建空会话、不发 run_finished
    let fault_cfg_dir = tmp.path.join("fault-cfg");
    std::fs::create_dir_all(&fault_cfg_dir).unwrap();
    std::fs::write(
        fault_cfg_dir.join("providers.json"),
        json!({
            "activeProfileId": TEST_CUSTOM_PROFILE_ID,
            "activeModel": TEST_MODEL,
            "profiles": [{
                "id": TEST_CUSTOM_PROFILE_ID,
                "name": TEST_PROFILE_NAME,
                "preset": "anthropic",
                "syncedModels": [],
                "customModels": [TEST_MODEL]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let fault_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-fault",
        Arc::new(FaultDriver::locked()),
    ));
    let fault_runtime = Arc::new(
        ChatRuntime::with_components(fault_cfg_dir, fault_creds, no_proxy_client()).unwrap(),
    );
    let (ch, cap) = capture_channel(Arc::clone(&fault_runtime));
    let err = fault_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .expect_err("钥匙串报错应返回 CREDENTIAL_ERROR");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(
        fault_runtime
            .storage()
            .list_sessions()
            .await
            .unwrap()
            .is_empty()
    );

    // 4. 不存在的 sessionId 返回 INVALID_INPUT
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::GatedSse {
            first_chunk: concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半句\"}}\n\n",
            )
            .into(),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            tail_chunk: concat!(
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: message_delta\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
                "event: message_stop\n",
                "data: {\"type\":\"message_stop\"}\n\n",
            )
            .into(),
        },
        MockResponse::Sse(sse_text_turn("独立会话不阻塞")),
    ])
    .await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-reentry")),
            false,
        ))
        .await
        .unwrap();

    let (ch_missing, _) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some("nonexistent-session".into()),
                content: "你好".into(),
                workspace_root: None,
            },
            ch_missing,
        )
        .await
        .expect_err("不存在的 sessionId 应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    // 5. 同会话并发重入报 RUN_ALREADY_ACTIVE；不同会话互不阻塞
    let (ch_active, cap_active) = capture_channel(Arc::clone(&runtime));
    let ack_active = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "慢请求".into(),
                workspace_root: None,
            },
            ch_active,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("应已进入挂起流");

    let (ch_reentry, cap_reentry) = capture_channel(Arc::clone(&runtime));
    let reentry_err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack_active.session_id.clone()),
                content: "重入消息".into(),
                workspace_root: None,
            },
            ch_reentry,
        )
        .await
        .expect_err("同会话并发应被拒绝");
    assert_eq!(reentry_err.code, IpcErrorCode::RunAlreadyActive);
    assert!(cap_reentry.envelopes.lock().unwrap().is_empty());

    // 不同会话互不阻塞
    let (ch_other, cap_other) = capture_channel(Arc::clone(&runtime));
    let ack_other = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "另一个会话".into(),
                workspace_root: None,
            },
            ch_other,
        )
        .await
        .expect("不同会话不应被阻塞");
    assert_ne!(ack_other.session_id, ack_active.session_id);
    wait_finish(&cap_other).await;

    release.notify_waiters();
    wait_finish(&cap_active).await;
}

#[tokio::test]
async fn cancel_run_is_idempotent_and_converges_to_single_cancelled_terminal() {
    let tmp = temp_dir("cancel-run");
    let (runtime, _) = make_runtime(&tmp);

    // 空白 sessionId 与空白 runId 必须同步报 INVALID_INPUT
    let blank_sid_err = runtime
        .cancel_run(CancelRunInput {
            session_id: "   ".into(),
            run_id: None,
        })
        .expect_err("空白 sessionId 应报 INVALID_INPUT");
    assert_eq!(blank_sid_err.code, IpcErrorCode::InvalidInput);
    let blank_rid_err = runtime
        .cancel_run(CancelRunInput {
            session_id: "sess-1".into(),
            run_id: Some("  \t ".into()),
        })
        .expect_err("空白 runId 应报 INVALID_INPUT");
    assert_eq!(blank_rid_err.code, IpcErrorCode::InvalidInput);

    // 不存在的会话直接返回 accepted: false
    let miss = runtime
        .cancel_run(CancelRunInput {
            session_id: "unknown-session".into(),
            run_id: None,
        })
        .unwrap();
    assert!(!miss.accepted);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let entered2 = Arc::new(Notify::new());
    let release2 = Arc::new(Notify::new());
    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::GatedSse {
            first_chunk: concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_cancel\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"生成中\"}}\n\n",
            )
            .into(),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            tail_chunk: "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
        },
        MockResponse::GatedSse {
            first_chunk: concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_cancel_2\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"省略 runId 取消\"}}\n\n",
            )
            .into(),
            entered: Arc::clone(&entered2),
            release: Arc::clone(&release2),
            tail_chunk: "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
        },
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-cancel-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写一篇长文".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("流应已开始");

    // 不匹配的 runId 不应误取消当前运行
    let wrong_run = runtime
        .cancel_run(CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some("run-other".into()),
        })
        .unwrap();
    assert!(!wrong_run.accepted);

    let ok_cancel = runtime
        .cancel_run(CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some(ack.run_id.clone()),
        })
        .unwrap();
    assert!(ok_cancel.accepted);

    wait_finish(&cap).await;
    assert!(!cap.lock_active_at_finish.load(Ordering::SeqCst));

    let envs = cap.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            error: None,
            ..
        }
    ));

    // 已结束运行再次取消幂等返回 accepted: false
    let after_done = runtime
        .cancel_run(CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some(ack.run_id),
        })
        .unwrap();
    assert!(!after_done.accepted);
    release.notify_waiters();

    // 活跃运行期间省略 runId（runId: null）同样应接受取消并收敛到唯一 run_finished(cancelled)
    let (ch2, cap2) = capture_channel(Arc::clone(&runtime));
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id),
                content: "省略 runId 取消测试".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered2.notified())
        .await
        .expect("第 2 个挂起流应已开始");

    let omitted_run_id_cancel = runtime
        .cancel_run(CancelRunInput {
            session_id: ack2.session_id,
            run_id: None,
        })
        .unwrap();
    assert!(
        omitted_run_id_cancel.accepted,
        "活跃运行期间省略 runId 必须取消成功"
    );
    wait_finish(&cap2).await;
    assert!(!cap2.lock_active_at_finish.load(Ordering::SeqCst));
    let envs2 = cap2.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            error: None,
            ..
        }
    ));
    release2.notify_waiters();
}

#[tokio::test]
async fn provider_401_and_midstream_drop_emit_single_redacted_failed_terminal() {
    let tmp = temp_dir("provider-errors");
    let (runtime, _) = make_runtime(&tmp);

    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::Error {
            status: 401,
            body: json!({
                "type": "error",
                "error": {
                    "type": "authentication_error",
                    "message": "bad key sk-ant-leaked-401-99999 Bearer gw_tok_401 x-api-key: raw_401 authorization: auth_401"
                }
            })
            .to_string(),
        },
        MockResponse::MidStreamDrop(
            concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_drop\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"截断前\"}}\n\n",
            )
            .into(),
        ),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-leaked-401-99999")),
            false,
        ))
        .await
        .unwrap();

    // 1. HTTP 401 携带伪造密钥片段 -> 唯一 run_finished(failed) + PROVIDER_ERROR + 全脱敏 + 锁先释放
    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 401".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .unwrap();
    wait_finish(&cap1).await;
    assert!(!cap1.lock_active_at_finish.load(Ordering::SeqCst));

    let envs1 = cap1.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs1
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    let ChatStreamEvent::RunFinished {
        outcome: RunFinishedOutcomeDto::Failed,
        error: Some(err1),
        ..
    } = &envs1.last().unwrap().event
    else {
        panic!("期望 RunFinished(Failed)，实际：{:?}", envs1.last());
    };
    assert_eq!(err1.code, IpcErrorCode::ProviderError);
    assert!(!err1.retryable);
    for leak in [
        "sk-ant-leaked-401-99999",
        "gw_tok_401",
        "raw_401",
        "auth_401",
    ] {
        assert!(
            !err1.message.contains(leak),
            "401 错误泄露 `{leak}`：{err1:?}"
        );
    }

    // 2. 流中途断连 -> 唯一 run_finished(failed) + PROVIDER_ERROR + 锁先释放
    let (ch2, cap2) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发断连".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .unwrap();
    wait_finish(&cap2).await;
    assert!(!cap2.lock_active_at_finish.load(Ordering::SeqCst));

    let envs2 = cap2.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    let ChatStreamEvent::RunFinished {
        outcome: RunFinishedOutcomeDto::Failed,
        error: Some(err2),
        ..
    } = &envs2.last().unwrap().event
    else {
        panic!("期望断连 RunFinished(Failed)，实际：{:?}", envs2.last());
    };
    assert_eq!(err2.code, IpcErrorCode::ProviderError);
}

#[tokio::test]
async fn max_steps_exceeded_unlocks_before_single_terminal_event() {
    let tmp = temp_dir("max-steps");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-max-steps",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_max_steps(2),
    );

    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::Sse(sse_tool_use_turn("toolu_1")),
        MockResponse::Sse(sse_tool_use_turn("toolu_2")),
    ])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-max-steps")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "循环工具调用".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .unwrap();
    wait_finish(&cap).await;
    assert!(!cap.lock_active_at_finish.load(Ordering::SeqCst));

    let envs = cap.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::MaxStepsExceeded,
            error: None,
            ..
        }
    ));
}

struct PanickingLoadStorage {
    inner: InMemoryStorage,
    should_panic: AtomicBool,
}

impl Storage for PanickingLoadStorage {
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
        if self.should_panic.load(Ordering::SeqCst) {
            Box::pin(async { panic!("模拟后台任务 panic") })
        } else {
            self.inner.load_messages(session_id)
        }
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
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        self.inner.delete_session(session_id)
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
async fn background_panic_and_abort_unlock_before_single_fallback_failed_terminal() {
    // 场景 A：后台任务 panic
    let tmp_panic = temp_dir("panic-guard");
    let driver_p = Arc::new(MemoryDriver::default());
    let creds_p = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-panic",
        driver_p,
    ));
    let panic_storage = Arc::new(PanickingLoadStorage {
        inner: InMemoryStorage::new(),
        should_panic: AtomicBool::new(true),
    });
    let runtime_p = Arc::new(
        ChatRuntime::with_components(tmp_panic.config_dir(), creds_p, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&panic_storage) as Arc<dyn Storage>),
    );
    let (base_url_p, _) =
        spawn_mock_server(vec![MockResponse::Sse(sse_text_turn("恢复成功"))]).await;
    runtime_p
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_p,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-panic-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch_p, cap_p) = capture_channel(Arc::clone(&runtime_p));
    let ack_p = runtime_p
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 panic".into(),
                workspace_root: None,
            },
            ch_p,
        )
        .await
        .unwrap();
    wait_finish(&cap_p).await;

    assert!(
        !cap_p.lock_active_at_finish.load(Ordering::SeqCst),
        "panic 兜底发终态前必须已释放会话锁"
    );
    let envs_p = cap_p.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs_p
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        &envs_p.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            error: Some(err),
            ..
        } if err.code == IpcErrorCode::InternalError && !err.retryable
    ));

    // 关闭 panic 开关后同一会话可立即续聊
    panic_storage.should_panic.store(false, Ordering::SeqCst);
    let (ch_recover, cap_recover) = capture_channel(Arc::clone(&runtime_p));
    runtime_p
        .send_message(
            SendMessageInput {
                session_id: Some(ack_p.session_id),
                content: "panic 后恢复".into(),
                workspace_root: None,
            },
            ch_recover,
        )
        .await
        .expect("panic 兜底释放锁后同会话应可立即续聊");
    wait_finish(&cap_recover).await;

    // 场景 B：后台任务 abort
    let tmp_abort = temp_dir("abort-guard");
    let (runtime_a, _) = make_runtime(&tmp_abort);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url_a, _) = spawn_mock_server(vec![
        MockResponse::GatedSse {
            first_chunk: concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_abort\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
            )
            .into(),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            tail_chunk: "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
        },
        MockResponse::Sse(sse_text_turn("abort 后恢复")),
    ])
    .await;
    runtime_a
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_a,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-abort-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch_a, cap_a) = capture_channel(Arc::clone(&runtime_a));
    let (ack_a, handle_a) = runtime_a
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "将被 abort".into(),
                workspace_root: None,
            },
            ch_a,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("应已进入阻塞流");

    handle_a.abort();
    wait_finish(&cap_a).await;
    assert!(
        !cap_a.lock_active_at_finish.load(Ordering::SeqCst),
        "abort 兜底发终态前必须已释放会话锁"
    );
    let envs_a = cap_a.envelopes.lock().unwrap().clone();
    assert_eq!(
        envs_a
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        &envs_a.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            error: Some(err),
            ..
        } if err.code == IpcErrorCode::InternalError && !err.retryable
    ));

    // abort 后同一会话可立即续聊
    let (ch_after_abort, cap_after_abort) = capture_channel(Arc::clone(&runtime_a));
    runtime_a
        .send_message(
            SendMessageInput {
                session_id: Some(ack_a.session_id),
                content: "abort 后续聊".into(),
                workspace_root: None,
            },
            ch_after_abort,
        )
        .await
        .expect("abort 兜底释放锁后同会话应可立即续聊");
    wait_finish(&cap_after_abort).await;
    release.notify_waiters();
}

#[tokio::test]
async fn corrupt_providers_json_falls_back_to_defaults_and_subsequent_save_recovers() {
    let tmp = temp_dir("corrupt-config");
    let providers_path = tmp.providers_path();
    std::fs::create_dir_all(providers_path.parent().unwrap()).unwrap();

    // 1. 语法损坏 JSON 回退空默认配置（不预置默认服务商与模型）
    std::fs::write(&providers_path, "{ not valid json").unwrap();
    let (runtime, driver) = make_runtime(&tmp);
    let status = runtime.get_runtime_status().await;
    assert_eq!(status.active_profile_id, None);
    assert_eq!(status.active_model, None);
    assert!(status.profiles.is_empty());
    assert_eq!(status.max_steps, None);
    assert_eq!(status.provider_presets.len(), 7);
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);

    // 2. 旧单配置格式或语法合法但语义非法（file:// URL、凭据内嵌、悬空 activeProfileId）均回退空默认
    for invalid_json in [
        json!({
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "baseUrl": "file:///etc/passwd",
            "authMode": "api_key"
        }),
        json!({
            "activeProfileId": "missing-id",
            "activeModel": "claude-sonnet-4-5",
            "profiles": []
        }),
        json!({
            "activeProfileId": "p1",
            "activeModel": "claude-sonnet-4-5",
            "profiles": [{
                "id": "p1",
                "name": "P1",
                "protocol": "anthropic_messages",
                "baseUrl": "https://user:pass@api.example.com",
                "anthropic": { "authMode": "api_key" },
                "syncedModels": [],
                "customModels": ["claude-sonnet-4-5"]
            }]
        }),
    ] {
        std::fs::write(&providers_path, invalid_json.to_string()).unwrap();
        let (reloaded, reloaded_driver) = make_runtime(&tmp);
        let reloaded_status = reloaded.get_runtime_status().await;
        assert_eq!(reloaded_status.active_profile_id, None);
        assert_eq!(reloaded_status.active_model, None);
        assert!(reloaded_status.profiles.is_empty());
        assert_eq!(reloaded_driver.calls.load(Ordering::SeqCst), 0);
    }

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "https://api.anthropic.com",
            AuthModeDto::ApiKey,
            None,
            false,
        ))
        .await
        .unwrap();
    let recovered: ProviderStoreConfig =
        serde_json::from_str(&std::fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(
        recovered.active_profile_id.as_deref(),
        Some(TEST_CUSTOM_PROFILE_ID)
    );
    assert_eq!(recovered.active_model.as_deref(), Some(TEST_MODEL));
    assert_eq!(recovered.profiles.len(), 1);
}

fn make_sqlite_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-sqlite-bridge-test",
        driver.clone(),
    ));
    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开 SQLite 失败"));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage),
    );
    (runtime, driver)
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

        let (channel, _events) = capture_channel(Arc::clone(&runtime));
        let (ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: "你好，请记住这个项目".into(),
                    workspace_root: None,
                },
                channel,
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
    let (channel2, _events2) = capture_channel(Arc::clone(&restarted));
    let (_ack2, handle2) = restarted
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "继续上一轮".into(),
                workspace_root: None,
            },
            channel2,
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

struct GatedDeleteStorage {
    inner: InMemoryStorage,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Storage for GatedDeleteStorage {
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
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let inner = self.inner.clone();
        let sid = session_id.to_owned();
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            inner.delete_session(&sid).await
        })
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

struct GatedCredentialStore {
    secret: String,
    entered: Arc<Notify>,
    release: Arc<Notify>,
    should_gate: AtomicBool,
}

impl CredentialStore for GatedCredentialStore {
    fn get_secret<'a>(
        &'a self,
        _key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let gate = self.should_gate.swap(false, Ordering::SeqCst);
        let secret = self.secret.clone();
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            if gate {
                entered.notify_one();
                release.notified().await;
            }
            Ok(Some(SecretString::new(secret)))
        })
    }

    fn set_secret<'a>(
        &'a self,
        _key: &'a str,
        _secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn delete_secret<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[tokio::test]
async fn toctou_delete_and_send_message_race_is_mutually_exclusive_and_never_leaks_slots() {
    // 场景 A：活跃运行期间拒绝 delete_session（RUN_ALREADY_ACTIVE），运行结束后放行。
    let tmp_a = temp_dir("toctou-running");
    let entered_sse = Arc::new(Notify::new());
    let release_sse = Arc::new(Notify::new());
    let (base_url_a, _) = spawn_mock_server(vec![MockResponse::GatedSse {
        first_chunk: concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_a\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        )
        .into(),
        entered: Arc::clone(&entered_sse),
        release: Arc::clone(&release_sse),
        tail_chunk: concat!(
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        )
        .into(),
    }])
    .await;
    let (runtime_a, _) = make_runtime(&tmp_a);
    runtime_a
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_a,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-toctou-a")),
            false,
        ))
        .await
        .unwrap();

    let (ch_a, _) = capture_channel(Arc::clone(&runtime_a));
    let (ack_a, handle_a) = runtime_a
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "运行中禁止删除".into(),
                workspace_root: None,
            },
            ch_a,
        )
        .await
        .unwrap();
    entered_sse.notified().await;

    let del_while_running = runtime_a
        .delete_session(SessionIdInput {
            session_id: ack_a.session_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(del_while_running.code, IpcErrorCode::RunAlreadyActive);

    release_sse.notify_one();
    handle_a.await.unwrap();

    assert!(
        runtime_a
            .delete_session(SessionIdInput {
                session_id: ack_a.session_id.clone(),
            })
            .await
            .unwrap()
            .deleted
    );

    // 场景 B：delete_session 持 Deleting 槽位期间，并发 send_message 与重复 delete_session 均报 RUN_ALREADY_ACTIVE。
    let tmp_b = temp_dir("toctou-deleting");
    let del_entered = Arc::new(Notify::new());
    let del_release = Arc::new(Notify::new());
    let gated_storage = Arc::new(GatedDeleteStorage {
        inner: InMemoryStorage::new(),
        entered: Arc::clone(&del_entered),
        release: Arc::clone(&del_release),
    });
    gated_storage
        .create_session(SessionRecord {
            id: "sess-del-gate".into(),
            title: "删除互斥测试".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();

    let driver_b = Arc::new(MemoryDriver::default());
    let creds_b = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-toctou-b",
        driver_b,
    ));
    let runtime_b = Arc::new(
        ChatRuntime::with_components(tmp_b.config_dir(), creds_b, no_proxy_client())
            .unwrap()
            .with_storage(gated_storage as Arc<dyn Storage>),
    );
    runtime_b
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "http://127.0.0.1:9",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-toctou-b")),
            false,
        ))
        .await
        .unwrap();

    let rt_for_del = Arc::clone(&runtime_b);
    let del_task = tokio::spawn(async move {
        rt_for_del
            .delete_session(SessionIdInput {
                session_id: "sess-del-gate".into(),
            })
            .await
    });
    del_entered.notified().await;

    let (ch_b, _) = capture_channel(Arc::clone(&runtime_b));
    let send_during_del = runtime_b
        .send_message(
            SendMessageInput {
                session_id: Some("sess-del-gate".into()),
                content: "并发发消息".into(),
                workspace_root: None,
            },
            ch_b,
        )
        .await
        .unwrap_err();
    assert_eq!(send_during_del.code, IpcErrorCode::RunAlreadyActive);

    let dup_del = runtime_b
        .delete_session(SessionIdInput {
            session_id: "sess-del-gate".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(dup_del.code, IpcErrorCode::RunAlreadyActive);

    assert!(
        !runtime_b
            .cancel_run(CancelRunInput {
                session_id: "sess-del-gate".into(),
                run_id: None,
            })
            .unwrap()
            .accepted,
        "Deleting 槽位不应响应 cancel_run"
    );

    del_release.notify_one();
    assert!(del_task.await.unwrap().unwrap().deleted);
    assert!(!runtime_b.is_session_active("sess-del-gate"));

    // 场景 C：预检 get_session 通过后、try_acquire 前被并发 delete_session 删掉，
    // 拿锁后的二次 get_session 必须立即释放 Running 槽位并返回 INVALID_INPUT。
    let tmp_c = temp_dir("toctou-window");
    let cred_entered = Arc::new(Notify::new());
    let cred_release = Arc::new(Notify::new());
    let gated_creds = Arc::new(GatedCredentialStore {
        secret: "sk-ant-toctou-c".into(),
        entered: Arc::clone(&cred_entered),
        release: Arc::clone(&cred_release),
        should_gate: AtomicBool::new(true),
    });
    let storage_c = Arc::new(InMemoryStorage::new());
    storage_c
        .create_session(SessionRecord {
            id: "sess-race-window".into(),
            title: "窗口期被删会话".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    std::fs::create_dir_all(tmp_c.config_dir()).unwrap();
    std::fs::write(
        tmp_c.providers_path(),
        json!({
            "activeProfileId": TEST_CUSTOM_PROFILE_ID,
            "activeModel": TEST_MODEL,
            "profiles": [{
                "id": TEST_CUSTOM_PROFILE_ID,
                "name": TEST_PROFILE_NAME,
                "preset": "anthropic",
                "syncedModels": [],
                "customModels": [TEST_MODEL]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let runtime_c = Arc::new(
        ChatRuntime::with_components(
            tmp_c.config_dir(),
            gated_creds as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap()
        .with_storage(storage_c as Arc<dyn Storage>),
    );

    let rt_for_send = Arc::clone(&runtime_c);
    let send_task = tokio::spawn(async move {
        let (ch_c, _) = capture_channel(Arc::clone(&rt_for_send));
        rt_for_send
            .send_message(
                SendMessageInput {
                    session_id: Some("sess-race-window".into()),
                    content: "窗口期并发消息".into(),
                    workspace_root: None,
                },
                ch_c,
            )
            .await
    });

    // 等 send_message 通过首次 get_session 并停在 get_secret 处，此时删除该会话。
    cred_entered.notified().await;
    assert!(
        runtime_c
            .delete_session(SessionIdInput {
                session_id: "sess-race-window".into(),
            })
            .await
            .unwrap()
            .deleted
    );
    cred_release.notify_one();

    let race_err = send_task.await.unwrap().unwrap_err();
    assert_eq!(
        race_err.code,
        IpcErrorCode::InvalidInput,
        "拿锁后二次查库发现会话已被删除必须报 INVALID_INPUT"
    );
    assert!(
        !runtime_c.is_session_active("sess-race-window"),
        "二次查库失败必须立即释放 Running 槽位，不得遗留僵尸锁"
    );
    // 验证释放后再次调用 delete_session 不会撞 RUN_ALREADY_ACTIVE。
    assert!(
        !runtime_c
            .delete_session(SessionIdInput {
                session_id: "sess-race-window".into(),
            })
            .await
            .unwrap()
            .deleted
    );
}

// --- T-019：mock 工具全链路（流式 tool_call_* 脱敏、Trace 落盘、取消/报错收口与历史步骤投影） ---

fn sse_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// 先输出 1 个 `redacted_thinking` 块，再输出带入参的 `tool_use` 块。
fn sse_redacted_then_tool_use(tool_id: &str, tool_name: &str, args: &Value) -> String {
    [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_tool","model":"claude-sonnet-4-5","usage":{"input_tokens":21,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"redacted_opaque_must_not_leak_003"}}),
        ),
        sse_event("content_block_stop", &json!({"type":"content_block_stop","index":0})),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":tool_id,"name":tool_name,"input":{}}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":args.to_string()}}),
        ),
        sse_event("content_block_stop", &json!({"type":"content_block_stop","index":1})),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":6}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat()
}

enum ToolScript {
    Output(ToolOutput),
    HostError(&'static str),
    /// 通知已进入执行后永久挂起，由运行时取消竞速退出。
    HangAfter(Arc<Notify>),
    /// 依次发出指定增量后返回最终输出。
    StreamThenOutput {
        deltas: Vec<(agent_core::ToolOutputChannel, &'static str)>,
        output: ToolOutput,
    },
    /// 发出部分增量并通知已进入后挂起，验证取消路径下的增量位置与残行不补发。
    StreamThenHang {
        deltas: Vec<(agent_core::ToolOutputChannel, &'static str)>,
        entered: Arc<Notify>,
    },
}

struct ScriptedTool {
    name: &'static str,
    script: ToolScript,
}

impl Tool for ScriptedTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.into(),
            description: "T-019 全链路测试工具".into(),
            input_schema: json!({"type": "object"}),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        match &self.script {
            ToolScript::Output(output) => Box::pin(std::future::ready(Ok(output.clone()))),
            ToolScript::HostError(message) => Box::pin(std::future::ready(Err(CoreError::Tool {
                tool_name: self.name.into(),
                message: (*message).into(),
            }))),
            ToolScript::HangAfter(entered) => {
                entered.notify_one();
                Box::pin(std::future::pending())
            }
            ToolScript::StreamThenOutput { deltas, output } => {
                let deltas = deltas.clone();
                let output = output.clone();
                Box::pin(async move {
                    for (channel, text) in deltas {
                        progress.emit(agent_core::ToolOutputDelta {
                            channel,
                            text: text.into(),
                        });
                    }
                    Ok(output)
                })
            }
            ToolScript::StreamThenHang { deltas, entered } => {
                let deltas = deltas.clone();
                let entered = Arc::clone(entered);
                Box::pin(async move {
                    for (channel, text) in deltas {
                        progress.emit(agent_core::ToolOutputDelta {
                            channel,
                            text: text.into(),
                        });
                        // 让出一次调度以便运行时把增量发到前端后再通知测试触发取消。
                        tokio::task::yield_now().await;
                    }
                    entered.notify_one();
                    std::future::pending::<Result<ToolOutput, CoreError>>().await
                })
            }
        }
    }
}

fn make_sqlite_runtime_with_tool(tmp: &TempDir, tool: ScriptedTool) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-trace-bridge-test",
        driver,
    ));
    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开 SQLite 失败"));
    Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage)
            .with_tools(vec![Arc::new(tool) as Arc<dyn Tool>]),
    )
}

async fn configure_mock(runtime: &ChatRuntime, responses: Vec<MockResponse>) {
    let (base_url, _recorded) = spawn_mock_server(responses).await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-valid-key-019")),
            false,
        ))
        .await
        .expect("保存测试连接配置失败");
}

const TOOL_SECRET_ARGS: &str = "sk-ant-api03-TOOLARGSECRET019";
const TOOL_SECRET_OUTPUT: &str = "ghp_ToolOutputLeak0123456789abcdefAB";

fn secret_tool_args() -> Value {
    json!({
        "path": "README.md",
        "api_key": TOOL_SECRET_ARGS,
        "mirror": "https://deploy:hunter2@git.example.com/repo.git"
    })
}

fn assert_no_tool_secrets(raw: &str) {
    for leak in [
        TOOL_SECRET_ARGS,
        TOOL_SECRET_OUTPUT,
        "deploy:hunter2@",
        "redacted_opaque_must_not_leak_003",
        "\"opaque\"",
        "\"payload\"",
        "\"item_id\"",
        "\"data\"",
    ] {
        assert!(!raw.contains(leak), "前端可见 JSON 泄露 `{leak}`：{raw}");
    }
}

#[tokio::test]
async fn mock_tool_run_streams_redacted_tool_events_and_projects_persisted_steps() {
    let tmp = temp_dir("trace-full-chain");
    let runtime = make_sqlite_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "read_file",
            script: ToolScript::Output(ToolOutput {
                content: vec![ToolResultContent::Text(format!(
                    "token={TOOL_SECRET_OUTPUT} 内容正常"
                ))],
                is_error: false,
            }),
        },
    );
    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(sse_redacted_then_tool_use(
                "toolu_019",
                "read_file",
                &secret_tool_args(),
            )),
            MockResponse::Sse(sse_text_turn("读取完成")),
        ],
    )
    .await;

    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "读一下 README".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured).await;

    let envelopes = captured.envelopes.lock().unwrap().clone();
    let kinds: Vec<&str> = envelopes
        .iter()
        .filter_map(|e| match &e.event {
            ChatStreamEvent::RedactedThinking { .. } => Some("redacted_thinking"),
            ChatStreamEvent::ModelFinished { .. } => Some("model_finished"),
            ChatStreamEvent::ToolCallStarted { .. } => Some("tool_call_started"),
            ChatStreamEvent::ToolCallFinished { .. } => Some("tool_call_finished"),
            ChatStreamEvent::StepFinished { .. } => Some("step_finished"),
            ChatStreamEvent::RunFinished { .. } => Some("run_finished"),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "redacted_thinking",
            "model_finished",
            "tool_call_started",
            "tool_call_finished",
            "step_finished",
            "model_finished",
            "step_finished",
            "run_finished"
        ]
    );
    let started = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallStarted {
                tool_use_id,
                arguments,
                ..
            } => Some((tool_use_id.clone(), arguments.clone())),
            _ => None,
        })
        .expect("必须下发 tool_call_started");
    assert_eq!(started.0, "toolu_019");
    assert_eq!(started.1["api_key"], "[REDACTED]");
    assert_eq!(started.1["path"], "README.md");
    let finished_text = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished { output, .. } => match &output.content[0] {
                ToolResultContentDto::Text { text } => Some(text.clone()),
                ToolResultContentDto::Image { .. } => None,
            },
            _ => None,
        })
        .expect("必须下发 tool_call_finished");
    assert!(finished_text.contains("[REDACTED]") && finished_text.contains("内容正常"));
    assert_no_tool_secrets(&captured.raw_jsons.lock().unwrap().join("\n"));

    // Trace 以宿主 run_id 为前缀落盘，两步均为 Completed。
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .expect("读取 Trace 失败");
    let ids: Vec<String> = traces.iter().map(|t| t.id.clone()).collect();
    assert_eq!(
        ids,
        vec![
            format!("{}:step:0", ack.run_id),
            format!("{}:step:1", ack.run_id)
        ]
    );
    assert!(
        traces
            .iter()
            .all(|t| t.status == TraceStepStatus::Completed)
    );
    assert_eq!(traces[0].tool_calls[0].arguments["api_key"], "[REDACTED]");

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取会话详情失败");
    assert_eq!(detail.messages.len(), 2);
    let assistant = &detail.messages[1];
    assert_eq!(assistant.role, ChatMessageRoleDto::Assistant);
    assert_eq!(assistant.content, "读取完成");
    assert_eq!(assistant.steps.len(), 2);
    assert_eq!(assistant.steps[0].has_redacted_thinking, Some(true));
    assert_eq!(assistant.steps[0].text, None);
    assert_eq!(assistant.steps[0].tool_calls.len(), 1);
    assert_eq!(
        assistant.steps[0].tool_calls[0].status,
        ToolCallStatusDto::Completed
    );
    assert!(assistant.steps[0].tool_calls[0].duration_ms.is_some());
    assert_eq!(assistant.steps[1].text.as_deref(), Some("读取完成"));
    assert!(assistant.usage.is_some_and(|u| u.input_tokens == 31));
    let detail_raw = serde_json::to_string(&detail).unwrap();
    assert!(!detail_raw.contains("\"role\":\"tool\""));
    assert_no_tool_secrets(&detail_raw);
}

#[tokio::test]
async fn mock_tool_run_projects_per_step_intermediate_and_final_text_from_sqlite() {
    let tmp = temp_dir("trace-step-text");
    let runtime = make_sqlite_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "read_file",
            script: ToolScript::Output(ToolOutput {
                content: vec![ToolResultContent::Text("文件内容正常".into())],
                is_error: false,
            }),
        },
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
    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(step0_sse),
            MockResponse::Sse(sse_text_turn("已核验完成，一切正常。")),
        ],
    )
    .await;

    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "检查 README".into(),
                workspace_root: None,
            },
            channel,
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
async fn tool_cancel_and_tool_failure_close_steps_without_extra_step_finished() {
    // 场景 A：工具执行中取消 -> 不补发 step_finished，Trace 为 Cancelled，详情步骤标记取消。
    let tmp = temp_dir("trace-cancel");
    let entered = Arc::new(Notify::new());
    let runtime = make_sqlite_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "slow_tool",
            script: ToolScript::HangAfter(Arc::clone(&entered)),
        },
    );
    configure_mock(
        &runtime,
        vec![MockResponse::Sse(sse_redacted_then_tool_use(
            "toolu_hang",
            "slow_tool",
            &secret_tool_args(),
        ))],
    )
    .await;
    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "跑个慢工具".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("等待工具开始执行超时");
    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id.clone(),
                run_id: Some(ack.run_id.clone()),
            })
            .expect("取消请求失败")
            .accepted
    );
    wait_finish(&captured).await;
    let envelopes = captured.envelopes.lock().unwrap().clone();
    assert!(
        !envelopes
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. })),
        "取消路径不得补发 step_finished"
    );
    assert!(matches!(
        envelopes.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    ));
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .expect("读取 Trace 失败");
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取详情失败");
    let steps = &detail.messages[1].steps;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].status, TraceStepStatusDto::Cancelled);
    assert_eq!(steps[0].tool_calls[0].status, ToolCallStatusDto::Cancelled);
    assert_eq!(
        detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_no_tool_secrets(&serde_json::to_string(&detail).unwrap());

    // 场景 B：工具宿主错误 -> run_finished(failed)，Trace 为 Failed 且 error 已脱敏。
    let tmp_b = temp_dir("trace-tool-error");
    let runtime_b = make_sqlite_runtime_with_tool(
        &tmp_b,
        ScriptedTool {
            name: "boom_tool",
            script: ToolScript::HostError("宿主崩溃 sk-ant-api03-HOSTERRSECRET019"),
        },
    );
    configure_mock(
        &runtime_b,
        vec![MockResponse::Sse(sse_redacted_then_tool_use(
            "toolu_boom",
            "boom_tool",
            &secret_tool_args(),
        ))],
    )
    .await;
    let (channel_b, captured_b) = capture_channel(Arc::clone(&runtime_b));
    let ack_b = runtime_b
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "跑个会失败的工具".into(),
                workspace_root: None,
            },
            channel_b,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured_b).await;
    let envelopes_b = captured_b.envelopes.lock().unwrap().clone();
    assert!(
        !envelopes_b
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. }))
    );
    assert!(matches!(
        envelopes_b.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));
    let traces_b = runtime_b
        .storage()
        .load_traces(&ack_b.session_id)
        .await
        .expect("读取 Trace 失败");
    assert_eq!(traces_b.len(), 1);
    assert_eq!(traces_b[0].status, TraceStepStatus::Failed);
    let stored_error = traces_b[0]
        .error
        .as_deref()
        .expect("Failed Trace 必带 error");
    assert!(stored_error.contains("宿主崩溃"));
    assert!(!stored_error.contains("HOSTERRSECRET019"));
    let detail_b = runtime_b
        .get_session_detail(SessionIdInput {
            session_id: ack_b.session_id,
        })
        .await
        .expect("读取详情失败");
    let failed_step = &detail_b.messages[1].steps[0];
    assert_eq!(failed_step.status, TraceStepStatusDto::Failed);
    assert_eq!(failed_step.tool_calls[0].status, ToolCallStatusDto::Error);
    let raw_b = serde_json::to_string(&detail_b).unwrap();
    assert!(!raw_b.contains("HOSTERRSECRET019"));
    assert_no_tool_secrets(&raw_b);
}

#[tokio::test]
async fn streaming_tool_emits_redacted_line_deltas_with_contiguous_seq_and_handles_cancel() {
    use agent_core::ToolOutputChannel;
    use zach_agent_lib::ToolOutputChannelDto;

    // 场景 A：完整执行路径——跨分片密钥与裸 PEM 脱敏、双通道保序、残行不补发、seq 连续、落盘 Trace 亦脱敏裸 PEM。
    let tmp = temp_dir("stream-delta-ok");
    let final_output = ToolOutput {
        content: vec![ToolResultContent::Text(
            concat!(
                "exit_code: 0\nstdout:\nrunning tests\nexport API_KEY=sk-ant-api03-BRIDGE_DELTA_SECRET\n",
                "-----BEGIN PRIVATE KEY-----\nMIIE_BRIDGE_PEM_BODY_SECRET\n-----END PRIVATE KEY-----\n",
                "unterminated_tail"
            )
            .into(),
        )],
        is_error: false,
    };
    let runtime = make_sqlite_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "terminal_exec",
            script: ToolScript::StreamThenOutput {
                deltas: vec![
                    (ToolOutputChannel::Stdout, "running tests\nexport API_"),
                    (
                        ToolOutputChannel::Stdout,
                        "KEY=sk-ant-api03-BRIDGE_DELTA_SECRET\n",
                    ),
                    (ToolOutputChannel::Stderr, "warning: check\n"),
                    (ToolOutputChannel::Stdout, "-----BEGIN PRIVATE KEY-----\n"),
                    (ToolOutputChannel::Stdout, "MIIE_BRIDGE_PEM_BODY_SECRET\n"),
                    (ToolOutputChannel::Stdout, "-----END PRIVATE KEY-----\n"),
                    (ToolOutputChannel::Stdout, "unterminated_tail"),
                ],
                output: final_output,
            },
        },
    );
    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(sse_redacted_then_tool_use(
                "tu_stream_1",
                "terminal_exec",
                &json!({ "command": "cargo test" }),
            )),
            MockResponse::Sse(sse_text_turn("全部完成")),
        ],
    )
    .await;

    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行流式命令".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured).await;

    let envelopes = captured.envelopes.lock().unwrap().clone();
    // 1. seq 严格连续 0..N
    let seqs: Vec<u64> = envelopes.iter().map(|e| e.seq).collect();
    let expected_seqs: Vec<u64> = (0..envelopes.len() as u64).collect();
    assert_eq!(
        seqs, expected_seqs,
        "含 tool_output_delta 的事件流 seq 必须严格连续"
    );

    // 2. 所有 tool_output_delta 位于同一 tool_use_id 的 started 与 finished 之间。
    let started_pos = envelopes
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu_stream_1"))
        .expect("必须存在 tool_call_started");
    let finished_pos = envelopes
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "tu_stream_1"))
        .expect("必须存在 tool_call_finished");
    let delta_entries: Vec<(usize, ToolOutputChannelDto, String)> = envelopes
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| match &e.event {
            ChatStreamEvent::ToolOutputDelta {
                tool_use_id,
                channel,
                text,
                ..
            } if tool_use_id == "tu_stream_1" => Some((idx, *channel, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        delta_entries.len(),
        4,
        "应下发 4 行（普通行、脱敏行、stderr 行、PEM 合并行）：{delta_entries:?}"
    );
    for (idx, _, _) in &delta_entries {
        assert!(
            *idx > started_pos && *idx < finished_pos,
            "增量位置越界：{idx}"
        );
    }
    assert_eq!(delta_entries[0].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[0].2, "running tests\n");
    assert_eq!(delta_entries[1].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[1].2, "export API_KEY=[REDACTED]\n");
    assert_eq!(delta_entries[2].1, ToolOutputChannelDto::Stderr);
    assert_eq!(delta_entries[2].2, "warning: check\n");
    assert_eq!(delta_entries[3].1, ToolOutputChannelDto::Stdout);
    assert_eq!(delta_entries[3].2, "[REDACTED]\n");

    // 残行不通过 tool_output_delta 补发，但最终输出保留完整内容且私钥与密钥均已脱敏。
    assert!(
        delta_entries
            .iter()
            .all(|(_, _, text)| !text.contains("unterminated_tail")),
        "残行不得通过 tool_output_delta 补发"
    );
    match &envelopes[finished_pos].event {
        ChatStreamEvent::ToolCallFinished { output, .. } => {
            let final_raw = serde_json::to_string(output).unwrap();
            assert!(
                final_raw.contains("unterminated_tail"),
                "最终输出应含完整内容"
            );
            assert!(!final_raw.contains("BRIDGE_DELTA_SECRET"));
            assert!(!final_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));
        }
        other => panic!("预期 ToolCallFinished，实际 {other:?}"),
    }
    let all_raw = serde_json::to_string(&envelopes).unwrap();
    assert!(!all_raw.contains("BRIDGE_DELTA_SECRET"));
    assert!(!all_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));

    // 落盘 Trace 中同样不含裸 PEM 正文与密钥。
    let traces = runtime
        .storage()
        .load_traces(&ack.session_id)
        .await
        .unwrap();
    let trace_raw = serde_json::to_string(&traces).unwrap();
    assert!(!trace_raw.contains("BRIDGE_DELTA_SECRET"));
    assert!(!trace_raw.contains("MIIE_BRIDGE_PEM_BODY_SECRET"));

    // 场景 B：取消路径——无 tool_call_finished，增量位于 tool_call_started 与 run_finished(cancelled) 之间且残行清空。
    let tmp_c = temp_dir("stream-delta-cancel");
    let entered = Arc::new(Notify::new());
    let runtime_c = make_sqlite_runtime_with_tool(
        &tmp_c,
        ScriptedTool {
            name: "terminal_exec",
            script: ToolScript::StreamThenHang {
                deltas: vec![
                    (ToolOutputChannel::Stdout, "before-cancel\n"),
                    (ToolOutputChannel::Stdout, "dangling_partial_no_nl"),
                ],
                entered: Arc::clone(&entered),
            },
        },
    );
    configure_mock(
        &runtime_c,
        vec![MockResponse::Sse(sse_redacted_then_tool_use(
            "tu_stream_cancel",
            "terminal_exec",
            &json!({ "command": "sleep 30" }),
        ))],
    )
    .await;
    let (ch_c, cap_c) = capture_channel(Arc::clone(&runtime_c));
    let ack_c = runtime_c
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行并取消".into(),
                workspace_root: None,
            },
            ch_c,
        )
        .await
        .expect("发起取消测试运行失败");
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("等待工具发出首条增量后挂起超时");
    assert!(
        runtime_c
            .cancel_run(CancelRunInput {
                session_id: ack_c.session_id.clone(),
                run_id: Some(ack_c.run_id.clone()),
            })
            .unwrap()
            .accepted
    );
    wait_finish(&cap_c).await;

    let env_c = cap_c.envelopes.lock().unwrap().clone();
    let seqs_c: Vec<u64> = env_c.iter().map(|e| e.seq).collect();
    assert_eq!(seqs_c, (0..env_c.len() as u64).collect::<Vec<_>>());
    let start_c = env_c
        .iter()
        .position(|e| matches!(&e.event, ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu_stream_cancel"))
        .expect("取消路径应有 tool_call_started");
    let end_c = env_c
        .iter()
        .position(|e| {
            matches!(
                e.event,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Cancelled,
                    ..
                }
            )
        })
        .expect("取消路径应以 run_finished(cancelled) 收口");
    assert!(
        !env_c
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ToolCallFinished { .. })),
        "取消路径不应发出 tool_call_finished"
    );
    let cancel_deltas: Vec<(usize, String)> = env_c
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| match &e.event {
            ChatStreamEvent::ToolOutputDelta {
                tool_use_id, text, ..
            } if tool_use_id == "tu_stream_cancel" => Some((idx, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        cancel_deltas.len(),
        1,
        "取消前只应收到完整行：{cancel_deltas:?}"
    );
    assert!(cancel_deltas[0].0 > start_c && cancel_deltas[0].0 < end_c);
    assert_eq!(cancel_deltas[0].1, "before-cancel\n");
}

#[tokio::test]
async fn live_model_progress_emits_start_input_tokens_and_first_token_before_deltas_and_tool_use() {
    let tmp = temp_dir("live-model-progress");
    let runtime = make_sqlite_runtime_with_tool(
        &tmp,
        ScriptedTool {
            name: "demo_tool",
            script: ToolScript::Output(ToolOutput {
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }),
        },
    );

    // 第 0 步：Anthropic message_start 携带输入/缓存与占位 output_tokens: 2，随后直接触发 tool_use（无正文增量）；
    // 第 1 步：Anthropic message_start 携带真实输入，随后输出 thinking + text。
    let step0_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_live_0\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":500,\"output_tokens\":2,\"cache_read_input_tokens\":900,\"cache_creation_input_tokens\":100}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_live_0\",\"name\":\"demo_tool\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"k\\\":\\\"v\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":42}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
    .to_owned();
    let step1_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_live_1\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":800,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"先核对工具结果\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"处理完成\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":25}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
    .to_owned();

    configure_mock(
        &runtime,
        vec![MockResponse::Sse(step0_sse), MockResponse::Sse(step1_sse)],
    )
    .await;

    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证实时进度事件".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured).await;

    let envelopes = captured.envelopes.lock().unwrap().clone();
    let seqs: Vec<u64> = envelopes.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..envelopes.len() as u64).collect::<Vec<_>>());

    // Step 0：message_start 投影出归一化总输入 1500（500+900+100）与缓存字段，严禁含占位 output_tokens。
    let step0_start_progress_idx = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 0,
                    model: Some(m),
                    first_token_ms: None,
                    usage: Some(u),
                } if m == "claude-sonnet-4-5-20250929"
                    && u.input_tokens == Some(1500)
                    && u.cache_read_tokens == Some(900)
                    && u.cache_creation_tokens == Some(100)
                    && u.output_tokens.is_none()
            )
        })
        .expect("第 0 步必须发出流首 ModelProgress（含输入与缓存，不含占位输出）");
    // Step 0：BlockStart(ToolUse) 触发首字 ModelProgress，先于 ModelFinished 与 ToolCallStarted。
    let step0_ft_idx = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 0,
                    first_token_ms: Some(_),
                    ..
                }
            )
        })
        .expect("第 0 步仅含 ToolUse 时必须发出首字 ModelProgress");
    let step0_model_finished_idx = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelFinished { step_index: 0, .. }
            )
        })
        .expect("第 0 步必须有 ModelFinished");
    assert!(step0_start_progress_idx < step0_ft_idx);
    assert!(step0_ft_idx < step0_model_finished_idx);

    // Step 1：首字 ModelProgress 必须严格先于首个 ThinkingDelta。
    let step1_ft_idx = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ModelProgress {
                    step_index: 1,
                    first_token_ms: Some(_),
                    ..
                }
            )
        })
        .expect("第 1 步必须发出首字 ModelProgress");
    let step1_thinking_idx = envelopes
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::ThinkingDelta { step_index: 1, .. }
            )
        })
        .expect("第 1 步必须发出 ThinkingDelta");
    assert!(
        step1_ft_idx < step1_thinking_idx,
        "首字 ModelProgress 必须先于 ThinkingDelta"
    );

    // Step 0 与 Step 1 的 message_delta 分别产出带真实 output_tokens 的 ModelProgress。
    assert!(
        envelopes.iter().any(|e| matches!(
            &e.event,
            ChatStreamEvent::ModelProgress {
                step_index: 0,
                usage: Some(u),
                ..
            } if u.output_tokens == Some(42)
        )),
        "第 0 步 message_delta 必须产出 output_tokens=42 的 ModelProgress"
    );
    assert!(
        envelopes.iter().any(|e| matches!(
            &e.event,
            ChatStreamEvent::ModelProgress {
                step_index: 1,
                usage: Some(u),
                ..
            } if u.output_tokens == Some(25)
        )),
        "第 1 步 message_delta 必须产出 output_tokens=25 的 ModelProgress"
    );

    // 全程原始 JSON 零 null、零空 usage、零 response_id 泄露。
    for raw in captured.raw_jsons.lock().unwrap().iter() {
        assert!(!raw.contains("msg_live_0"), "response_id 不得泄露：{raw}");
        assert!(!raw.contains("msg_live_1"), "response_id 不得泄露：{raw}");
        assert!(!raw.contains("\"usage\":{}"), "禁止空 usage 对象：{raw}");
        assert!(!raw.contains(":null"), "禁止 JSON null：{raw}");
    }
}

#[tokio::test]
async fn live_model_progress_hook_excludes_context_prepare_duration_matching_model_finished() {
    struct SlowContext(Duration);
    impl Context for SlowContext {
        fn prepare(
            &self,
            input: ContextInput,
        ) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
            let delay = self.0;
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                Ok(PreparedContext {
                    system: input.system,
                    messages: input.history,
                })
            })
        }
    }

    let tmp = temp_dir("live-progress-hook-prepare");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-bridge-test",
        driver,
    ));
    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).unwrap());
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(storage)
            .with_context(Arc::new(SlowContext(Duration::from_millis(80)))),
    );
    configure_mock(&runtime, vec![MockResponse::Sse(sse_text_turn("ok"))]).await;

    let (channel, captured) = capture_channel(Arc::clone(&runtime));
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证排除 context.prepare 耗时".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起运行失败");
    wait_finish(&captured).await;

    let envelopes = captured.envelopes.lock().unwrap().clone();
    let progress_ft = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelProgress {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("必须收到首字 ModelProgress");
    let finished_ft = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelFinished {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("必须收到 ModelFinished.first_token_ms");
    let step_duration = envelopes
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::StepFinished {
                step_index: 0,
                duration_ms,
                ..
            } => Some(*duration_ms),
            _ => None,
        })
        .expect("必须收到 StepFinished.duration_ms");

    // StepFinished.duration_ms 含 80ms context.prepare；
    // LiveModelProgressHook 在 before_model 启表，首字 ModelProgress 必须排除该 80ms 并与 ModelFinished 同口径。
    assert!(
        step_duration >= 70,
        "整步耗时应包含 SlowContext 休眠，实际 {step_duration}ms"
    );
    assert!(
        progress_ft + 40 <= step_duration,
        "ModelProgress.first_token_ms({progress_ft}ms) 应明显小于含 prepare 的 step_duration({step_duration}ms)"
    );
    assert!(
        progress_ft.abs_diff(finished_ft) <= 20,
        "ModelProgress({progress_ft}ms) 与 ModelFinished({finished_ft}ms) 应同口径排除 prepare 耗时"
    );

    // 额外校验空响应与加密推理首块两条真实 SSE 路径下，ModelProgress 与 ModelFinished 的首字有无严格一致。
    let empty_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":0}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
    .to_owned();
    let redacted_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_r\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"enc_body\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
    .to_owned();
    for (label, sse, expected_ft) in [
        ("empty_sse", empty_sse, false),
        ("redacted_sse", redacted_sse, true),
    ] {
        configure_mock(&runtime, vec![MockResponse::Sse(sse)]).await;
        let (ch, cap) = capture_channel(Arc::clone(&runtime));
        let _ = runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: label.into(),
                    workspace_root: None,
                },
                ch,
            )
            .await
            .unwrap();
        wait_finish(&cap).await;
        let envs = cap.envelopes.lock().unwrap().clone();
        let has_progress_ft = envs.iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        let has_finished_ft = envs.iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::ModelFinished {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        assert_eq!(
            has_progress_ft, expected_ft,
            "{label} ModelProgress 首字不符"
        );
        assert_eq!(
            has_progress_ft, has_finished_ft,
            "{label} ModelProgress 与 ModelFinished 首字判定漂移"
        );
    }
}

fn anthropic_tool_use_sse(tool_use_id: &str, tool_name: &str, input: &Value) -> String {
    let input_json = serde_json::to_string(input).expect("序列化工具入参失败");
    let escaped_partial = serde_json::to_string(&input_json).expect("序列化局部 JSON 失败");
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_tu\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":20,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"{}\",\"name\":\"{}\",\"input\":{{}}}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"input_json_delta\",\"partial_json\":{}}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":10}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        tool_use_id, tool_name, escaped_partial
    )
}

fn anthropic_text_sse(text: &str) -> String {
    let escaped = serde_json::to_string(text).expect("序列化回复文本失败");
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_txt\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":15,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":{}}}}}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":8}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        escaped
    )
}

struct ThreeTurnRewindFixture {
    runtime: Arc<ChatRuntime>,
    policy_in: SaveSecurityPolicyInput,
    ws1: std::path::PathBuf,
    ws2: std::path::PathBuf,
    ws1_notes: std::path::PathBuf,
    ws1_big: std::path::PathBuf,
    ws2_file: std::path::PathBuf,
    sid: String,
    canonical_ws2: String,
}

async fn setup_three_turn_cross_workspace_session(tmp: &TempDir) -> ThreeTurnRewindFixture {
    let db_path = tmp.path.join("rewind-e2e.sqlite");
    let ws1 = tmp.path.join("ws1");
    let ws2 = tmp.path.join("ws2");
    std::fs::create_dir_all(&ws1).expect("创建 ws1 失败");
    std::fs::create_dir_all(&ws2).expect("创建 ws2 失败");

    // 初始磁盘状态：ws1 有常规文件 notes.txt 与 > 2 MiB 超限文件 big.bin；ws2 有 w2_file.txt。
    let ws1_notes = ws1.join("notes.txt");
    let ws1_big = ws1.join("big.bin");
    let ws2_file = ws2.join("w2_file.txt");
    std::fs::write(&ws1_notes, "orig-v1").expect("写 ws1_notes 失败");
    std::fs::write(&ws1_big, vec![b'B'; 2 * 1024 * 1024 + 128]).expect("写 ws1_big 失败");
    std::fs::write(&ws2_file, "w2-orig").expect("写 ws2_file 失败");

    let storage = Arc::new(SqliteStorage::open(&db_path).expect("打开 SQLite v5 失败"));
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-rewind-e2e",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage),
    );
    // 放开默认工作区内写/改/终端，让 3 轮自动化执行不阻塞人工审批。
    let mut policy_in = SaveSecurityPolicyInput {
        builtin_defaults: runtime.get_security_policy().builtin_defaults,
        custom_rules: Vec::new(),
        denied_path_patterns: runtime.get_security_policy().denied_path_patterns,
    };
    policy_in.builtin_defaults.file_write = zach_agent_lib::BuiltinToolPolicyActionDto::Allow;
    policy_in.builtin_defaults.file_edit = zach_agent_lib::BuiltinToolPolicyActionDto::Allow;
    policy_in.builtin_defaults.terminal_exec = zach_agent_lib::BuiltinToolPolicyActionDto::Allow;
    runtime
        .save_security_policy(policy_in.clone())
        .await
        .expect("保存测试安全策略失败");

    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(anthropic_tool_use_sse(
                "t1_edit",
                "file_edit",
                &json!({ "path": "notes.txt", "old_string": "orig-v1", "new_string": "turn1-v2" }),
            )),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t1_write",
                "file_write",
                &json!({ "path": "nested/sub/created.txt", "content": "created-in-t1" }),
            )),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t1_term",
                "terminal_exec",
                &json!({ "command": "echo turn1-ok" }),
            )),
            MockResponse::Sse(anthropic_text_sse("第 1 轮完成")),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t2_edit",
                "file_edit",
                &json!({ "path": "notes.txt", "old_string": "turn1-v2", "new_string": "turn2-v3" }),
            )),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t2_big",
                "file_write",
                &json!({ "path": "big.bin", "content": "overwritten-small" }),
            )),
            MockResponse::Sse(anthropic_text_sse("第 2 轮完成")),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t3_write",
                "file_write",
                &json!({ "path": "w2_dir/added.txt", "content": "added-in-ws2" }),
            )),
            MockResponse::Sse(anthropic_tool_use_sse(
                "t3_edit",
                "file_edit",
                &json!({ "path": "w2_file.txt", "old_string": "w2-orig", "new_string": "w2-mod" }),
            )),
            MockResponse::Sse(anthropic_text_sse("第 3 轮完成")),
        ],
    )
    .await;

    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第 1 轮提问".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("Turn 1 应启动");
    wait_finish(&cap1).await;
    let sid = ack1.session_id.clone();

    let (ch2, cap2) = capture_channel(Arc::clone(&runtime));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "第 2 轮提问".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("Turn 2 应启动");
    wait_finish(&cap2).await;

    let ws2_summary = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: Some(ws2.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换至 ws2 失败");
    let canonical_ws2 = ws2_summary.workspace_root.expect("ws2 规范路径应存在");

    let (ch3, cap3) = capture_channel(Arc::clone(&runtime));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "第 3 轮提问".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .expect("Turn 3 应启动");
    wait_finish(&cap3).await;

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
async fn rewind_end_to_end_covers_validation_multi_turn_cross_workspace_blocked_terminal_and_first_turn()
 {
    let tmp = temp_dir("rewind-e2e");
    let ThreeTurnRewindFixture {
        runtime,
        policy_in,
        ws1,
        ws2,
        ws1_notes,
        ws1_big,
        ws2_file,
        sid,
        canonical_ws2,
    } = setup_three_turn_cross_workspace_session(&tmp).await;

    // 核对磁盘已按 3 轮落盘
    assert_eq!(std::fs::read_to_string(&ws1_notes).unwrap(), "turn2-v3");
    assert!(ws1.join("nested/sub/created.txt").exists());
    assert_eq!(
        std::fs::read_to_string(&ws1_big).unwrap(),
        "overwritten-small"
    );
    assert!(ws2.join("w2_dir/added.txt").exists());
    assert_eq!(std::fs::read_to_string(&ws2_file).unwrap(), "w2-mod");

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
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

    // 1. 输入校验：空白 / 缺失会话 / 缺失消息 / 非用户消息 均返回 INVALID_INPUT
    for bad in [
        RewindSessionInput {
            session_id: "   ".into(),
            message_id: msg1_id.clone(),
        },
        RewindSessionInput {
            session_id: sid.clone(),
            message_id: "".into(),
        },
        RewindSessionInput {
            session_id: "missing-session".into(),
            message_id: msg1_id.clone(),
        },
        RewindSessionInput {
            session_id: sid.clone(),
            message_id: "missing-msg".into(),
        },
        RewindSessionInput {
            session_id: sid.clone(),
            message_id: assistant_msg.id.clone(),
        },
    ] {
        assert_eq!(
            runtime.preview_rewind(bad.clone()).await.unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            runtime.rewind_session(bad).await.unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
    }

    // 2. 精确按 seq >= target_seq 检测 terminal_exec：Turn 2 不得误报 Turn 1 的 terminal_exec
    let preview_t2 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg2_id.clone(),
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

    // 3. 预览跨工作区回退至 Turn 1：合并跨轮快照（notes.txt 保留最早 orig-v1）、含 terminal_exec、无跨工作区死锁
    let preview_t1 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg1_id.clone(),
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

    // 4. Phase 1 阻断与先盘后库防截断：将 w2_file.txt 加入禁用规则后，预览返回 blockedReason，执行直接报错且零改盘零删库
    let mut blocked_policy = policy_in.clone();
    blocked_policy
        .denied_path_patterns
        .push("**/w2_file.txt".into());
    runtime
        .save_security_policy(blocked_policy)
        .await
        .expect("写入临时禁用策略失败");
    let blocked_preview = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg1_id.clone(),
        })
        .await
        .expect("命中阻断规则时预览仍应返回 DTO 与 blockedReason");
    assert!(
        blocked_preview.blocked_reason.is_some(),
        "命中禁用路径规则必须填充 blockedReason"
    );
    assert_eq!(blocked_preview.affected_files.len(), 5);

    let _ = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg1_id.clone(),
        })
        .await
        .expect_err("存在阻断项时 rewind_session 必须拒绝执行");
    // 零改盘、零删库验证
    assert_eq!(std::fs::read_to_string(&ws1_notes).unwrap(), "turn2-v3");
    assert!(ws1.join("nested/sub/created.txt").exists());
    assert_eq!(std::fs::read_to_string(&ws2_file).unwrap(), "w2-mod");
    assert_eq!(
        runtime
            .get_session_detail(SessionIdInput {
                session_id: sid.clone()
            })
            .await
            .unwrap()
            .messages
            .len(),
        6,
        "Phase 1 阻断时数据库必须零截断"
    );

    // 恢复策略并写入一条会话级审批授权以验证回退清理
    runtime
        .save_security_policy(policy_in)
        .await
        .expect("恢复测试策略失败");
    let _ = runtime.session_approvals().insert_grant(
        &sid,
        &canonical_ws2,
        SessionAlwaysGrant::WorkspacePathTool("file_write".into()),
    );
    assert!(runtime.session_approvals().has_any_for_session(&sid));

    // 5. 执行回退至第 1 条用户消息：还原两个工作区文件、清理新建空父目录、跳过超限文件、保留 sessions 与 workspace_root、清空审批授权
    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.clone(),
            message_id: msg1_id,
        })
        .await
        .expect("回退至首条用户消息应成功");
    assert_eq!(rewound.restored_prompt, "第 1 轮提问");
    assert_eq!(rewound.restored_file_count, 2);
    assert_eq!(rewound.deleted_file_count, 2);
    assert_eq!(rewound.skipped_unrestorable_count, 1);
    assert!(rewound.detail.messages.is_empty());
    assert_eq!(rewound.detail.session.id, sid);
    assert_eq!(
        rewound.detail.session.workspace_root.as_deref(),
        Some(canonical_ws2.as_str()),
        "回退首条用户消息必须保留会话记录与当前工作区绑定"
    );
    assert!(
        !runtime.session_approvals().has_any_for_session(&sid),
        "回退成功后必须清空本会话内存审批授权"
    );

    // 磁盘最终状态核验
    assert_eq!(std::fs::read_to_string(&ws1_notes).unwrap(), "orig-v1");
    assert!(!ws1.join("nested").exists(), "新建空父目录链应被清理");
    assert_eq!(
        std::fs::read_to_string(&ws1_big).unwrap(),
        "overwritten-small",
        "超限文件不自动覆盖"
    );
    assert_eq!(std::fs::read_to_string(&ws2_file).unwrap(), "w2-orig");
    assert!(!ws2.join("w2_dir").exists(), "ws2 新建空父目录应被清理");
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
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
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
    let creds = Arc::new(KeychainCredentialStore::with_driver(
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
    let mut policy_in = SaveSecurityPolicyInput {
        builtin_defaults: runtime.get_security_policy().builtin_defaults,
        custom_rules: Vec::new(),
        denied_path_patterns: runtime.get_security_policy().denied_path_patterns,
    };
    policy_in.builtin_defaults.file_write = zach_agent_lib::BuiltinToolPolicyActionDto::Allow;
    runtime.save_security_policy(policy_in).await.unwrap();

    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(anthropic_tool_use_sse(
                "tu_w",
                "file_write",
                &json!({ "path": "hello.txt", "content": "hi" }),
            )),
            MockResponse::Sse(anthropic_text_sse("不会到达")),
        ],
    )
    .await;

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写入文件".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("启动运行应成功");
    wait_finish(&cap).await;

    let envs = cap.envelopes.lock().unwrap().clone();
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
    let db_path = tmp.path.join("rewind-nested.sqlite");
    let parent_ws = tmp.path.join("repo");
    let child_ws = parent_ws.join("sub");
    let nested_private_file = child_ws.join("private/a.txt");
    let child_file = child_ws.join("b.txt");
    std::fs::create_dir_all(nested_private_file.parent().expect("应有父目录"))
        .expect("创建嵌套目录失败");
    std::fs::write(&nested_private_file, "parent-orig").expect("写 a.txt 失败");
    std::fs::write(&child_file, "child-orig").expect("写 b.txt 失败");

    let storage = Arc::new(SqliteStorage::open(&db_path).expect("打开 SQLite v5 失败"));
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-nested-ws",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage),
    );
    // 根锚定相对禁用模式 `private/**`：对父工作区 repo 下 `sub/private/a.txt` 不命中，
    // 但若执行期错误地按子工作区 repo/sub 重算相对路径为 `private/a.txt` 则会误命中。
    let mut policy_in = SaveSecurityPolicyInput {
        builtin_defaults: runtime.get_security_policy().builtin_defaults,
        custom_rules: Vec::new(),
        denied_path_patterns: runtime.get_security_policy().denied_path_patterns,
    };
    policy_in.builtin_defaults.file_edit = zach_agent_lib::BuiltinToolPolicyActionDto::Allow;
    policy_in.denied_path_patterns.push("private/**".into());
    runtime
        .save_security_policy(policy_in)
        .await
        .expect("保存测试策略失败");

    configure_mock(
        &runtime,
        vec![
            MockResponse::Sse(anthropic_tool_use_sse(
                "nested_t1",
                "file_edit",
                &json!({
                    "path": "sub/private/a.txt",
                    "old_string": "parent-orig",
                    "new_string": "parent-edited"
                }),
            )),
            MockResponse::Sse(anthropic_text_sse("父工作区写入完成")),
            MockResponse::Sse(anthropic_tool_use_sse(
                "nested_t2",
                "file_edit",
                &json!({
                    "path": "b.txt",
                    "old_string": "child-orig",
                    "new_string": "child-edited"
                }),
            )),
            MockResponse::Sse(anthropic_text_sse("子工作区写入完成")),
        ],
    )
    .await;

    // Turn 1：在父工作区 repo 中编辑 sub/private/a.txt
    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "修改父工作区深层文件".into(),
                workspace_root: Some(parent_ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    wait_finish(&cap1).await;
    let sid = ack1.session_id;

    // 切换至子工作区 repo/sub，Turn 2 编辑 b.txt
    let _ = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: Some(child_ws.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换至子工作区失败");
    let (ch2, cap2) = capture_channel(Arc::clone(&runtime));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "修改子工作区文件".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("Turn 2 启动失败");
    wait_finish(&cap2).await;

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
        .expect("嵌套工作区执行回退必须与预览同源，不得因合并子工作区误拦父工作区快照");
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
