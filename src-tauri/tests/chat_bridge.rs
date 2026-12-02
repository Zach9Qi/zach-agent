//! T-012 对话桥接与最小运行时行为集成测试。
//!
//! 全程使用本地 `TcpListener` mock server、内存/故障 `KeychainDriver` 与临时配置目录，
//! 零外网请求、不读写宿主机真实钥匙串与用户配置目录。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CoreError, SecretString, SessionRecord, Storage, StoredMessage, TraceEntry,
};
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zach_agent_lib::{
    AuthModeDto, CancelRunInput, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent,
    ConnectionConfig, DEFAULT_MODEL, DEFAULT_PROVIDER, InMemoryStorage, IpcErrorCode,
    KeychainCredentialStore, KeychainDriver, PlatformDto, RunFinishedOutcomeDto,
    SaveConnectionConfigInput, SendMessageInput,
};

#[derive(Default)]
struct MemoryDriver {
    entries: Mutex<HashMap<(String, String), String>>,
    calls: AtomicUsize,
}

impl KeychainDriver for MemoryDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .get(&(service.to_owned(), user.to_owned()))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .insert((service.to_owned(), user.to_owned()), password.to_owned());
        Ok(())
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .remove(&(service.to_owned(), user.to_owned()))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

struct FaultDriver;

impl KeychainDriver for FaultDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        Err(keyring::Error::NoStorageAccess("locked keychain".into()))
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        Err(keyring::Error::NoStorageAccess("locked keychain".into()))
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        Err(keyring::Error::NoStorageAccess("locked keychain".into()))
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zach-agent-bridge-{tag}-{}-{id}",
            std::process::id()
        ));
        Self { path }
    }

    fn config_path(&self) -> PathBuf {
        self.path.join("nested").join("connection.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest::Client 失败")
}

fn make_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-bridge-test",
        driver.clone(),
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client())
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
    let already_done = captured
        .envelopes
        .lock()
        .expect("读取捕获信封锁中毒")
        .iter()
        .any(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }));
    if !already_done {
        tokio::time::timeout(Duration::from_secs(5), captured.finished.notified())
            .await
            .expect("等待 run_finished 超时");
    }
}

#[tokio::test]
async fn first_run_status_returns_platform_defaults_and_unconfigured_key() {
    let tmp = TempDir::new("first-run");
    let (runtime, _) = make_runtime(&tmp);

    let status = runtime.get_runtime_status().await;
    assert_eq!(status.platform, PlatformDto::current());
    assert_eq!(status.provider, DEFAULT_PROVIDER);
    assert_eq!(status.model, DEFAULT_MODEL);
    assert_eq!(status.base_url, provider_anthropic::DEFAULT_BASE_URL);
    assert_eq!(status.auth_mode, AuthModeDto::ApiKey);
    assert!(!status.api_key_configured);

    let json_text = serde_json::to_string(&status).unwrap();
    assert!(!json_text.contains("apiKey\""));
    assert!(!json_text.contains("secret"));
}

#[tokio::test]
async fn save_connection_config_persists_atomically_without_secrets_and_supports_retain_and_clear()
{
    let tmp = TempDir::new("config-persist");
    let (runtime, driver) = make_runtime(&tmp);

    let input = SaveConnectionConfigInput {
        model: "claude-opus-4-1".into(),
        base_url: "https://gateway.example.com/anthropic/".into(),
        auth_mode: AuthModeDto::Bearer,
        api_key: Some(SecretString::new("sk-ant-secret-1")),
        clear_api_key: false,
    };
    let debug_text = format!("{input:?}");
    assert!(!debug_text.contains("sk-ant-secret-1"));
    assert!(debug_text.contains("[REDACTED]"));

    let saved = runtime.save_connection_config(input).await.unwrap();
    assert_eq!(saved.model, "claude-opus-4-1");
    assert_eq!(saved.base_url, "https://gateway.example.com/anthropic");
    assert_eq!(saved.auth_mode, AuthModeDto::Bearer);
    assert!(saved.api_key_configured);

    // 验证磁盘文件存在、无密钥明文、父目录无残留临时文件
    let disk_text = std::fs::read_to_string(tmp.config_path()).expect("应写入 connection.json");
    assert!(!disk_text.contains("sk-ant-secret-1"));
    assert!(!disk_text.contains("apiKey"));
    let parsed_disk: ConnectionConfig = serde_json::from_str(&disk_text).unwrap();
    assert_eq!(parsed_disk.model, "claude-opus-4-1");
    let parent_files: Vec<String> = std::fs::read_dir(tmp.config_path().parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(parent_files, vec!["connection.json"]);

    // 重建 runtime 应自动恢复磁盘配置与钥匙串状态
    let reloaded = ChatRuntime::with_components(
        tmp.config_path(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-bridge-test",
            driver.clone(),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let reloaded_status = reloaded.get_runtime_status().await;
    assert_eq!(reloaded_status.model, "claude-opus-4-1");
    assert_eq!(reloaded_status.auth_mode, AuthModeDto::Bearer);
    assert!(reloaded_status.api_key_configured);

    // 仅改 model 且省略 apiKey 时保留既有密钥
    let updated = runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        })
        .await
        .unwrap();
    assert_eq!(updated.model, "claude-sonnet-4-5");
    assert!(updated.api_key_configured);
    assert_eq!(
        driver
            .get_password("zach-agent-bridge-test", "anthropic")
            .unwrap(),
        "sk-ant-secret-1"
    );

    // 传入 clearApiKey: true 后密钥删除且 apiKeyConfigured == false
    let cleared = runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://gateway.example.com/anthropic".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: true,
        })
        .await
        .unwrap();
    assert!(!cleared.api_key_configured);
    assert!(matches!(
        driver.get_password("zach-agent-bridge-test", "anthropic"),
        Err(keyring::Error::NoEntry)
    ));
}

#[tokio::test]
async fn save_connection_config_rejects_invalid_inputs_without_side_effects() {
    let tmp = TempDir::new("config-invalid");
    let (runtime, driver) = make_runtime(&tmp);

    // 先写入一组有效基线
    runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-baseline-1")),
            clear_api_key: false,
        })
        .await
        .unwrap();
    let baseline_disk = std::fs::read_to_string(tmp.config_path()).unwrap();
    let calls_before = driver.calls.load(Ordering::SeqCst);

    let invalid_cases = vec![
        // 空串 / 纯空白 apiKey
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("")),
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("   \t\n ")),
            clear_api_key: false,
        },
        // 非空 apiKey 与 clearApiKey: true 互斥
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-new-2")),
            clear_api_key: true,
        },
        // 非 http/https 协议
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "file:///etc/passwd".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "ftp://api.example.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        // 空 host / 畸形 URL
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https:///v1".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "http://".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        // 内嵌凭据段
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://user:pass@api.example.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://user@api.example.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://:pass@api.example.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://@api.example.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
        // 空模型名
        SaveConnectionConfigInput {
            model: "   ".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        },
    ];

    for bad in invalid_cases {
        let err = runtime
            .save_connection_config(bad)
            .await
            .expect_err("非法配置必须被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput, "错误详情：{err:?}");
        assert!(!err.retryable);
    }

    // 钥匙串与磁盘文件均未被改写
    assert_eq!(driver.calls.load(Ordering::SeqCst), calls_before);
    assert_eq!(
        std::fs::read_to_string(tmp.config_path()).unwrap(),
        baseline_disk
    );
    assert_eq!(
        driver
            .get_password("zach-agent-bridge-test", "anthropic")
            .unwrap(),
        "sk-ant-baseline-1"
    );
}

#[tokio::test]
async fn send_message_streams_ordered_events_isolates_thinking_opaque_and_allows_immediate_continuation()
 {
    let tmp = TempDir::new("multi-turn");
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
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-valid-key-001")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    // 第 1 轮：sessionId = null
    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好，第一句".into(),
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
    assert!(matches!(
        envs1[1].event,
        ChatStreamEvent::StepStarted { step_index: 0 }
    ));
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ThinkingDelta { delta, .. } if delta == "推理过程文本"
    )));
    assert!(envs1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::TextDelta { delta, .. } if delta == "第一轮回复"
    )));
    assert!(
        envs1
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::StepFinished { step_index: 0 }))
    );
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

    // 所有发往前端的原始 JSON 不得含 signature / redacted_thinking / ModelCompleted
    let joined_raw1 = cap1.raw_jsons.lock().unwrap().join("\n");
    for forbidden in [
        "sig_opaque_must_not_leak_001",
        "redacted_opaque_must_not_leak_002",
        "signature",
        "redacted_thinking",
        "model_completed",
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

    // 切换为 Bearer 模式后应发送 Authorization: Bearer 头而非 x-api-key
    let (bearer_url, bearer_recorded) =
        spawn_mock_server(vec![MockResponse::Sse(sse_text_turn("bearer ok"))]).await;
    runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url: bearer_url,
            auth_mode: AuthModeDto::Bearer,
            api_key: None,
            clear_api_key: false,
        })
        .await
        .unwrap();
    let (ch_bearer, cap_bearer) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证 bearer".into(),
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
    let tmp = TempDir::new("sync-reject");
    let (runtime, _) = make_runtime(&tmp);

    // 1. 空消息被同步拒绝且无 Channel 事件、不建会话
    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "   \n ".into(),
            },
            ch,
        )
        .await
        .expect_err("空白消息应同步拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(cap.envelopes.lock().unwrap().is_empty());
    assert!(runtime.storage().list_sessions().await.unwrap().is_empty());

    // 2. 缺失密钥返回 MISSING_API_KEY，不建空会话、不发 run_finished
    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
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
    blank_driver
        .set_password("zach-agent-blank", "anthropic", "   \t\n ")
        .unwrap();
    let blank_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-blank",
        blank_driver,
    ));
    let blank_runtime = Arc::new(
        ChatRuntime::with_components(tmp.path.join("blank.json"), blank_creds, no_proxy_client())
            .unwrap(),
    );
    assert!(!blank_runtime.get_runtime_status().await.api_key_configured);
    let (ch_blank, cap_blank) = capture_channel(Arc::clone(&blank_runtime));
    let err_blank = blank_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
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
    let fault_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-fault",
        Arc::new(FaultDriver),
    ));
    let fault_runtime = Arc::new(
        ChatRuntime::with_components(tmp.path.join("fault.json"), fault_creds, no_proxy_client())
            .unwrap(),
    );
    let (ch, cap) = capture_channel(Arc::clone(&fault_runtime));
    let err = fault_runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "你好".into(),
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
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-valid-reentry")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    let (ch_missing, _) = capture_channel(Arc::clone(&runtime));
    let err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some("nonexistent-session".into()),
                content: "你好".into(),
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
    let tmp = TempDir::new("cancel-run");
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
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-cancel-test")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写一篇长文".into(),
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
    let tmp = TempDir::new("provider-errors");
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
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-leaked-401-99999")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    // 1. HTTP 401 携带伪造密钥片段 -> 唯一 run_finished(failed) + PROVIDER_ERROR + 全脱敏 + 锁先释放
    let (ch1, cap1) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 401".into(),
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
    let tmp = TempDir::new("max-steps");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-max-steps",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client())
            .unwrap()
            .with_max_steps(2),
    );

    let (base_url, _) = spawn_mock_server(vec![
        MockResponse::Sse(sse_tool_use_turn("toolu_1")),
        MockResponse::Sse(sse_tool_use_turn("toolu_2")),
    ])
    .await;

    runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-max-steps")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Arc::clone(&runtime));
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "循环工具调用".into(),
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
}

#[tokio::test]
async fn background_panic_and_abort_unlock_before_single_fallback_failed_terminal() {
    // 场景 A：后台任务 panic
    let tmp_panic = TempDir::new("panic-guard");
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
        ChatRuntime::with_components(tmp_panic.config_path(), creds_p, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&panic_storage) as Arc<dyn Storage>),
    );
    let (base_url_p, _) =
        spawn_mock_server(vec![MockResponse::Sse(sse_text_turn("恢复成功"))]).await;
    runtime_p
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url: base_url_p,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-panic-test")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    let (ch_p, cap_p) = capture_channel(Arc::clone(&runtime_p));
    let ack_p = runtime_p
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 panic".into(),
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
            },
            ch_recover,
        )
        .await
        .expect("panic 兜底释放锁后同会话应可立即续聊");
    wait_finish(&cap_recover).await;

    // 场景 B：后台任务 abort
    let tmp_abort = TempDir::new("abort-guard");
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
        .save_connection_config(SaveConnectionConfigInput {
            model: DEFAULT_MODEL.into(),
            base_url: base_url_a,
            auth_mode: AuthModeDto::ApiKey,
            api_key: Some(SecretString::new("sk-ant-abort-test")),
            clear_api_key: false,
        })
        .await
        .unwrap();

    let (ch_a, cap_a) = capture_channel(Arc::clone(&runtime_a));
    let (ack_a, handle_a) = runtime_a
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "将被 abort".into(),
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
            },
            ch_after_abort,
        )
        .await
        .expect("abort 兜底释放锁后同会话应可立即续聊");
    wait_finish(&cap_after_abort).await;
    release.notify_waiters();
}

#[tokio::test]
async fn corrupt_connection_json_falls_back_to_defaults_and_subsequent_save_recovers() {
    let tmp = TempDir::new("corrupt-config");
    let config_path = tmp.config_path();
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();

    // 1. 语法损坏 JSON 回退默认值
    std::fs::write(&config_path, "{ not valid json").unwrap();
    let (runtime, _) = make_runtime(&tmp);
    let status = runtime.get_runtime_status().await;
    assert_eq!(status.model, DEFAULT_MODEL);
    assert_eq!(status.base_url, provider_anthropic::DEFAULT_BASE_URL);
    assert_eq!(status.auth_mode, AuthModeDto::ApiKey);

    // 2. 语法合法但语义非法（file:// URL 或非 anthropic 提供方）同样回退默认值，绝不装载非法配置
    for invalid_json in [
        json!({
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "baseUrl": "file:///etc/passwd",
            "authMode": "api_key"
        }),
        json!({
            "provider": "openai",
            "model": "claude-sonnet-4-5",
            "baseUrl": "https://api.anthropic.com",
            "authMode": "api_key"
        }),
        json!({
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "baseUrl": "https://user:pass@api.example.com",
            "authMode": "api_key"
        }),
    ] {
        std::fs::write(&config_path, invalid_json.to_string()).unwrap();
        let (reloaded, _) = make_runtime(&tmp);
        let reloaded_status = reloaded.get_runtime_status().await;
        assert_eq!(reloaded_status.provider, DEFAULT_PROVIDER);
        assert_eq!(reloaded_status.model, DEFAULT_MODEL);
        assert_eq!(
            reloaded_status.base_url,
            provider_anthropic::DEFAULT_BASE_URL
        );
    }

    runtime
        .save_connection_config(SaveConnectionConfigInput {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            api_key: None,
            clear_api_key: false,
        })
        .await
        .unwrap();
    let recovered: ConnectionConfig =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(recovered.model, DEFAULT_MODEL);
}
