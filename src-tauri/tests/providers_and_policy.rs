//! T-024（ADR-0013）集成测试：
//! 1. 多 Profile 同协议与三协议路由、跨协议续聊、运行中切换快照隔离、激活态收敛与空激活态前置拒登；
//! 2. `sync_provider_models` 临时密钥即用即丢、跨变更 URL 拒复用已存密钥、空密钥/缺密钥错误码与 `customModels` 保留；
//! 3. `policy.json` 持久化五工具默认动作、自定义规则、禁用路径双层拦截、保存清会话内存缓存与防跨工具 `Allow` 绕过属性矩阵。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, RiskLevel, SecretString, Tool, ToolCallContext, ToolDefinition,
    ToolHookDecision, ToolOutput, ToolResultContent,
};
use approval_policy::ApprovalPolicyEngine;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zach_agent_lib::{
    AnthropicProfileOptionsDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent,
    CustomPolicyRuleDto, DEFAULT_PROFILE_ID, DeleteProviderProfileInput, IpcErrorCode,
    KeychainCredentialStore, KeychainDriver, OpenAiChatProfileOptionsDto, OpenAiMaxTokensParamDto,
    OpenAiSystemRoleDto, PersistentPolicyConfig, PolicyEffectKindDto, ProtocolKindDto,
    ReasoningEffortDto, RunFinishedOutcomeDto, SafeCommandPrefix, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SendMessageInput, SessionAlwaysGrant, SessionApprovalHook,
    SessionApprovalStore, SetActiveModelInput, SetMaxStepsInput, SetModelReasoningEffortInput,
    SyncProviderModelsInput, WorkspaceBoundaryDto, build_policy_config_from_settings,
    build_workspace_tools_and_engine_with_policy, profile_credential_key,
    validate_custom_policy_rule,
};

#[derive(Default)]
struct MemoryDriver {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl KeychainDriver for MemoryDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        self.entries
            .lock()
            .expect("锁中毒")
            .get(&(service.to_owned(), user.to_owned()))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("锁中毒")
            .insert((service.to_owned(), user.to_owned()), password.to_owned());
        Ok(())
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("锁中毒")
            .remove(&(service.to_owned(), user.to_owned()))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("zach-agent-t024-{tag}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("创建临时目录失败");
        Self { path }
    }

    fn config_path(&self) -> PathBuf {
        self.path.join("cfg").join("connection.json")
    }

    fn policy_path(&self) -> PathBuf {
        self.path.join("cfg").join("policy.json")
    }

    fn workspace(&self, name: &str) -> PathBuf {
        let p = self.path.join(name);
        fs::create_dir_all(&p).expect("创建工作区目录失败");
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造 reqwest::Client 失败")
}

#[derive(Debug, Clone)]
struct RecordedHttp {
    request_line: String,
    headers: HashMap<String, String>,
    body: String,
}

async fn read_http(socket: &mut TcpStream) -> RecordedHttp {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 头失败");
        assert!(n > 0, "客户端提前断开");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 头非 UTF-8");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("缺少请求行").to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 体失败");
        assert!(n > 0, "HTTP 体未发完");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 体非 UTF-8");
    RecordedHttp {
        request_line,
        headers,
        body,
    }
}

struct MockReply {
    content_type: &'static str,
    body: String,
    gate: Option<Arc<Notify>>,
}

async fn spawn_http_server(replies: Vec<MockReply>) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地测试端口失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地测试端口地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_srv = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(replies)));

    tokio::spawn(async move {
        loop {
            let next = { queue.lock().await.pop_front() };
            let Some(reply) = next else { break };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_srv);
            tokio::spawn(async move {
                let req = read_http(&mut socket).await;
                rec.lock().expect("锁中毒").push(req);
                if let Some(gate) = reply.gate {
                    gate.notified().await;
                }
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.content_type,
                    reply.body.len(),
                    reply.body
                );
                let _ = socket.write_all(raw.as_bytes()).await;
            });
        }
    });

    (base_url, recorded)
}

fn anthropic_sse_text(text: &str) -> String {
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_a\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":0}}}}}}\n\n",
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

fn openai_chat_sse_text(text: &str) -> String {
    let chunk1 = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12 }
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}

fn openai_responses_sse_text(text: &str) -> String {
    let created = json!({ "type": "response.created", "response": { "id": "resp_1" } });
    let added = json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [] }
    });
    let part = json!({
        "type": "response.content_part.added",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": "" }
    });
    let delta = json!({
        "type": "response.output_text.delta",
        "output_index": 0,
        "content_index": 0,
        "delta": text
    });
    let done = json!({
        "type": "response.content_part.done",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": text }
    });
    let item_done = json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }
    });
    let completed = json!({
        "type": "response.completed",
        "response": {
            "id": "resp_1",
            "status": "completed",
            "output": [{ "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }],
            "usage": { "input_tokens": 10, "output_tokens": 5, "total_tokens": 15 }
        }
    });
    format!(
        "event: response.created\ndata: {created}\n\n\
         event: response.output_item.added\ndata: {added}\n\n\
         event: response.content_part.added\ndata: {part}\n\n\
         event: response.output_text.delta\ndata: {delta}\n\n\
         event: response.content_part.done\ndata: {done}\n\n\
         event: response.output_item.done\ndata: {item_done}\n\n\
         event: response.completed\ndata: {completed}\n\n"
    )
}

struct CapturedStream {
    events: Mutex<Vec<ChatStreamEnvelope>>,
    finished: Notify,
}

fn capture_channel() -> (Channel<ChatStreamEnvelope>, Arc<CapturedStream>) {
    let cap = Arc::new(CapturedStream {
        events: Mutex::new(Vec::new()),
        finished: Notify::new(),
    });
    let cap_cb = Arc::clone(&cap);
    let ch = Channel::new(move |body| {
        if let InvokeResponseBody::Json(raw) = body
            && let Ok(env) = serde_json::from_str::<ChatStreamEnvelope>(&raw)
        {
            let is_done = matches!(env.event, ChatStreamEvent::RunFinished { .. });
            cap_cb.events.lock().expect("锁中毒").push(env);
            if is_done {
                cap_cb.finished.notify_waiters();
            }
        }
        Ok(())
    });
    (ch, cap)
}

async fn wait_finished(cap: &CapturedStream) -> Vec<ChatStreamEnvelope> {
    tokio::time::timeout(Duration::from_secs(5), cap.finished.notified())
        .await
        .expect("等待流结束超时");
    cap.events.lock().expect("锁中毒").clone()
}

fn collect_text(events: &[ChatStreamEnvelope]) -> String {
    let mut out = String::new();
    for env in events {
        if let ChatStreamEvent::TextDelta { delta, .. } = &env.event {
            out.push_str(delta);
        }
    }
    out
}

#[tokio::test]
async fn multi_profile_three_protocol_routing_mid_run_isolation_and_state_machine() {
    let tmp = TempDir::new("three-protocols");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t024-multi",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let runtime =
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client()).unwrap();

    let slow_gate = Arc::new(Notify::new());
    let (ant1_url, ant1_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: anthropic_sse_text("来自 Anthropic 1"),
        gate: Some(Arc::clone(&slow_gate)),
    }])
    .await;
    let (ant2_url, ant2_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: anthropic_sse_text("来自 Anthropic 2 中转"),
        gate: None,
    }])
    .await;
    let (chat_url, chat_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_chat_sse_text("来自 OpenAI Chat"),
        gate: None,
    }])
    .await;
    let (resp_url, resp_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_responses_sse_text("来自 OpenAI Responses"),
        gate: None,
    }])
    .await;

    // 同一协议建两个独立 URL+Key 的 Anthropic 配置，外加 OpenAI Chat 与 OpenAI Responses。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-1".into(),
            name: "Anthropic 官方".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: ant1_url,
            anthropic: Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::ApiKey,
                max_output_tokens: None,
            }),
            openai_chat: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec!["claude-custom-1".into()],
            api_key: Some(SecretString::new("sk-ant-key-one")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .unwrap();

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-2".into(),
            name: "Anthropic 公司中转".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: ant2_url,
            anthropic: Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::Bearer,
                max_output_tokens: None,
            }),
            openai_chat: None,
            synced_models: vec!["claude-opus-4-1".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("gw-ant-key-two")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "chat-gw".into(),
            name: "DeepSeek Chat".into(),
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: chat_url,
            anthropic: None,
            openai_chat: Some(OpenAiChatProfileOptionsDto {
                system_role: OpenAiSystemRoleDto::System,
                max_tokens_param: OpenAiMaxTokensParamDto::MaxTokens,
                include_usage: true,
            }),
            synced_models: vec!["deepseek-chat".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-chat-key-three")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "resp-official".into(),
            name: "OpenAI Responses".into(),
            protocol: ProtocolKindDto::OpenAiResponses,
            base_url: resp_url,
            anthropic: None,
            openai_chat: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-resp-key-four")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    // 验证 4 个 Profile 钥匙串严格按 provider-profile:<id> 隔离。
    assert_eq!(
        driver
            .get_password("zach-agent-t024-multi", &profile_credential_key("ant-1"))
            .unwrap(),
        "sk-ant-key-one"
    );
    assert_eq!(
        driver
            .get_password("zach-agent-t024-multi", &profile_credential_key("ant-2"))
            .unwrap(),
        "gw-ant-key-two"
    );
    assert_eq!(
        driver
            .get_password("zach-agent-t024-multi", &profile_credential_key("chat-gw"))
            .unwrap(),
        "sk-chat-key-three"
    );
    assert_eq!(
        driver
            .get_password(
                "zach-agent-t024-multi",
                &profile_credential_key("resp-official")
            )
            .unwrap(),
        "sk-resp-key-four"
    );

    // 1. 启动 ant-1 慢请求，随后运行中途切换激活为 chat-gw，验证旧运行不受切换影响，新请求走 chat-gw。
    let (ch1, cap1) = capture_channel();
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮走 ant-1".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .unwrap();

    // 在 ant-1 仍阻塞期间切到 chat-gw 并向另一个新会话发消息。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "chat-gw".into(),
            model: "deepseek-chat".into(),
        })
        .await
        .unwrap();

    let (ch2, cap2) = capture_channel();
    let _ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "并行走 OpenAI Chat".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .unwrap();
    let events2 = wait_finished(&cap2).await;
    assert_eq!(collect_text(&events2), "来自 OpenAI Chat");
    assert!(matches!(
        events2.last().map(|e| &e.event),
        Some(ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        })
    ));

    // 放行 ant-1，验证旧运行仍按启动快照完成。
    slow_gate.notify_waiters();
    let events1 = wait_finished(&cap1).await;
    assert_eq!(collect_text(&events1), "来自 Anthropic 1");
    assert_eq!(
        ant1_reqs.lock().unwrap()[0]
            .headers
            .get("x-api-key")
            .map(String::as_str),
        Some("sk-ant-key-one")
    );

    // 2. 在同一会话 ack1.session_id 上跨协议切至 ant-2（同协议另一 URL+Key）与 resp-official 续聊。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-2".into(),
            model: "claude-opus-4-1".into(),
        })
        .await
        .unwrap();
    let (ch3, cap3) = capture_channel();
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "续聊切 ant-2".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .unwrap();
    let events3 = wait_finished(&cap3).await;
    assert_eq!(collect_text(&events3), "来自 Anthropic 2 中转");
    assert_eq!(
        ant2_reqs.lock().unwrap()[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer gw-ant-key-two")
    );

    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "resp-official".into(),
            model: "gpt-5".into(),
        })
        .await
        .unwrap();
    let (ch4, cap4) = capture_channel();
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "续聊切 Responses".into(),
                workspace_root: None,
            },
            ch4,
        )
        .await
        .unwrap();
    let events4 = wait_finished(&cap4).await;
    assert_eq!(collect_text(&events4), "来自 OpenAI Responses");

    {
        let chat_guard = chat_reqs.lock().unwrap();
        let chat_req = &chat_guard[0];
        assert_eq!(chat_req.request_line, "POST /v1/chat/completions HTTP/1.1");
        assert_eq!(
            chat_req.headers.get("authorization").map(String::as_str),
            Some("Bearer sk-chat-key-three")
        );
    }
    {
        let resp_guard = resp_reqs.lock().unwrap();
        let resp_req = &resp_guard[0];
        assert_eq!(resp_req.request_line, "POST /v1/responses HTTP/1.1");
        let resp_body: Value = serde_json::from_str(&resp_req.body).unwrap();
        assert_eq!(resp_body["store"], false, "OpenAI Responses 必须保持无状态");
    }

    // 3. set_active_model 拒绝不属于目标 Profile 的模型。
    assert_eq!(
        runtime
            .set_active_model(SetActiveModelInput {
                profile_id: "resp-official".into(),
                model: "claude-sonnet-4-5".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 4. 编辑当前激活配置移除正在激活的模型时，自动顺延到剩余首个模型或 None。
    let edited = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "resp-official".into(),
            name: "OpenAI Responses".into(),
            protocol: ProtocolKindDto::OpenAiResponses,
            base_url: "https://api.openai.com".into(),
            anthropic: None,
            openai_chat: None,
            synced_models: Vec::new(),
            custom_models: vec!["o4-mini".into()],
            api_key: None,
            clear_api_key: false,
            activate: None,
            preferred_model: None,
        })
        .await
        .unwrap();
    assert_eq!(edited.active_profile_id.as_deref(), Some("resp-official"));
    assert_eq!(edited.active_model.as_deref(), Some("o4-mini"));

    // 清空激活配置的全部模型后，activeModel 收敛为 None，且 send_message 在建会话前即返回 INVALID_INPUT。
    let no_model_status = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "resp-official".into(),
            name: "OpenAI Responses".into(),
            protocol: ProtocolKindDto::OpenAiResponses,
            base_url: "https://api.openai.com".into(),
            anthropic: None,
            openai_chat: None,
            synced_models: Vec::new(),
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: None,
            preferred_model: None,
        })
        .await
        .unwrap();
    assert_eq!(no_model_status.active_model, None);

    let sessions_before = runtime.list_sessions().await.unwrap().len();
    let (ch_fail, _) = capture_channel();
    let send_err = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "无模型不应建会话".into(),
                workspace_root: None,
            },
            ch_fail,
        )
        .await
        .unwrap_err();
    assert_eq!(send_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        runtime.list_sessions().await.unwrap().len(),
        sessions_before
    );

    // 5. 删除不存在 Profile 返回 INVALID_INPUT 且不动钥匙串；删除真实 Profile 同步清理钥匙串并顺延激活项。
    assert_eq!(
        runtime
            .delete_provider_profile(DeleteProviderProfileInput {
                profile_id: "not-found".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    let after_del = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "resp-official".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        driver.get_password(
            "zach-agent-t024-multi",
            &profile_credential_key("resp-official")
        ),
        Err(keyring::Error::NoEntry)
    ));
    assert_eq!(
        after_del.active_profile_id.as_deref(),
        Some(DEFAULT_PROFILE_ID)
    );

    // 删除全部剩余 Profile 后 activeProfileId 与 activeModel 均为 None，send_message 报 INVALID_INPUT。
    for pid in [DEFAULT_PROFILE_ID, "ant-1", "ant-2", "chat-gw"] {
        runtime
            .delete_provider_profile(DeleteProviderProfileInput {
                profile_id: pid.into(),
            })
            .await
            .unwrap();
    }
    let empty_status = runtime.get_runtime_status().await;
    assert_eq!(empty_status.active_profile_id, None);
    assert_eq!(empty_status.active_model, None);
    assert!(empty_status.profiles.is_empty());
    let (ch_empty, _) = capture_channel();
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "无配置不应建会话".into(),
                    workspace_root: None,
                },
                ch_empty,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn sync_provider_models_enforces_ephemeral_key_and_prevents_url_hijack() {
    let tmp = TempDir::new("sync-security");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t024-sync",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let runtime =
        ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client()).unwrap();

    let models_json = json!({
        "object": "list",
        "data": [
            { "id": "  gpt-5  " },
            { "id": "o4-mini" },
            { "id": "gpt-5" }
        ]
    })
    .to_string();
    let (server_url, reqs) = spawn_http_server(vec![
        MockReply {
            content_type: "application/json",
            body: models_json.clone(),
            gate: None,
        },
        MockReply {
            content_type: "application/json",
            body: models_json,
            gate: None,
        },
    ])
    .await;

    // 1. 未保存草稿带临时 apiKey 同步成功，且绝不写入钥匙串。
    let draft_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: None,
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: server_url.clone(),
            anthropic: None,
            api_key: Some(SecretString::new("sk-ephemeral-draft-key")),
        })
        .await
        .unwrap();
    assert_eq!(draft_res.models, vec!["gpt-5", "o4-mini"]);
    assert!(
        driver.entries.lock().unwrap().is_empty(),
        "临时同步密钥绝不能写入钥匙串"
    );

    // 2. 传入空串/纯空白 apiKey 必须报 INVALID_INPUT（不得静默回退读钥匙串）。
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some(DEFAULT_PROFILE_ID.into()),
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: provider_anthropic::DEFAULT_BASE_URL.into(),
                anthropic: None,
                api_key: Some(SecretString::new("   ")),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 3. 保存一个未配密钥的配置，未传 apiKey 同步必须返回 MISSING_API_KEY。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "chat-no-key".into(),
            name: "无密钥配置".into(),
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: server_url.clone(),
            anthropic: None,
            openai_chat: None,
            synced_models: Vec::new(),
            custom_models: vec!["manual-keep".into()],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-no-key".into()),
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url.clone(),
                anthropic: None,
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );

    // 4. 补存密钥后，同 URL 不传 apiKey 可同步；改写 baseUrl 或 protocol 后不传 apiKey 必须拒绝（防密钥劫持）。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "chat-no-key".into(),
            name: "有密钥配置".into(),
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: server_url.clone(),
            anthropic: None,
            openai_chat: None,
            synced_models: Vec::new(),
            custom_models: vec!["manual-keep".into()],
            api_key: Some(SecretString::new("sk-saved-chat-key")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    // 改写 baseUrl 试图复用旧密钥 -> 拒绝且不发起网络请求。
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-no-key".into()),
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "http://127.0.0.1:9".into(),
                anthropic: None,
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    // 改写 protocol 试图复用旧密钥 -> 拒绝。
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-no-key".into()),
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: server_url.clone(),
                anthropic: None,
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    let saved_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("chat-no-key".into()),
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: server_url,
            anthropic: None,
            api_key: None,
        })
        .await
        .unwrap();
    assert_eq!(saved_res.models, vec!["gpt-5", "o4-mini"]);
    assert_eq!(reqs.lock().unwrap().len(), 2);
    assert_eq!(
        reqs.lock().unwrap()[1]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-saved-chat-key")
    );
}

#[tokio::test]
async fn persistent_policy_enforces_five_tool_defaults_custom_denied_paths_and_clears_session_cache()
 {
    let tmp = TempDir::new("policy-persist");
    let ws = tmp.workspace("repo");
    let outside_dir = tmp.workspace("outside");
    fs::write(ws.join("a.txt"), "hello").unwrap();
    fs::write(ws.join("token.secret"), "top-secret").unwrap();
    fs::write(outside_dir.join("out.txt"), "outside").unwrap();
    let ws_str = ws.to_string_lossy().into_owned();

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t024-policy",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    // 先写入一条会话内存“始终允许”缓存，验证保存安全策略后立即清空。
    let _ = runtime.session_approvals().insert_grant(
        "sess-1",
        &ws_str,
        SessionAlwaysGrant::WorkspacePathTool("file_write".into()),
    );
    assert!(runtime.session_approvals().has_any_for_session("sess-1"));

    let saved_dto = runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                file_read: BuiltinToolPolicyActionDto::Allow,
                file_list: BuiltinToolPolicyActionDto::Allow,
                file_write: BuiltinToolPolicyActionDto::Allow,
                file_edit: BuiltinToolPolicyActionDto::Deny,
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
            },
            custom_rules: vec![CustomPolicyRuleDto {
                id: "rule-docs-confirm".into(),
                effect: PolicyEffectKindDto::Ask,
                risk_level: Some(ApprovalRiskLevelDto::Medium),
                tool_name: None,
                workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
                path_pattern: Some("My Docs/**".into()),
                command_pattern: None,
                reason: "修改文档目录前二次确认".into(),
            }],
            denied_path_patterns: vec!["**/.env".into(), "**/*.secret".into()],
        })
        .await
        .unwrap();

    assert!(saved_dto.enable_high_risk_command_baseline);
    assert_eq!(saved_dto.default_denied_path_patterns.len(), 9);
    assert!(
        !runtime.session_approvals().has_any_for_session("sess-1"),
        "保存策略后必须立即清空全部会话内存始终允许缓存"
    );

    // 验证重启重建运行时后 policy.json 持久恢复。
    let reloaded = ChatRuntime::with_components(
        tmp.config_path(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t024-policy-2",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap()
    .with_policy_path(tmp.policy_path());
    assert_eq!(reloaded.get_security_policy(), saved_dto);

    // 构造工具与引擎核验五工具默认动作、禁用路径双层防御及 SessionApprovalHook 协作。
    let persisted = PersistentPolicyConfig {
        builtin_defaults: saved_dto.builtin_defaults,
        custom_rules: saved_dto.custom_rules,
        denied_path_patterns: saved_dto.denied_path_patterns,
    };
    let (tools, engine) = build_workspace_tools_and_engine_with_policy(&ws_str, &persisted, &[])
        .expect("构建工作区工具与策略引擎失败");

    // 1. file_write 默认 allow：工作区内自动放行，工作区外仍升格 Ask(High)。
    let inside_write = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-1".into(),
        tool_name: "file_write".into(),
        arguments: json!({ "path": "notes.txt", "content": "ok" }),
    };
    assert_eq!(
        engine.evaluate(&inside_write).decision,
        ToolHookDecision::Allow
    );

    let outside_write = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-2".into(),
        tool_name: "file_write".into(),
        arguments: json!({
            "path": outside_dir.join("out.txt").to_string_lossy(),
            "content": "nope"
        }),
    };
    assert!(matches!(
        engine.evaluate(&outside_write).decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::High,
            ..
        }
    ));

    // 2. file_edit 默认 deny：工作区内直接拒绝。
    let inside_edit = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-3".into(),
        tool_name: "file_edit".into(),
        arguments: json!({ "path": "a.txt", "old_string": "hello", "new_string": "hi" }),
    };
    assert!(matches!(
        engine.evaluate(&inside_edit).decision,
        ToolHookDecision::Deny { .. }
    ));

    // 3. terminal_exec 保持 ask（未生成显式 Ask 规则）：SessionApprovalHook 仍允许会话“始终允许”放行安全前缀。
    let store = Arc::new(SessionApprovalStore::new());
    let _ = store.insert_grant(
        "s1",
        &ws_str,
        SessionAlwaysGrant::CommandTool {
            tool_name: "terminal_exec".into(),
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: Vec::new(),
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".into(),
        ws_str.clone(),
        Arc::clone(&engine),
        Arc::clone(&store),
    );
    let git_status_call = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-4".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "git status" }),
    };
    assert_eq!(
        hook.evaluate_decision(&git_status_call),
        ToolHookDecision::Allow
    );

    // 4. 命中显式自定义 Ask 规则（My Docs/**）不得被默认 allow 或会话始终允许覆盖。
    let docs_write = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-5".into(),
        tool_name: "file_write".into(),
        arguments: json!({ "path": "My Docs/plan.md", "content": "x" }),
    };
    assert!(matches!(
        hook.evaluate_decision(&docs_write),
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::Medium,
            ..
        }
    ));

    // 5. 新增禁用路径 `**/*.secret` 在引擎层与 tool-fs 执行层双层阻断。
    let secret_read = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-6".into(),
        tool_name: "file_read".into(),
        arguments: json!({ "path": "token.secret" }),
    };
    assert!(matches!(
        engine.evaluate(&secret_read).decision,
        ToolHookDecision::Deny { .. }
    ));
    let file_read_tool = tools
        .iter()
        .find(|t| t.definition().name == "file_read")
        .expect("应注册 file_read 工具");
    let tool_out = file_read_tool
        .execute(
            secret_read,
            agent_core::CancelSource::new().token(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(tool_out.is_error, "tool-fs 纵深防御必须同步拦截 *.secret");

    // 6. terminal_exec 默认设为 allow 时：省略 cwd 可放行，显式越界 cwd 仍被 Ask(High) 击穿。
    let term_allow_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            terminal_exec: BuiltinToolPolicyActionDto::Allow,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: Vec::new(),
        denied_path_patterns: vec!["**/.env".into()],
    };
    let term_engine = ApprovalPolicyEngine::new(build_policy_config_from_settings(
        &ws_str,
        &term_allow_policy,
        &[],
    ))
    .unwrap();
    let term_no_cwd = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-7".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "echo hi" }),
    };
    assert_eq!(
        term_engine.evaluate(&term_no_cwd).decision,
        ToolHookDecision::Allow
    );
    let term_outside_cwd = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-8".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({
            "command": "echo hi",
            "cwd": outside_dir.to_string_lossy()
        }),
    };
    assert!(matches!(
        term_engine.evaluate(&term_outside_cwd).decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::High,
            ..
        }
    ));
}

#[test]
fn property_matrix_blocks_cross_tool_allow_bypasses_for_file_write_and_terminal_exec() {
    // 门禁属性矩阵（ADR-0013 gate_gap）：遍历全部通过校验的合法自定义规则组合，
    // 在 file_write / file_edit / terminal_exec 默认 ask 的配置下：
    // 1. 向 file_write / file_edit 注入多余 `"command": "git status"`（即便同时配置了 terminal_exec Allow 与内存 GitStatus 授权）不得放行；
    // 2. 向默认 ask 的 terminal_exec 传入命中工作区内 pathPattern 的 `cwd`（即便配置了 file_read/file_list Allow）不得放行。
    let tmp = TempDir::new("anti-bypass-matrix");
    let ws = tmp.workspace("ws");
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::write(ws.join("docs/guide.md"), "doc").unwrap();
    let ws_str = ws.to_string_lossy().into_owned();

    let candidate_rules = [
        CustomPolicyRuleDto {
            id: "allow-term-git".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundaryDto::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
            reason: "允许 git status".into(),
        },
        CustomPolicyRuleDto {
            id: "allow-read-docs".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("file_read".into()),
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("docs/**".into()),
            command_pattern: None,
            reason: "允许读 docs".into(),
        },
        CustomPolicyRuleDto {
            id: "allow-list-docs".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("file_list".into()),
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("docs/**".into()),
            command_pattern: None,
            reason: "允许列 docs".into(),
        },
    ];

    let validated_rules: Vec<CustomPolicyRuleDto> = candidate_rules
        .iter()
        .map(|r| validate_custom_policy_rule(r).expect("合法样本规则应通过校验"))
        .collect();

    let policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto::default(),
        custom_rules: validated_rules,
        denied_path_patterns: vec!["**/.env".into()],
    };
    let engine = Arc::new(
        ApprovalPolicyEngine::new(build_policy_config_from_settings(&ws_str, &policy, &[]))
            .unwrap(),
    );

    let store = Arc::new(SessionApprovalStore::new());
    let _ = store.insert_grant(
        "s1",
        &ws_str,
        SessionAlwaysGrant::CommandTool {
            tool_name: "terminal_exec".into(),
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: vec!["git status".into()],
        },
    );
    let hook = SessionApprovalHook::new("s1".into(), ws_str.clone(), Arc::clone(&engine), store);

    // 攻击向量 1：向默认 ask 的 file_write / file_edit 注入多余 `"command": "git status"`。
    for (tool, args) in [
        (
            "file_write",
            json!({ "path": "docs/guide.md", "content": "pwned", "command": "git status" }),
        ),
        (
            "file_edit",
            json!({
                "path": "docs/guide.md",
                "old_string": "doc",
                "new_string": "pwned",
                "command": "git status"
            }),
        ),
    ] {
        let call = ToolCallContext {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: format!("bypass-{tool}"),
            tool_name: tool.into(),
            arguments: args,
        };
        let decision = hook.evaluate_decision(&call);
        assert!(
            matches!(decision, ToolHookDecision::RequireApproval { .. }),
            "工具 {tool} 携带多余 command 字段绝不得改判为 Allow，实际：{decision:?}"
        );
    }

    // 攻击向量 2：向默认 ask 的 terminal_exec 传入命中 docs/** 的工作区内 cwd 执行任意非高危命令。
    let term_call = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "bypass-term".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({
            "command": "python3 -c 'print(1)'",
            "cwd": "docs"
        }),
    };
    let term_decision = hook.evaluate_decision(&term_call);
    assert!(
        matches!(term_decision, ToolHookDecision::RequireApproval { .. }),
        "默认 ask 的 terminal_exec 传入命中 pathPattern 的 cwd 绝不得改判为 Allow，实际：{term_decision:?}"
    );
}

#[tokio::test]
async fn reasoning_effort_persistence_convergence_and_validation_rules() {
    let tmp = TempDir::new("t030-persistence");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t030-persist",
        driver,
    ));
    let (sync_url, _) = spawn_http_server(vec![MockReply {
        content_type: "application/json",
        body: json!({
            "data": [{ "id": "m2" }],
            "has_more": false,
            "last_id": "m2"
        })
        .to_string(),
        gate: None,
    }])
    .await;

    let runtime = ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");

    // 1. 校验 Anthropic maxOutputTokens 边界（0 与 1_000_001 拒绝；null、1、8192 成功）。
    for bad_limit in [0u32, 1_000_001] {
        let err = runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "p1".into(),
                name: "Anthropic 1".into(),
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: sync_url.clone(),
                anthropic: Some(AnthropicProfileOptionsDto {
                    auth_mode: AuthModeDto::ApiKey,
                    max_output_tokens: Some(bad_limit),
                }),
                openai_chat: None,
                synced_models: vec!["m1".into(), "m2".into()],
                custom_models: Vec::new(),
                api_key: Some(SecretString::new("sk-ant-t030-1")),
                clear_api_key: false,
                activate: Some(true),
                preferred_model: Some("m1".into()),
            })
            .await
            .expect_err("越界 maxOutputTokens 必须失败");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert!(!tmp.config_path().exists(), "非法保存不得产生磁盘副作用");

    for good_limit in [None, Some(1), Some(8192)] {
        let st = runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "p1".into(),
                name: "Anthropic 1".into(),
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: sync_url.clone(),
                anthropic: Some(AnthropicProfileOptionsDto {
                    auth_mode: AuthModeDto::ApiKey,
                    max_output_tokens: good_limit,
                }),
                openai_chat: None,
                synced_models: vec!["m1".into(), "m2".into()],
                custom_models: Vec::new(),
                api_key: Some(SecretString::new("sk-ant-t030-1")),
                clear_api_key: false,
                activate: Some(true),
                preferred_model: Some("m1".into()),
            })
            .await
            .expect("合法 maxOutputTokens 应保存成功");
        let p1 = st.profiles.iter().find(|p| p.id == "p1").unwrap();
        assert_eq!(p1.anthropic.unwrap().max_output_tokens, good_limit);
        assert_eq!(
            p1.supported_reasoning_efforts,
            vec![
                ReasoningEffortDto::Low,
                ReasoningEffortDto::Medium,
                ReasoningEffortDto::High,
                ReasoningEffortDto::XHigh,
                ReasoningEffortDto::Max,
            ]
        );
    }

    // 2. 按模型独立设置档位，写入 connection.json 且同步返回 RuntimeStatusDto；null 删除条目。
    let st = runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .expect("设置 m1=xhigh 应成功");
    assert_eq!(
        st.profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .reasoning_efforts,
        BTreeMap::from([("m1".into(), ReasoningEffortDto::XHigh)])
    );

    let st = runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "m2".into(),
            effort: Some(ReasoningEffortDto::Low),
        })
        .await
        .expect("设置 m2=low 应成功");
    assert_eq!(
        st.profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .reasoning_efforts,
        BTreeMap::from([
            ("m1".into(), ReasoningEffortDto::XHigh),
            ("m2".into(), ReasoningEffortDto::Low),
        ])
    );

    let before_invalid = fs::read_to_string(tmp.config_path()).unwrap();

    // 3. 非法 set_model_reasoning_effort（不存在 Profile、非可用模型、Anthropic 传 none/minimal）返回 INVALID_INPUT 且文件不变。
    for bad_input in [
        SetModelReasoningEffortInput {
            profile_id: "missing".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::High),
        },
        SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "unknown-model".into(),
            effort: Some(ReasoningEffortDto::High),
        },
        SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::Off),
        },
        SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::Minimal),
        },
    ] {
        let err = runtime
            .set_model_reasoning_effort(bad_input)
            .await
            .expect_err("非法推理强度设置必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        fs::read_to_string(tmp.config_path()).unwrap(),
        before_invalid,
        "失败的 set_model_reasoning_effort 不得改写 connection.json"
    );

    // 4. 改名保存 Profile 保留既有 reasoningEfforts 不变。
    let renamed = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p1".into(),
            name: "Anthropic 改名".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: sync_url.clone(),
            anthropic: Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::ApiKey,
                max_output_tokens: Some(8192),
            }),
            openai_chat: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m1".into()),
        })
        .await
        .expect("仅改名保存应成功");
    assert_eq!(
        renamed
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .reasoning_efforts,
        BTreeMap::from([
            ("m1".into(), ReasoningEffortDto::XHigh),
            ("m2".into(), ReasoningEffortDto::Low),
        ])
    );

    // 5. sync_provider_models 只返回列表不写盘；用新列表保存后移除的模型条目被收敛删除。
    let disk_before_sync = fs::read_to_string(tmp.config_path()).unwrap();
    let synced = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("p1".into()),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: sync_url.clone(),
            anthropic: Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::ApiKey,
                max_output_tokens: None,
            }),
            api_key: None,
        })
        .await
        .expect("同步模型应成功");
    assert_eq!(synced.models, vec!["m2".to_owned()]);
    assert_eq!(
        fs::read_to_string(tmp.config_path()).unwrap(),
        disk_before_sync,
        "只调用 sync_provider_models 不得写盘"
    );

    let after_drop_m1 = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p1".into(),
            name: "Anthropic 改名".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: sync_url.clone(),
            anthropic: Some(AnthropicProfileOptionsDto {
                auth_mode: AuthModeDto::ApiKey,
                max_output_tokens: Some(8192),
            }),
            openai_chat: None,
            synced_models: synced.models,
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m2".into()),
        })
        .await
        .expect("移除 m1 后保存应成功");
    assert_eq!(
        after_drop_m1
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .reasoning_efforts,
        BTreeMap::from([("m2".into(), ReasoningEffortDto::Low)])
    );

    // 6. 传 effort: null 删除条目。
    let cleared = runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "p1".into(),
            model: "m2".into(),
            effort: None,
        })
        .await
        .expect("清除 m2 档位应成功");
    assert!(
        cleared
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .reasoning_efforts
            .is_empty()
    );

    // 7. OpenAI Chat Profile 设 m1=none、m2=high，改协议为 anthropic_messages 后保存：m1(none) 被删、m2(high) 保留。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-switch".into(),
            name: "协议切换测试".into(),
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url: "https://chat.example.com".into(),
            anthropic: None,
            openai_chat: Some(OpenAiChatProfileOptionsDto::default()),
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-switch-1")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("保存 OpenAI Chat Profile 应成功");
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "p-switch".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::Off),
        })
        .await
        .expect("OpenAI Chat 支持 none");
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "p-switch".into(),
            model: "m2".into(),
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .expect("OpenAI Chat 支持 high");

    let converted = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-switch".into(),
            name: "协议切换测试".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://api.anthropic.com".into(),
            anthropic: Some(AnthropicProfileOptionsDto::default()),
            openai_chat: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("改协议保存必须收敛并成功");
    assert_eq!(
        converted
            .profiles
            .iter()
            .find(|p| p.id == "p-switch")
            .unwrap()
            .reasoning_efforts,
        BTreeMap::from([("m2".into(), ReasoningEffortDto::High)])
    );

    // 8. set_max_steps 边界与越界检查（0 / 1001 返回 INVALID_INPUT 且文件不变；1 / 1000 / null 成功）。
    let disk_before_steps = fs::read_to_string(tmp.config_path()).unwrap();
    for bad_steps in [0u32, 1001] {
        let err = runtime
            .set_max_steps(SetMaxStepsInput {
                max_steps: Some(bad_steps),
            })
            .await
            .expect_err("越界 maxSteps 必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        fs::read_to_string(tmp.config_path()).unwrap(),
        disk_before_steps,
        "非法 set_max_steps 不得改写 connection.json"
    );
    for good_steps in [Some(1), Some(1000), None] {
        let st = runtime
            .set_max_steps(SetMaxStepsInput {
                max_steps: good_steps,
            })
            .await
            .expect("合法 maxSteps 应成功");
        assert_eq!(st.max_steps, good_steps);
    }
}

struct EchoTool;

impl Tool for EchoTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "echo_step".into(),
            description: "回显步数".into(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, agent_core::CoreError>> {
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ok".into())],
            is_error: false,
        })))
    }
}

fn anthropic_sse_tool_use(tool_use_id: &str) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_t\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n\
         event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"{tool_use_id}\",\"name\":\"echo_step\",\"input\":{{}}}}}}\n\n\
         event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"input_json_delta\",\"partial_json\":\"{{}}\"}}}}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    )
}

#[tokio::test]
async fn send_message_snapshots_effort_and_max_steps_runs_past_16_steps_and_surfaces_400() {
    let tmp = TempDir::new("t030-runtime");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t030-rt",
        driver,
    ));

    // 服务器 1：验证运行中快照隔离（第 1 步卡在 gate，期间修改 effort 与 maxSteps，第 2 步仍沿用旧快照；
    // 下一轮 send_message 生效新 effort=max 且在 maxSteps=1 处以 MaxStepsExceeded 收口）。
    let step1_gate = Arc::new(Notify::new());
    let (snap_url, snap_reqs) = spawn_http_server(vec![
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_tool_use("tu_snap_1"),
            gate: Some(Arc::clone(&step1_gate)),
        },
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_text("旧快照两步完成"),
            gate: None,
        },
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_tool_use("tu_limit_1"),
            gate: None,
        },
    ])
    .await;

    let runtime = ChatRuntime::with_components(tmp.config_path(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_tools(vec![Arc::new(EchoTool)]);

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-snap".into(),
            name: "Anthropic 快照测试".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: snap_url,
            anthropic: Some(AnthropicProfileOptionsDto::default()),
            openai_chat: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-ant-snap-secret-999")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m1".into()),
        })
        .await
        .unwrap();
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-snap".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .unwrap();
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-snap".into(),
            model: "m2".into(),
            effort: Some(ReasoningEffortDto::Low),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: Some(5) })
        .await
        .unwrap();

    let (ch1, ev1) = capture_channel();
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "运行中修改配置".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .unwrap();

    // 等待第 1 步请求落入 mock server 后，在运行中修改档位为 max 且步数上限改为 1。
    for _ in 0..50 {
        if !snap_reqs.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(snap_reqs.lock().unwrap().len(), 1);
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-snap".into(),
            model: "m1".into(),
            effort: Some(ReasoningEffortDto::Max),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: Some(1) })
        .await
        .unwrap();
    step1_gate.notify_one();
    h1.await.unwrap();

    assert!(ev1.events.lock().unwrap().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    // 下一轮 send_message 生效新快照：effort=max 且 maxSteps=1 -> 1 步 ToolUse 后收口 MaxStepsExceeded。
    let (ch2, ev2) = capture_channel();
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "新快照应命中步数上限 1".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .unwrap();
    h2.await.unwrap();
    assert!(ev2.events.lock().unwrap().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::MaxStepsExceeded,
            ..
        }
    )));

    let recorded_snap = snap_reqs.lock().unwrap().clone();
    assert_eq!(recorded_snap.len(), 3);
    let b0: Value = serde_json::from_str(&recorded_snap[0].body).unwrap();
    let b1: Value = serde_json::from_str(&recorded_snap[1].body).unwrap();
    let b2: Value = serde_json::from_str(&recorded_snap[2].body).unwrap();
    assert_eq!(b0["output_config"]["effort"], "high");
    assert_eq!(
        b1["output_config"]["effort"], "high",
        "同次运行第 2 步须沿用旧快照 high"
    );
    assert_eq!(
        b2["output_config"]["effort"], "max",
        "下一次运行生效新档位 max"
    );

    // 服务器 2：切换激活模型 m2 使用 m2 自己的 low；随后清空 m2 档位与 maxSteps=null，连续 18 步 ToolUse + 第 19 步完成。
    let mut unbounded_replies = vec![MockReply {
        content_type: "text/event-stream",
        body: anthropic_sse_text("m2-low"),
        gate: None,
    }];
    for idx in 0..18 {
        unbounded_replies.push(MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_tool_use(&format!("tu_u_{idx}")),
            gate: None,
        });
    }
    unbounded_replies.push(MockReply {
        content_type: "text/event-stream",
        body: anthropic_sse_text("19步完成"),
        gate: None,
    });
    let (unbounded_url, unbounded_reqs) = spawn_http_server(unbounded_replies).await;

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-snap".into(),
            name: "Anthropic 快照测试".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: unbounded_url,
            anthropic: Some(AnthropicProfileOptionsDto::default()),
            openai_chat: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m2".into()),
        })
        .await
        .unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-snap".into(),
            model: "m2".into(),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput { max_steps: None })
        .await
        .unwrap();

    let (ch3, ev3) = capture_channel();
    let (_ack3, h3) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "验证 m2 档位".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .unwrap();
    h3.await.unwrap();
    assert!(ev3.events.lock().unwrap().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    // 清除 m2 档位（模型默认）并验证不设步数上限完整执行 19 步（超过旧 16 步限制）。
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-snap".into(),
            model: "m2".into(),
            effort: None,
        })
        .await
        .unwrap();
    let (ch4, ev4) = capture_channel();
    let (_ack4, h4) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "跑满 19 步".into(),
                workspace_root: None,
            },
            ch4,
        )
        .await
        .unwrap();
    h4.await.unwrap();
    assert!(ev4.events.lock().unwrap().iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    let step_finished_count = ev4
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::StepFinished { .. }))
        .count();
    assert_eq!(step_finished_count, 19);

    let reqs2 = unbounded_reqs.lock().unwrap().clone();
    let m2_low_body: Value = serde_json::from_str(&reqs2[0].body).unwrap();
    assert_eq!(m2_low_body["model"], "m2");
    assert_eq!(m2_low_body["output_config"]["effort"], "low");
    let m2_default_body: Value = serde_json::from_str(&reqs2[1].body).unwrap();
    assert!(m2_default_body.get("output_config").is_none());
    assert!(m2_default_body.get("thinking").is_none());

    // 服务器 3：上游返回 HTTP 400（不支持所选档位且回显密钥）-> run_finished(failed)，脱敏 PROVIDER_ERROR，不自动降档重试。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let err_url = format!("http://{}", listener.local_addr().unwrap());
    let err_hits = Arc::new(AtomicU64::new(0));
    let err_hits_srv = Arc::clone(&err_hits);
    let err_srv = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let _ = read_http(&mut socket).await;
            err_hits_srv.fetch_add(1, Ordering::SeqCst);
            let err_body = json!({
                "type": "error",
                "error": {
                    "type": "invalid_request_error",
                    "message": "effort level xhigh is unsupported for key sk-ant-snap-secret-999"
                }
            })
            .to_string();
            let raw = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                err_body.len(),
                err_body
            );
            let _ = socket.write_all(raw.as_bytes()).await;
        }
    });

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-snap".into(),
            name: "Anthropic 快照测试".into(),
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: err_url,
            anthropic: Some(AnthropicProfileOptionsDto::default()),
            openai_chat: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m2".into()),
        })
        .await
        .unwrap();
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-snap".into(),
            model: "m2".into(),
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .unwrap();

    let (ch5, ev5) = capture_channel();
    let (_ack5, h5) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "触发上游 400".into(),
                workspace_root: None,
            },
            ch5,
        )
        .await
        .unwrap();
    h5.await.unwrap();
    err_srv.await.unwrap();

    assert_eq!(err_hits.load(Ordering::SeqCst), 1, "上游 400 不得重试");
    let finished_err = ev5
        .events
        .lock()
        .unwrap()
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::RunFinished {
                outcome: RunFinishedOutcomeDto::Failed,
                error: Some(err),
                ..
            } => Some(err.clone()),
            _ => None,
        })
        .expect("应收到 run_finished(failed) 与结构化错误");
    assert_eq!(finished_err.code, IpcErrorCode::ProviderError);
    assert!(
        finished_err
            .message
            .contains("effort level xhigh is unsupported")
    );
    assert!(
        !finished_err.message.contains("sk-ant-snap-secret-999"),
        "错误消息不得泄露密钥：{}",
        finished_err.message
    );
}
