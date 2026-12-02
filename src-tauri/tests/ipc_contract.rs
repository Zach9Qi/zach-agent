//! T-012 / T-018（ADR-0010 / ADR-0011）IPC 契约测试与真实 `RuntimeAuthority` ACL 正/负向测试。
//!
//! 锁住全部 9 个应用命令的 JSON 入参键名、DTO `camelCase` 字段与 `deny_unknown_fields`、
//! 双端黄金 DTO 契约、`SessionDetailDto` 安全投影零残留、`ChatStreamEnvelope` 事件标签与 `IpcErrorCode` 枚举、
//! 二次脱敏规则，以及 `tauri::test::mock_builder` + `generate_context!()` 下的最小授权边界。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{
    ContentBlock, CoreError, Message, ProtocolKind, ReasoningOpaque, Role, SecretString,
    SessionRecord, StoredMessage, ToolResultContent,
};
use serde_json::{Value, json};
use tauri::Manager;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::webview::InvokeRequest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zach_agent_lib::{
    AuthModeDto, CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto, ChatRuntime,
    ChatStreamEnvelope, ChatStreamEvent, DEFAULT_MODEL, DEFAULT_PROVIDER, DeleteSessionAck,
    IpcError, IpcErrorCode, KeychainCredentialStore, KeychainDriver, PlatformDto,
    RenameSessionInput, RunFinishedOutcomeDto, RuntimeStatusDto, SaveConnectionConfigInput,
    SendMessageInput, SessionDetailDto, SessionIdInput, SessionSummaryDto, StartRunAck,
    TokenUsageDto, configure_builder, project_session_detail, to_ipc_error,
};

#[derive(Default)]
struct MemoryDriver {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl KeychainDriver for MemoryDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .get(&(service.to_owned(), user.to_owned()))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .insert((service.to_owned(), user.to_owned()), password.to_owned());
        Ok(())
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .remove(&(service.to_owned(), user.to_owned()))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

struct TempConfigDir {
    dir: PathBuf,
}

impl TempConfigDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-ipc-contract-{tag}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时测试目录失败");
        Self { dir }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join("connection.json")
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn local_origin() -> tauri::Url {
    if cfg!(any(windows, target_os = "android")) {
        "http://tauri.localhost/"
    } else {
        "tauri://localhost/"
    }
    .parse()
    .expect("本地测试 Origin 应合法")
}

fn remote_origin() -> tauri::Url {
    "https://evil.example.com/"
        .parse()
        .expect("远端测试 Origin 应合法")
}

fn make_invoke(cmd: &str, origin: tauri::Url, body: Value) -> InvokeRequest {
    InvokeRequest {
        cmd: cmd.to_owned(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: origin,
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: tauri::test::INVOKE_KEY.to_owned(),
    }
}

fn sorted_keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("期望 JSON 对象")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest::Client 失败")
}

#[test]
fn runtime_status_dto_serializes_with_exact_camel_case_keys_and_no_secret_fields() {
    let dto = RuntimeStatusDto {
        platform: PlatformDto::current(),
        provider: DEFAULT_PROVIDER.to_owned(),
        model: DEFAULT_MODEL.to_owned(),
        base_url: provider_anthropic::DEFAULT_BASE_URL.to_owned(),
        auth_mode: AuthModeDto::ApiKey,
        api_key_configured: false,
    };
    let val = serde_json::to_value(&dto).unwrap();
    assert_eq!(
        sorted_keys(&val),
        [
            "apiKeyConfigured",
            "authMode",
            "baseUrl",
            "model",
            "platform",
            "provider",
        ]
    );
    assert_eq!(val["provider"], "anthropic");
    assert_eq!(val["model"], "claude-sonnet-4-5");
    assert_eq!(val["authMode"], "api_key");
    assert_eq!(val["apiKeyConfigured"], false);
    assert!(matches!(
        val["platform"].as_str(),
        Some("macos" | "windows" | "linux")
    ));

    let bearer_val = serde_json::to_value(AuthModeDto::Bearer).unwrap();
    assert_eq!(bearer_val, "bearer");
    assert_eq!(serde_json::to_value(PlatformDto::Macos).unwrap(), "macos");
    assert_eq!(
        serde_json::to_value(PlatformDto::Windows).unwrap(),
        "windows"
    );
    assert_eq!(serde_json::to_value(PlatformDto::Linux).unwrap(), "linux");
}

#[test]
fn save_connection_config_input_enforces_camel_case_deny_unknown_fields_and_redacted_debug() {
    let parsed: SaveConnectionConfigInput = serde_json::from_value(json!({
        "model": "claude-sonnet-4-5",
        "baseUrl": "https://api.anthropic.com",
        "authMode": "bearer",
        "apiKey": "sk-ant-secret-debug-check-999",
        "clearApiKey": false
    }))
    .expect("合法 SaveConnectionConfigInput 应反序列化成功");
    assert_eq!(parsed.model, "claude-sonnet-4-5");
    assert_eq!(parsed.base_url, "https://api.anthropic.com");
    assert_eq!(parsed.auth_mode, AuthModeDto::Bearer);
    assert!(!parsed.clear_api_key);
    assert_eq!(
        parsed.api_key.as_ref().map(SecretString::expose),
        Some("sk-ant-secret-debug-check-999")
    );

    let debug = format!("{parsed:?}");
    assert!(
        !debug.contains("sk-ant-secret-debug-check-999"),
        "Debug 不得泄露明文密钥：{debug}"
    );
    assert!(
        debug.contains("[REDACTED]"),
        "Debug 应输出 [REDACTED]：{debug}"
    );

    // 省略可选字段与 null apiKey 均合法
    let omitted: SaveConnectionConfigInput = serde_json::from_value(json!({
        "model": "claude-sonnet-4-5",
        "baseUrl": "https://api.anthropic.com",
        "authMode": "api_key"
    }))
    .unwrap();
    assert!(omitted.api_key.is_none());
    assert!(!omitted.clear_api_key);

    let null_key: SaveConnectionConfigInput = serde_json::from_value(json!({
        "model": "claude-sonnet-4-5",
        "baseUrl": "https://api.anthropic.com",
        "authMode": "api_key",
        "apiKey": null
    }))
    .unwrap();
    assert!(null_key.api_key.is_none());

    // 未知字段必须被 deny_unknown_fields 拒绝
    let unknown = serde_json::from_value::<SaveConnectionConfigInput>(json!({
        "model": "claude-sonnet-4-5",
        "baseUrl": "https://api.anthropic.com",
        "authMode": "api_key",
        "extraField": true
    }));
    assert!(unknown.is_err(), "未知字段必须被拒绝");
}

#[test]
fn send_message_and_cancel_run_inputs_enforce_camel_case_and_deny_unknown_fields() {
    let send_new: SendMessageInput = serde_json::from_value(json!({
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_new.session_id, None);
    assert_eq!(send_new.content, "你好");

    let send_null: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_null.session_id, None);

    let send_existing: SendMessageInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "content": "继续"
    }))
    .unwrap();
    assert_eq!(send_existing.session_id.as_deref(), Some("sess-1"));

    assert!(
        serde_json::from_value::<SendMessageInput>(json!({
            "content": "你好",
            "session_id": "wrong-case"
        }))
        .is_err(),
        "SendMessageInput 必须拒绝 snake_case 或未知字段"
    );

    let cancel_min: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1"
    }))
    .unwrap();
    assert_eq!(cancel_min.session_id, "sess-1");
    assert_eq!(cancel_min.run_id, None);

    let cancel_full: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "runId": "run-2"
    }))
    .unwrap();
    assert_eq!(cancel_full.run_id.as_deref(), Some("run-2"));

    assert!(
        serde_json::from_value::<CancelRunInput>(json!({
            "sessionId": "sess-1",
            "unexpected": 1
        }))
        .is_err(),
        "CancelRunInput 必须拒绝未知字段"
    );

    let start_ack = serde_json::to_value(StartRunAck {
        session_id: "sess-1".into(),
        run_id: "run-1".into(),
    })
    .unwrap();
    assert_eq!(sorted_keys(&start_ack), ["runId", "sessionId"]);

    let cancel_ack = serde_json::to_value(CancelRunAck { accepted: true }).unwrap();
    assert_eq!(sorted_keys(&cancel_ack), ["accepted"]);
}

#[test]
fn token_usage_and_ipc_error_codes_match_contract() {
    let min_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        ..TokenUsageDto::default()
    })
    .unwrap();
    assert_eq!(sorted_keys(&min_usage), ["inputTokens", "outputTokens"]);

    let full_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        cache_read_tokens: Some(3),
        cache_creation_tokens: Some(4),
        reasoning_tokens: Some(5),
        total_tokens: Some(30),
    })
    .unwrap();
    assert_eq!(
        sorted_keys(&full_usage),
        [
            "cacheCreationTokens",
            "cacheReadTokens",
            "inputTokens",
            "outputTokens",
            "reasoningTokens",
            "totalTokens",
        ]
    );

    let expected_codes = [
        (IpcErrorCode::InvalidInput, "INVALID_INPUT"),
        (IpcErrorCode::MissingApiKey, "MISSING_API_KEY"),
        (IpcErrorCode::CredentialError, "CREDENTIAL_ERROR"),
        (IpcErrorCode::RunAlreadyActive, "RUN_ALREADY_ACTIVE"),
        (IpcErrorCode::ProviderError, "PROVIDER_ERROR"),
        (IpcErrorCode::StorageError, "STORAGE_ERROR"),
        (IpcErrorCode::InternalError, "INTERNAL_ERROR"),
    ];
    for (variant, expected) in expected_codes {
        assert_eq!(serde_json::to_value(variant).unwrap(), json!(expected));
        let err = IpcError {
            code: variant,
            message: "测试消息".into(),
            retryable: false,
        };
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(sorted_keys(&v), ["code", "message", "retryable"]);
        assert_eq!(v["code"], expected);
    }
}

#[test]
fn chat_stream_envelope_serializes_all_variants_with_snake_tags_and_camel_fields() {
    let cases = vec![
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 0,
                event: ChatStreamEvent::RunStarted,
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 0,
                "type": "run_started"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 1,
                event: ChatStreamEvent::StepStarted { step_index: 0 },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 1,
                "type": "step_started",
                "stepIndex": 0
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 2,
                event: ChatStreamEvent::ThinkingDelta {
                    step_index: 0,
                    block_index: 0,
                    delta: "思考中".into(),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 2,
                "type": "thinking_delta",
                "stepIndex": 0,
                "blockIndex": 0,
                "delta": "思考中"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 3,
                event: ChatStreamEvent::TextDelta {
                    step_index: 0,
                    block_index: 1,
                    delta: "你好".into(),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 3,
                "type": "text_delta",
                "stepIndex": 0,
                "blockIndex": 1,
                "delta": "你好"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 4,
                event: ChatStreamEvent::StepFinished { step_index: 0 },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 4,
                "type": "step_finished",
                "stepIndex": 0
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 5,
                event: ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Completed,
                    usage: TokenUsageDto {
                        input_tokens: 12,
                        output_tokens: 34,
                        ..TokenUsageDto::default()
                    },
                    error: None,
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 5,
                "type": "run_finished",
                "outcome": "completed",
                "usage": {
                    "inputTokens": 12,
                    "outputTokens": 34
                }
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 6,
                event: ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Failed,
                    usage: TokenUsageDto::default(),
                    error: Some(IpcError {
                        code: IpcErrorCode::ProviderError,
                        message: "网关拒绝".into(),
                        retryable: true,
                    }),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 6,
                "type": "run_finished",
                "outcome": "failed",
                "usage": {
                    "inputTokens": 0,
                    "outputTokens": 0
                },
                "error": {
                    "code": "PROVIDER_ERROR",
                    "message": "网关拒绝",
                    "retryable": true
                }
            }),
        ),
    ];

    for (envelope, expected) in cases {
        assert_eq!(serde_json::to_value(&envelope).unwrap(), expected);
    }

    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::Cancelled).unwrap(),
        "cancelled"
    );
    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::MaxStepsExceeded).unwrap(),
        "max_steps_exceeded"
    );
}

#[test]
fn to_ipc_error_maps_core_errors_and_redacts_all_secret_patterns() {
    let provider_err = CoreError::Provider {
        code: Some("authentication_error".into()),
        message: concat!(
            "认证失败 sk-ant-api03-secret-99999 ",
            "Bearer gw_bearer_token_123 ",
            "Bearer \"quoted_bearer_124\" ",
            "x-api-key: raw_key_42 ",
            "x-api-key=eq_key_55 ",
            "{\"x-api-key\": \"json_key_66\", \"x-api-key\" : \"spaced_json_key_67\", ",
            "\"authorization\": \"Bearer json_auth_77\", \"authorization\" : \"Basic spaced_auth_78\"} ",
            "Authorization: raw_auth_88 ",
            "Authorization: Bearer \"quoted_auth_bearer_89\" ",
            "Authorization: Basic 'quoted_basic_90'"
        )
        .into(),
        retryable: true,
        status_code: Some(401),
    };
    let mapped = to_ipc_error(&provider_err);
    assert_eq!(mapped.code, IpcErrorCode::ProviderError);
    assert!(mapped.retryable);
    for leak in [
        "sk-ant-api03-secret-99999",
        "gw_bearer_token_123",
        "quoted_bearer_124",
        "raw_key_42",
        "eq_key_55",
        "json_key_66",
        "spaced_json_key_67",
        "json_auth_77",
        "spaced_auth_78",
        "raw_auth_88",
        "quoted_auth_bearer_89",
        "quoted_basic_90",
    ] {
        assert!(
            !mapped.message.contains(leak),
            "错误消息未擦除敏感片段 `{leak}`：{}",
            mapped.message
        );
    }
    assert!(mapped.message.contains("[REDACTED]"));

    assert_eq!(
        to_ipc_error(&CoreError::InvalidInput {
            message: "坏输入".into()
        })
        .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        to_ipc_error(&CoreError::Credential {
            message: "钥匙串失败".into()
        })
        .code,
        IpcErrorCode::CredentialError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Storage {
            message: "存储失败".into()
        })
        .code,
        IpcErrorCode::StorageError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Internal {
            message: "task-123456 内部故障 sk-internal-123456".into()
        }),
        IpcError {
            code: IpcErrorCode::InternalError,
            message: "内核内部错误: task-123456 内部故障 [REDACTED]".into(),
            retryable: false,
        }
    );
}

#[test]
fn acl_allows_all_nine_commands_from_main_local_origin() {
    // 启本地最小 HTTP 应答服务器，验证 send_message 在真实 mock_builder + ACL 下也能走完命令绑定与通道反序列化。
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (addr, server_handle) = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let sse = concat!(
                    "event: message_start\n",
                    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_acl\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                    "event: content_block_start\n",
                    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
                    "event: content_block_stop\n",
                    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                    "event: message_delta\n",
                    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
                    "event: message_stop\n",
                    "data: {\"type\":\"message_stop\"}\n\n",
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        (addr, handle)
    });

    let tmp = TempConfigDir::new("acl-allow");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-acl-test",
        driver,
    ));
    let chat_runtime =
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client()).unwrap();

    let app = configure_builder(tauri::test::mock_builder(), Some(chat_runtime))
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");

    // 通过 app.run_return 真实执行 .setup 生命周期，验证 setup 自动创建 main 窗口且 5 个命令全过 ACL。
    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);
    let base_url = format!("http://{addr}");
    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");

        // 1. app_info
        let info_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("app_info", local_origin(), json!({})),
        )
        .expect("main 本地源调用 app_info 应通过 ACL");
        let info_json: Value = info_res.deserialize().expect("反序列化 AppInfo 失败");
        assert_eq!(info_json["coreName"], "agent-core");

        // 2. get_runtime_status
        let status_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("get_runtime_status", local_origin(), json!({})),
        )
        .expect("main 本地源调用 get_runtime_status 应通过 ACL");
        let status_json: Value = status_res
            .deserialize()
            .expect("反序列化 RuntimeStatusDto 失败");
        assert_eq!(status_json["model"], DEFAULT_MODEL);
        assert_eq!(status_json["apiKeyConfigured"], false);

        // 3. save_connection_config (使用 { input } 键名)
        let save_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "save_connection_config",
                local_origin(),
                json!({
                    "input": {
                        "model": "claude-sonnet-4-5",
                        "baseUrl": base_url,
                        "authMode": "api_key",
                        "apiKey": "sk-ant-acl-test-123456"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 save_connection_config 应通过 ACL");
        let saved_json: Value = save_res
            .deserialize()
            .expect("反序列化 save_connection_config 返回失败");
        assert_eq!(saved_json["apiKeyConfigured"], true);

        // 4. send_message (使用 { input, onEvent } 键名)
        let send_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "send_message",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": null,
                        "content": "ping"
                    },
                    "onEvent": "__CHANNEL__:1"
                }),
            ),
        )
        .expect("main 本地源调用 send_message 应通过 ACL");
        let ack: StartRunAck = send_res.deserialize().expect("反序列化 StartRunAck 失败");
        assert!(!ack.session_id.is_empty());
        assert!(!ack.run_id.is_empty());

        // 5. cancel_run (使用 { input } 键名)
        let cancel_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "cancel_run",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": ack.session_id,
                        "runId": ack.run_id
                    }
                }),
            ),
        )
        .expect("main 本地源调用 cancel_run 应通过 ACL");
        let _cancel_ack: CancelRunAck = cancel_res
            .deserialize()
            .expect("反序列化 CancelRunAck 失败");

        // 6. list_sessions
        let list_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("list_sessions", local_origin(), json!({})),
        )
        .expect("main 本地源调用 list_sessions 应通过 ACL");
        let sessions: Vec<SessionSummaryDto> = list_res
            .deserialize()
            .expect("反序列化 list_sessions 返回失败");
        assert!(
            sessions.iter().any(|s| s.id == ack.session_id),
            "list_sessions 应包含新建会话"
        );

        // 7. get_session_detail (使用 { input } 键名)
        let detail_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "get_session_detail",
                local_origin(),
                json!({ "input": { "sessionId": ack.session_id } }),
            ),
        )
        .expect("main 本地源调用 get_session_detail 应通过 ACL");
        let detail: SessionDetailDto = detail_res
            .deserialize()
            .expect("反序列化 SessionDetailDto 失败");
        assert_eq!(detail.session.id, ack.session_id);

        // 8. rename_session (使用 { input } 键名)
        let rename_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "rename_session",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": ack.session_id,
                        "title": "ACL 重命名测试"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 rename_session 应通过 ACL");
        let renamed: SessionSummaryDto = rename_res
            .deserialize()
            .expect("反序列化 rename_session 返回失败");
        assert_eq!(renamed.title, "ACL 重命名测试");

        // 9. delete_session (对不存在 ID 幂等删除验证 ACL 放行，避免与刚启动的后台运行撞锁)
        let delete_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "delete_session",
                local_origin(),
                json!({ "input": { "sessionId": "non-existent-acl-session" } }),
            ),
        )
        .expect("main 本地源调用 delete_session 应通过 ACL");
        let delete_ack: DeleteSessionAck = delete_res
            .deserialize()
            .expect("反序列化 DeleteSessionAck 失败");
        assert!(!delete_ack.deleted);

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成 ACL 正向断言"
    );

    server_handle.abort();
    rt.block_on(async {
        let _ = server_handle.await;
    });
}

#[test]
fn acl_rejects_non_main_window_remote_origin_and_undeclared_event_listen() {
    let tmp = TempConfigDir::new("acl-deny");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-acl-deny",
        driver,
    ));
    let chat_runtime =
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client()).unwrap();

    let app = configure_builder(tauri::test::mock_builder(), Some(chat_runtime))
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");

    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);
    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");
        let secondary_window =
            tauri::WebviewWindowBuilder::new(app_handle, "secondary", Default::default())
                .build()
                .expect("创建辅助窗口失败");

        let all_commands = [
            ("app_info", json!({})),
            ("get_runtime_status", json!({})),
            (
                "save_connection_config",
                json!({
                    "input": {
                        "model": "claude-sonnet-4-5",
                        "baseUrl": "https://api.anthropic.com",
                        "authMode": "api_key"
                    }
                }),
            ),
            (
                "send_message",
                json!({
                    "input": { "sessionId": null, "content": "hi" },
                    "onEvent": "__CHANNEL__:1"
                }),
            ),
            ("cancel_run", json!({ "input": { "sessionId": "s1" } })),
            ("list_sessions", json!({})),
            (
                "get_session_detail",
                json!({ "input": { "sessionId": "s1" } }),
            ),
            (
                "rename_session",
                json!({ "input": { "sessionId": "s1", "title": "新标题" } }),
            ),
            ("delete_session", json!({ "input": { "sessionId": "s1" } })),
        ];

        // 1. 非 main 窗口调用任意应用命令均应被 RuntimeAuthority 拒绝
        for (cmd, body) in &all_commands {
            let err = tauri::test::get_ipc_response(
                &secondary_window,
                make_invoke(cmd, local_origin(), body.clone()),
            )
            .expect_err(&format!("非 main 窗口调用 {cmd} 必须被 ACL 拒绝"));
            let text = err.to_string();
            assert!(
                text.contains("not allowed") || text.contains("ACL") || text.contains("permission"),
                "非 main 窗口拒绝信息应来自 ACL，实际：{text}"
            );
        }

        // 2. main 窗口在远端 Origin 调用任意应用命令均应被 RuntimeAuthority 拒绝
        for (cmd, body) in &all_commands {
            let err = tauri::test::get_ipc_response(
                &main_window,
                make_invoke(cmd, remote_origin(), body.clone()),
            )
            .expect_err(&format!("远端 Origin 调用 {cmd} 必须被 ACL 拒绝"));
            let text = err.to_string();
            assert!(
                text.contains("not allowed") || text.contains("ACL") || text.contains("permission"),
                "远端 Origin 拒绝信息应来自 ACL，实际：{text}"
            );
        }

        // 3. main 窗口本地 Origin 调用未声明的 plugin:event|listen 必须被 RuntimeAuthority 拒绝
        let event_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "plugin:event|listen",
                local_origin(),
                json!({
                    "event": "chat-stream",
                    "target": { "kind": "Any" },
                    "handler": 1
                }),
            ),
        )
        .expect_err("未声明的 plugin:event|listen 必须被 ACL 拒绝");
        let event_text = event_err.to_string();
        assert!(
            event_text.contains("not allowed")
                || event_text.contains("ACL")
                || event_text.contains("permission"),
            "plugin:event|listen 拒绝信息应来自 ACL，实际：{event_text}"
        );

        verified_cb.store(true, Ordering::SeqCst);
        secondary_window.close().expect("关闭辅助测试窗口失败");
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成 ACL 负向断言"
    );
}

#[test]
fn session_dtos_align_with_shared_golden_fixture_and_deny_unknown_fields() {
    const GOLDEN_RAW: &str = include_str!("../../src/test/fixtures/session-ipc-golden.json");
    let golden: Value = serde_json::from_str(GOLDEN_RAW).expect("黄金 DTO JSON 必须合法");

    let sid_input: SessionIdInput = serde_json::from_value(golden["sessionIdInput"].clone())
        .expect("黄金 SessionIdInput 应反序列化成功");
    assert_eq!(sid_input.session_id, "sess-golden-1");
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "session_id": "s1" })).is_err(),
        "SessionIdInput 必须拒绝 snake_case"
    );
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "sessionId": "s1", "extra": 1 })).is_err(),
        "SessionIdInput 必须拒绝未知字段"
    );

    let rename_input: RenameSessionInput =
        serde_json::from_value(golden["renameSessionInput"].clone())
            .expect("黄金 RenameSessionInput 应反序列化成功");
    assert_eq!(rename_input.session_id, "sess-golden-1");
    assert_eq!(rename_input.title, "重构存储层契约");
    assert!(
        serde_json::from_value::<RenameSessionInput>(json!({
            "sessionId": "s1",
            "title": "x",
            "extra": true
        }))
        .is_err(),
        "RenameSessionInput 必须拒绝未知字段"
    );

    let summary_with_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
        },
        false,
    );
    assert_eq!(
        serde_json::to_value(&summary_with_model).unwrap(),
        golden["sessionSummary"]
    );

    let summary_without_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-2".into(),
            title: "无模型字段旧会话".into(),
            model: None,
            created_at_ms: 1_733_000_000_000,
            updated_at_ms: 1_733_000_010_000,
        },
        true,
    );
    let without_model_val = serde_json::to_value(&summary_without_model).unwrap();
    assert_eq!(without_model_val, golden["sessionSummaryWithoutModel"]);
    assert!(
        without_model_val.get("model").is_none(),
        "model 为 None 时必须省略该键"
    );

    let delete_ack = DeleteSessionAck { deleted: true };
    assert_eq!(
        serde_json::to_value(delete_ack).unwrap(),
        golden["deleteSessionAck"]
    );

    let detail = project_session_detail(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
        },
        &[
            StoredMessage {
                id: "m-user-1".into(),
                session_id: "sess-golden-1".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请总结本次持久化改造".into(),
                    }],
                },
                created_at_ms: 1_733_100_010_000,
            },
            StoredMessage {
                id: "m-asst-1".into(),
                session_id: "sess-golden-1".into(),
                seq: 1,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第一段结论".into(),
                    }],
                },
                created_at_ms: 1_733_100_020_000,
            },
            StoredMessage {
                id: "m-asst-2".into(),
                session_id: "sess-golden-1".into(),
                seq: 2,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第二段细节".into(),
                    }],
                },
                created_at_ms: 1_733_100_030_000,
            },
        ],
        false,
    );
    assert_eq!(
        serde_json::to_value(&detail).unwrap(),
        golden["sessionDetail"]
    );
    assert_eq!(
        detail.messages[0],
        ChatMessageDto {
            id: "m-user-1".into(),
            role: ChatMessageRoleDto::User,
            content: "请总结本次持久化改造".into(),
            status: None,
        }
    );
}

#[test]
fn project_session_detail_excludes_tool_results_opaque_and_all_secret_patterns() {
    let session = SessionRecord {
        id: "sess-redact-check".into(),
        title: "安全投影测试".into(),
        model: Some("claude-sonnet-4-5".into()),
        created_at_ms: 1000,
        updated_at_ms: 2000,
    };

    let messages = vec![
        // 乱序传入以验证按 seq ASC 划分，以及首条 User 前孤立记录归虚拟前置区间。
        StoredMessage {
            id: "m-orphan-tool".into(),
            session_id: "sess-redact-check".into(),
            seq: 1,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "orphan-tu".into(),
                    content: vec![ToolResultContent::Text(
                        "orphan ghp_OrphanLeakToken1234567890".into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1002,
        },
        StoredMessage {
            id: "m-orphan-asst".into(),
            session_id: "sess-redact-check".into(),
            seq: 0,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "前置系统问候".into(),
                }],
            },
            created_at_ms: 1001,
        },
        StoredMessage {
            id: "m-u1".into(),
            session_id: "sess-redact-check".into(),
            seq: 2,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "检查环境变量".into(),
                }],
            },
            created_at_ms: 1010,
        },
        StoredMessage {
            id: "m-a1".into(),
            session_id: "sess-redact-check".into(),
            seq: 3,
            message: Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "思考过程不应混入正文".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_secret_thinking_opaque_payload_001".into(),
                            item_id: Some("rs_thinking_001".into()),
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_secret_redacted_opaque_payload_002".into(),
                            item_id: Some("rs_redacted_002".into()),
                        },
                    },
                    ContentBlock::ToolUse {
                        id: "tu-secret".into(),
                        name: "shell".into(),
                        input: json!({
                            "cmd": "env",
                            "api_key": "sk-tool-arg-secret-999"
                        }),
                    },
                    ContentBlock::Text { text: "".into() },
                    ContentBlock::Text {
                        text: "正在分析配置".into(),
                    },
                ],
            },
            created_at_ms: 1020,
        },
        StoredMessage {
            id: "m-t1".into(),
            session_id: "sess-redact-check".into(),
            seq: 4,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu-secret".into(),
                    content: vec![ToolResultContent::Text(
                        concat!(
                            "GITHUB_TOKEN=ghp_SecretToken1234567890abcd ",
                            "AWS_KEY=AKIAIOSFODNN7EXAMPLE ",
                            "api_key=raw_inline_api_key_secret ",
                            "password=super_secret_db_pwd ",
                            "DSN=https://dbuser:dbpass999@internal.example.com/prod"
                        )
                        .into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1030,
        },
        StoredMessage {
            id: "m-a2".into(),
            session_id: "sess-redact-check".into(),
            seq: 5,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "已核验完成，未发现异常。".into(),
                }],
            },
            created_at_ms: 1040,
        },
        // 第 2 回合仅含工具交互与思考，无任何 Assistant Text，不输出空助手消息或 tool 消息。
        StoredMessage {
            id: "m-u2".into(),
            session_id: "sess-redact-check".into(),
            seq: 6,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "只运行工具".into(),
                }],
            },
            created_at_ms: 1050,
        },
        StoredMessage {
            id: "m-a3".into(),
            session_id: "sess-redact-check".into(),
            seq: 7,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "tu-only".into(),
                    name: "read".into(),
                    input: json!({ "path": ".env" }),
                }],
            },
            created_at_ms: 1060,
        },
        StoredMessage {
            id: "m-t2".into(),
            session_id: "sess-redact-check".into(),
            seq: 8,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu-only".into(),
                    content: vec![ToolResultContent::Text(
                        "password=turn2_hidden_secret".into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1070,
        },
    ];

    let detail = project_session_detail(session, &messages, false);
    assert_eq!(detail.messages.len(), 4);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[0].content, "前置系统问候");
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[1].content, "检查环境变量");
    assert_eq!(detail.messages[2].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[2].content,
        "正在分析配置\n\n已核验完成，未发现异常。"
    );
    assert_eq!(detail.messages[3].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[3].content, "只运行工具");

    let serialized = serde_json::to_string(&detail).expect("序列化 SessionDetailDto 失败");
    for forbidden in [
        "\"role\":\"tool\"",
        "opaque",
        "sig_secret_thinking_opaque_payload_001",
        "enc_secret_redacted_opaque_payload_002",
        "rs_thinking_001",
        "rs_redacted_002",
        "思考过程不应混入正文",
        "sk-tool-arg-secret-999",
        "ghp_",
        "AKIA",
        "api_key=",
        "password=",
        "dbuser:dbpass999@",
        "turn2_hidden_secret",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "SessionDetailDto 序列化 JSON 泄露禁止字段 `{forbidden}`：{serialized}"
        );
    }
}
