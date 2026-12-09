//! T-024（ADR-0013）集成测试：
//! 1. 多 Profile 同协议与三协议路由、跨协议续聊、运行中切换快照隔离、激活态收敛与空激活态前置拒登；
//! 2. `sync_provider_models` 临时密钥即用即丢、跨变更 URL 拒复用已存密钥、空密钥/缺密钥错误码与 `customModels` 保留；
//! 3. `policy.json` 持久化五工具默认动作、自定义规则、禁用路径双层拦截、保存清会话内存缓存与防跨工具 `Allow` 绕过属性矩阵。

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, Context, ContextInput, CoreError, CredentialStore, PreparedContext,
    RiskLevel, SecretString, Tool, ToolCallContext, ToolDefinition, ToolHookDecision, ToolOutput,
    ToolResultContent,
};
use approval_policy::ApprovalPolicyEngine;
use context_budget::ContextBudgetPlugin;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zach_agent_lib::{
    ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto,
    ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, CustomPolicyRuleDto,
    DeleteProviderProfileInput, IpcErrorCode, KeychainCredentialStore, KeychainDriver,
    MAX_RECENT_MODELS, ModelRefDto, PersistentPolicyConfig, PolicyEffectKindDto, ProtocolKindDto,
    ProviderPresetIdDto, ReasoningEffortDto, RefreshProviderModelsInput, RunFinishedOutcomeDto,
    SafeCommandPrefix, SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput,
    SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore, SetActiveModelInput,
    SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput, SetTerminalShellInput,
    SyncProviderModelsInput, TerminalShellKindDto, TerminalShellPreferenceDto,
    TerminalShellSyntaxDto, TestProviderModelInput, WorkspaceBoundaryDto,
    build_policy_config_from_settings, build_workspace_tools_and_engine_with_policy,
    load_provider_store_or_default, profile_credential_key, validate_custom_policy_rule,
};

use super::common::{
    FaultDriver, MOCK_WIN_GIT_BIN_BASH, MOCK_WIN_PS51, MOCK_WIN_PWSH, MemoryDriver, MockShellProbe,
    TempDir, no_proxy_client,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("t024", tag, Some("cfg"))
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
    let tmp = temp_dir("three-protocols");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t024-multi",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).unwrap();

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

    // 同一协议建两个独立 URL+Key 的 Anthropic 自定义配置，外加 OpenAI Chat 与 OpenAI Responses。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-1".into(),
            name: "Anthropic 官方".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant1_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant2_url,
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: chat_url,
                auth_mode: None,
                include_usage: Some(true),
            }),
            max_output_tokens: None,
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: resp_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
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
        let chat_body: Value = serde_json::from_str(&chat_req.body).unwrap();
        assert!(
            chat_body.get("max_tokens").is_none()
                && chat_body.get("max_completion_tokens").is_none(),
            "OpenAI Chat 请求体不得含输出上限字段：{chat_body}"
        );
        assert_eq!(
            chat_body["stream_options"],
            json!({ "include_usage": true })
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

    // 4. 编辑当前激活配置移除正在激活的模型时，自动顺延到剩余首个模型或 None（保持同源 baseUrl 保留原密钥）。
    let edited = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "resp-official".into(),
            name: "OpenAI Responses".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: resp_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: resp_url,
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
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
    assert_eq!(after_del.active_profile_id.as_deref(), Some("ant-1"));

    // 删除全部剩余 Profile 后 activeProfileId 与 activeModel 均为 None，send_message 报 INVALID_INPUT。
    for pid in ["ant-1", "ant-2", "chat-gw"] {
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
    let tmp = temp_dir("sync-security");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t024-sync",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).unwrap();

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

    // 1. 未保存草稿带临时 apiKey 同步成功，且绝不写入钥匙串或磁盘。
    let draft_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some(SecretString::new("sk-ephemeral-draft-key")),
        })
        .await
        .unwrap();
    assert_eq!(draft_res.models, vec!["gpt-5", "o4-mini"]);
    assert!(
        driver.entries.lock().unwrap().is_empty(),
        "临时同步密钥绝不能写入钥匙串"
    );
    assert!(
        !tmp.providers_path().exists(),
        "临时同步绝不能写入 providers.json"
    );

    // 2. 传入空串/纯空白 apiKey 必须报 INVALID_INPUT（不得静默回退读钥匙串）。
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("anthropic".into()),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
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
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: server_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );

    // 4. 补存密钥后，同四元组不传 apiKey 可同步；改写 baseUrl 或 protocol 后不传 apiKey 必须拒绝（防密钥劫持）。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "chat-no-key".into(),
            name: "有密钥配置".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["manual-keep".into()],
            api_key: Some(SecretString::new("sk-saved-chat-key")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    // 改写 baseUrl 试图复用旧密钥 -> 拒绝且不读钥匙串、不发起网络请求。
    let gets_before_hijack = driver.get_calls.load(Ordering::SeqCst);
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("chat-no-key".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "http://127.0.0.1:9".into(),
                    auth_mode: None,
                    include_usage: None,
                }),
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
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiResponses,
                    base_url: server_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        driver.get_calls.load(Ordering::SeqCst),
        gets_before_hijack,
        "四元组不一致被拒时不得读取钥匙串"
    );

    let saved_res = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("chat-no-key".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: server_url,
                auth_mode: None,
                include_usage: None,
            }),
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
    let tmp = temp_dir("policy-persist");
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
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    // 默认未保存 policy.json 时 5 项内置工具均默认 allow。
    assert_eq!(
        runtime.get_security_policy().builtin_defaults,
        BuiltinToolDefaultsDto {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Allow,
            file_edit: BuiltinToolPolicyActionDto::Allow,
            terminal_exec: BuiltinToolPolicyActionDto::Allow,
        }
    );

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
        tmp.config_dir(),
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
    let shell = crate::common::test_shell();
    let (tools, engine) =
        build_workspace_tools_and_engine_with_policy(&ws_str, &persisted, &[], Some(&shell))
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
            shell: crate::common::test_shell().kind,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: Vec::new(),
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".into(),
        ws_str.clone(),
        Arc::clone(&engine),
        Arc::clone(&store),
        Some(crate::common::test_shell().kind),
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
    let tmp = temp_dir("anti-bypass-matrix");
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
        builtin_defaults: BuiltinToolDefaultsDto {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Ask,
            file_edit: BuiltinToolPolicyActionDto::Ask,
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
        },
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
            shell: crate::common::test_shell().kind,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: vec!["git status".into()],
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".into(),
        ws_str.clone(),
        Arc::clone(&engine),
        store,
        Some(crate::common::test_shell().kind),
    );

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
    let tmp = temp_dir("t030-persistence");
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

    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");

    // 1. 校验 Anthropic maxOutputTokens 边界（0 与 1_000_001 拒绝；null、1、8192 成功）。
    for bad_limit in [0u32, 1_000_001] {
        let err = runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "p1".into(),
                name: "Anthropic 1".into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: sync_url.clone(),
                    auth_mode: Some(AuthModeDto::ApiKey),
                    include_usage: None,
                }),
                max_output_tokens: Some(bad_limit),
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
    assert!(!tmp.providers_path().exists(), "非法保存不得产生磁盘副作用");

    for good_limit in [None, Some(1), Some(8192)] {
        let st = runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "p1".into(),
                name: "Anthropic 1".into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: sync_url.clone(),
                    auth_mode: Some(AuthModeDto::ApiKey),
                    include_usage: None,
                }),
                max_output_tokens: good_limit,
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
        assert_eq!(p1.max_output_tokens, good_limit);
        assert_eq!(
            st.supported_reasoning_efforts,
            vec![
                ReasoningEffortDto::Low,
                ReasoningEffortDto::Medium,
                ReasoningEffortDto::High,
                ReasoningEffortDto::XHigh,
                ReasoningEffortDto::Max,
            ]
        );
    }

    // 2. 全局思考推理强度只写入 settings.json（不碰 providers.json），null 关闭思考开关。
    let providers_before_effort = fs::read_to_string(tmp.providers_path()).unwrap();
    assert!(
        !tmp.settings_path().exists(),
        "未设置全局推理强度或步数前不得创建 settings.json"
    );
    let st = runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .expect("设置全局 xhigh 应成功");
    assert_eq!(st.reasoning_effort, Some(ReasoningEffortDto::XHigh));
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before_effort,
        "set_reasoning_effort 不得改写 providers.json"
    );

    let settings_before_invalid = fs::read_to_string(tmp.settings_path()).unwrap();

    // 3. 非跨协议通用档位（none / minimal）必须返回 INVALID_INPUT 且 settings.json 不变。
    for bad_effort in [ReasoningEffortDto::Off, ReasoningEffortDto::Minimal] {
        let err = runtime
            .set_reasoning_effort(SetReasoningEffortInput {
                effort: Some(bad_effort),
            })
            .await
            .expect_err("非通用推理强度设置必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_before_invalid,
        "失败的 set_reasoning_effort 不得改写 settings.json"
    );

    // 4. 改名、同步模型或切换跨协议配置均不重置全局思考档位。
    let renamed = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p1".into(),
            name: "Anthropic 改名".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: sync_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: Some(8192),
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m1".into()),
        })
        .await
        .expect("仅改名保存应成功");
    assert_eq!(renamed.reasoning_effort, Some(ReasoningEffortDto::XHigh));

    // 5. sync_provider_models 只返回列表不写盘。
    let disk_before_sync = fs::read_to_string(tmp.providers_path()).unwrap();
    let synced = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("p1".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: sync_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .expect("同步模型应成功");
    assert_eq!(synced.models, vec!["m2".to_owned()]);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before_sync,
        "只调用 sync_provider_models 不得写盘"
    );

    // 6. 新增 OpenAI Chat 配置并切换协议后全局思考档位依然保持。
    let switched = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-switch".into(),
            name: "协议切换测试".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://chat.example.com".into(),
                auth_mode: None,
                include_usage: Some(true),
            }),
            max_output_tokens: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-switch-1")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m1".into()),
        })
        .await
        .expect("保存 OpenAI Chat Profile 应成功");
    assert_eq!(switched.reasoning_effort, Some(ReasoningEffortDto::XHigh));

    // 7. 传 effort: null 关闭全局思考开关。
    let cleared = runtime
        .set_reasoning_effort(SetReasoningEffortInput { effort: None })
        .await
        .expect("关闭全局思考应成功");
    assert_eq!(cleared.reasoning_effort, None);

    // 8. set_max_steps 边界与越界检查（0 / 1001 返回 INVALID_INPUT 且两份文件均不变；1 / 1000 / null 只写 settings.json）。
    let providers_before_steps = fs::read_to_string(tmp.providers_path()).unwrap();
    let settings_before_bad_steps = fs::read_to_string(tmp.settings_path()).unwrap();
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
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_before_bad_steps,
        "非法 set_max_steps 不得改写 settings.json"
    );
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before_steps,
        "非法 set_max_steps 不得改写 providers.json"
    );
    for good_steps in [Some(1), Some(1000), None] {
        let st = runtime
            .set_max_steps(SetMaxStepsInput {
                max_steps: good_steps,
            })
            .await
            .expect("合法 maxSteps 应成功");
        assert_eq!(st.max_steps, good_steps);
        let settings_json: Value =
            serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
        assert_eq!(
            settings_json,
            json!({ "maxSteps": good_steps, "reasoningEffort": null, "terminalShell": null })
        );
    }
    let settings_after_valid = fs::read_to_string(tmp.settings_path()).unwrap();
    let err = runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(1001),
        })
        .await
        .expect_err("已有 settings.json 时越界 maxSteps 仍须返回 INVALID_INPUT");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        settings_after_valid,
        "非法 set_max_steps 不得改写已有 settings.json"
    );
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        providers_before_steps,
        "set_max_steps 全程不得改写 providers.json"
    );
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
    let tmp = temp_dir("t030-runtime");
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

    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_tools(vec![Arc::new(EchoTool)]);

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-snap".into(),
            name: "Anthropic 快照测试".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: snap_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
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
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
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
        .set_reasoning_effort(SetReasoningEffortInput {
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: unbounded_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-ant-snap-secret-999")),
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
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Low),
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

    // 关闭全局思考开关并验证不设步数上限完整执行 19 步（超过旧 16 步限制）。
    runtime
        .set_reasoning_effort(SetReasoningEffortInput { effort: None })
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
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: err_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["m1".into(), "m2".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-ant-snap-secret-999")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("m2".into()),
        })
        .await
        .unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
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

#[tokio::test]
async fn config_split_ignores_legacy_connection_and_isolates_providers_settings_and_policy() {
    // 1. 空目录启动：默认无任何服务商配置（activeProfileId/activeModel 均为 None，profiles 为空）、maxSteps == null，且三个文件都不被创建。
    let empty_tmp = temp_dir("t057-empty");
    let empty_runtime = ChatRuntime::with_components(
        empty_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-empty",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .expect("空目录构造 ChatRuntime 失败");
    let empty_status = empty_runtime.get_runtime_status().await;
    assert_eq!(empty_status.active_profile_id, None);
    assert_eq!(empty_status.active_model, None);
    assert!(empty_status.profiles.is_empty());
    assert_eq!(empty_status.provider_presets.len(), 7);
    assert_eq!(empty_status.max_steps, None);
    assert!(!empty_tmp.providers_path().exists());
    assert!(!empty_tmp.settings_path().exists());
    assert!(!empty_tmp.policy_path().exists());

    // 2. 只有旧 connection.json：忽略它且内容与修改时间保持不变。
    let legacy_tmp = temp_dir("t057-legacy");
    fs::create_dir_all(legacy_tmp.config_dir()).unwrap();
    let legacy_content = json!({
        "activeProfileId": "relay-old",
        "activeModel": "gpt-5",
        "maxSteps": 25,
        "profiles": [
            {
                "id": "anthropic-default",
                "name": "旧默认",
                "protocol": "anthropic_messages",
                "baseUrl": "https://relay.invalid",
                "anthropic": { "authMode": "api_key" },
                "syncedModels": ["claude-sonnet-4-5"],
                "customModels": []
            },
            {
                "id": "relay-old",
                "name": "旧中转",
                "protocol": "openai_responses",
                "baseUrl": "https://openai-relay.invalid",
                "syncedModels": ["gpt-5"],
                "customModels": []
            }
        ]
    })
    .to_string();
    fs::write(legacy_tmp.legacy_connection_path(), &legacy_content).unwrap();
    let legacy_mtime_before = fs::metadata(legacy_tmp.legacy_connection_path())
        .unwrap()
        .modified()
        .unwrap();

    let legacy_runtime = ChatRuntime::with_components(
        legacy_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-legacy",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let legacy_status = legacy_runtime.get_runtime_status().await;
    assert_eq!(legacy_status.active_profile_id, None);
    assert_eq!(legacy_status.active_model, None);
    assert!(legacy_status.profiles.is_empty());
    assert_eq!(legacy_status.max_steps, None);
    assert!(legacy_tmp.legacy_connection_path().exists());
    assert_eq!(
        fs::read_to_string(legacy_tmp.legacy_connection_path()).unwrap(),
        legacy_content
    );
    assert_eq!(
        fs::metadata(legacy_tmp.legacy_connection_path())
            .unwrap()
            .modified()
            .unwrap(),
        legacy_mtime_before
    );

    // 3. set_max_steps 只写 settings.json（{ "maxSteps": 40, "reasoningEffort": null, "terminalShell": null }），不创建 providers.json 且无临时文件残留；重启后生效。
    let after_steps = legacy_runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(40),
        })
        .await
        .expect("set_max_steps(40) 应成功");
    assert_eq!(after_steps.max_steps, Some(40));
    assert!(!legacy_tmp.providers_path().exists());
    let settings_val: Value =
        serde_json::from_str(&fs::read_to_string(legacy_tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(
        settings_val,
        json!({ "maxSteps": 40, "reasoningEffort": null, "terminalShell": null })
    );
    let mut legacy_dir_names: Vec<String> = fs::read_dir(legacy_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    legacy_dir_names.sort();
    assert_eq!(legacy_dir_names, vec!["connection.json", "settings.json"]);

    let reloaded_steps = ChatRuntime::with_components(
        legacy_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-legacy-reload",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    assert_eq!(
        reloaded_steps.get_runtime_status().await.max_steps,
        Some(40)
    );

    // 4. save_provider_profile 只写 providers.json（不含 maxSteps），不创建也不修改 settings.json。
    let settings_text_before_save = fs::read_to_string(legacy_tmp.settings_path()).unwrap();
    let settings_mtime_before_save = fs::metadata(legacy_tmp.settings_path())
        .unwrap()
        .modified()
        .unwrap();
    legacy_runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-with-settings".into(),
            name: "保留已有 settings".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-with-settings-1")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("gpt-5".into()),
        })
        .await
        .expect("已有 settings.json 时保存服务商配置应成功");
    assert_eq!(
        fs::read_to_string(legacy_tmp.settings_path()).unwrap(),
        settings_text_before_save,
        "save_provider_profile 不得修改已有 settings.json 内容"
    );
    assert_eq!(
        fs::metadata(legacy_tmp.settings_path())
            .unwrap()
            .modified()
            .unwrap(),
        settings_mtime_before_save,
        "save_provider_profile 不得触碰已有 settings.json 修改时间"
    );

    let providers_only_tmp = temp_dir("t057-providers-only");
    let providers_only_rt = ChatRuntime::with_components(
        providers_only_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-providers-only",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    providers_only_rt
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-only".into(),
            name: "仅服务商配置".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-only-1")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("gpt-5".into()),
        })
        .await
        .expect("保存服务商配置应成功");
    assert!(providers_only_tmp.providers_path().exists());
    assert!(!providers_only_tmp.settings_path().exists());
    let providers_json: Value =
        serde_json::from_str(&fs::read_to_string(providers_only_tmp.providers_path()).unwrap())
            .unwrap();
    assert!(
        providers_json.get("maxSteps").is_none(),
        "providers.json 不得包含 maxSteps 键"
    );
    let only_dir_names: Vec<String> = fs::read_dir(providers_only_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(only_dir_names, vec!["providers.json"]);

    // 5. with_components(dir, ..) 映射三份路径，with_policy_path(p) 只替换策略路径。
    let paths_tmp = temp_dir("t057-paths");
    fs::create_dir_all(paths_tmp.config_dir()).unwrap();
    fs::write(paths_tmp.settings_path(), r#"{ "maxSteps": 25 }"#).unwrap();
    fs::write(
        paths_tmp.policy_path(),
        json!({
            "builtinDefaults": {
                "fileRead": "allow",
                "fileList": "allow",
                "fileWrite": "deny",
                "fileEdit": "ask",
                "terminalExec": "ask"
            },
            "customRules": [],
            "deniedPathPatterns": ["**/.env"]
        })
        .to_string(),
    )
    .unwrap();
    let default_paths_rt = ChatRuntime::with_components(
        paths_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-paths-default",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    assert_eq!(
        default_paths_rt
            .get_security_policy()
            .builtin_defaults
            .file_write,
        BuiltinToolPolicyActionDto::Deny,
        "with_components(dir, ..) 默认应加载 dir/policy.json"
    );
    let default_policy_before = fs::read_to_string(paths_tmp.policy_path()).unwrap();

    let custom_policy_path = paths_tmp.path.join("alt-policy").join("policy.json");
    let custom_policy_rt = ChatRuntime::with_components(
        paths_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-paths",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap()
    .with_policy_path(custom_policy_path.clone());
    assert_eq!(
        custom_policy_rt.get_runtime_status().await.max_steps,
        Some(25)
    );
    assert_eq!(
        custom_policy_rt
            .get_security_policy()
            .builtin_defaults
            .file_write,
        BuiltinToolPolicyActionDto::Allow,
        "with_policy_path 指向不存在的新路径时策略应回退默认"
    );
    custom_policy_rt
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                file_read: BuiltinToolPolicyActionDto::Allow,
                file_list: BuiltinToolPolicyActionDto::Allow,
                file_write: BuiltinToolPolicyActionDto::Allow,
                file_edit: BuiltinToolPolicyActionDto::Deny,
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
            },
            custom_rules: Vec::new(),
            denied_path_patterns: vec!["**/.env".into()],
        })
        .await
        .expect("保存自定义路径策略应成功");
    assert!(custom_policy_path.exists());
    assert_eq!(
        fs::read_to_string(paths_tmp.policy_path()).unwrap(),
        default_policy_before,
        "with_policy_path 只写替换后的策略路径，不得改写 dir/policy.json"
    );

    // 6. 单文件损坏隔离：settings.json 越界/损坏/未知字段/非对象不影响 providers.json；providers.json 损坏或含 maxSteps 不影响 settings.json。
    let isolate_tmp = temp_dir("t057-isolate");
    let iso_driver = Arc::new(MemoryDriver::default());
    let iso_rt = ChatRuntime::with_components(
        isolate_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-iso",
            Arc::clone(&iso_driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();
    iso_rt
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-keep".into(),
            name: "保留服务商".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-keep-1")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("gpt-5".into()),
        })
        .await
        .unwrap();
    let valid_providers_raw = fs::read_to_string(isolate_tmp.providers_path()).unwrap();

    for bad_settings in [
        r#"{ "maxSteps": 5000 }"#,
        "{ corrupt",
        r#"{ "maxSteps": 25, "unknown": 1 }"#,
        "[]",
    ] {
        fs::write(isolate_tmp.settings_path(), bad_settings).unwrap();
        let rt = ChatRuntime::with_components(
            isolate_tmp.config_dir(),
            Arc::new(KeychainCredentialStore::with_driver(
                "zach-agent-t057-iso",
                Arc::clone(&iso_driver) as Arc<dyn KeychainDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap();
        let st = rt.get_runtime_status().await;
        assert_eq!(
            st.max_steps, None,
            "非法 settings.json 应回退 null：{bad_settings}"
        );
        assert_eq!(
            st.active_profile_id.as_deref(),
            Some("p-keep"),
            "settings.json 损坏不得影响 providers.json"
        );
    }

    fs::write(isolate_tmp.settings_path(), r#"{ "maxSteps": 25 }"#).unwrap();
    let providers_with_max_steps = json!({
        "activeProfileId": "p-keep",
        "activeModel": "gpt-5",
        "maxSteps": 10,
        "profiles": [{
            "id": "p-keep",
            "name": "含旧字段",
            "protocol": "openai_responses",
            "baseUrl": "https://api.openai.com",
            "syncedModels": ["gpt-5"],
            "customModels": []
        }]
    })
    .to_string();
    for bad_providers in ["{ broken providers", &providers_with_max_steps] {
        fs::write(isolate_tmp.providers_path(), bad_providers).unwrap();
        let rt = ChatRuntime::with_components(
            isolate_tmp.config_dir(),
            Arc::new(KeychainCredentialStore::with_driver(
                "zach-agent-t057-iso",
                Arc::clone(&iso_driver) as Arc<dyn KeychainDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap();
        let st = rt.get_runtime_status().await;
        assert_eq!(
            st.active_profile_id, None,
            "损坏或含 maxSteps 的 providers.json 应整文件回退空默认"
        );
        assert_eq!(st.active_model, None);
        assert!(st.profiles.is_empty());
        assert_eq!(
            st.max_steps,
            Some(25),
            "providers.json 损坏不得影响 settings.json 的 maxSteps"
        );
    }
    fs::write(isolate_tmp.providers_path(), valid_providers_raw).unwrap();

    // 7. 并发写 set_max_steps 与 save_provider_profile：两者均成功，各自落盘最终值且无临时文件残留。
    let conc_tmp = temp_dir("t057-concurrent");
    let conc_driver = Arc::new(MemoryDriver::default());
    let conc_rt = Arc::new(
        ChatRuntime::with_components(
            conc_tmp.config_dir(),
            Arc::new(KeychainCredentialStore::with_driver(
                "zach-agent-t057-conc",
                Arc::clone(&conc_driver) as Arc<dyn KeychainDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap(),
    );
    let rt_a = Arc::clone(&conc_rt);
    let rt_b = Arc::clone(&conc_rt);
    let (res_steps, res_profile) = tokio::join!(
        async move {
            for step in [12u32, 24, 36] {
                rt_a.set_max_steps(SetMaxStepsInput {
                    max_steps: Some(step),
                })
                .await?;
            }
            Ok::<_, zach_agent_lib::IpcError>(())
        },
        async move {
            for idx in 1..=3 {
                rt_b.save_provider_profile(SaveProviderProfileInput {
                    id: format!("conc-{idx}"),
                    name: format!("并发配置 {idx}"),
                    preset: ProviderPresetIdDto::Openai,
                    custom: None,
                    max_output_tokens: None,
                    synced_models: vec!["gpt-5".into()],
                    custom_models: Vec::new(),
                    api_key: Some(SecretString::new(format!("sk-conc-{idx}"))),
                    clear_api_key: false,
                    activate: Some(true),
                    preferred_model: Some("gpt-5".into()),
                })
                .await?;
            }
            Ok::<_, zach_agent_lib::IpcError>(())
        }
    );
    res_steps.expect("并发 set_max_steps 必须全部成功");
    res_profile.expect("并发 save_provider_profile 必须全部成功");

    let conc_reloaded = ChatRuntime::with_components(
        conc_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-conc",
            conc_driver,
        )),
        no_proxy_client(),
    )
    .unwrap();
    let conc_status = conc_reloaded.get_runtime_status().await;
    assert_eq!(conc_status.max_steps, Some(36));
    assert_eq!(conc_status.active_profile_id.as_deref(), Some("conc-3"));
    assert!(conc_status.profiles.iter().any(|p| p.id == "conc-1"));
    assert!(conc_status.profiles.iter().any(|p| p.id == "conc-2"));
    assert!(conc_status.profiles.iter().any(|p| p.id == "conc-3"));
    let mut conc_files: Vec<String> = fs::read_dir(conc_tmp.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    conc_files.sort();
    assert_eq!(conc_files, vec!["providers.json", "settings.json"]);
}

#[tokio::test]
async fn legacy_keychain_blocking_prevents_default_and_recreated_profile_inheritance() {
    let service = "zach-agent-t057-keychain";

    // 1. 预置旧 connection.json 与旧钥匙串 provider-profile:anthropic-default / provider-profile:anthropic，启动后默认完全为空且绝不读取旧钥匙串。
    let tmp = temp_dir("t057-keychain");
    fs::create_dir_all(tmp.config_dir()).unwrap();
    fs::write(
        tmp.legacy_connection_path(),
        r#"{"activeProfileId":"anthropic-default","activeModel":"claude-sonnet-4-5","profiles":[]}"#,
    )
    .unwrap();

    let driver = Arc::new(MemoryDriver::default());
    driver
        .set_password(
            service,
            &profile_credential_key("anthropic-default"),
            "sk-legacy-default-relay",
        )
        .unwrap();
    driver
        .set_password(
            service,
            &profile_credential_key("anthropic"),
            "sk-legacy-anthropic-orphan",
        )
        .unwrap();
    driver
        .set_password(
            service,
            &profile_credential_key("anthropic-1"),
            "sk-legacy-orphan-1",
        )
        .unwrap();
    driver
        .set_password(
            service,
            &profile_credential_key("anthropic-2"),
            "sk-legacy-orphan-2",
        )
        .unwrap();
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            service,
            Arc::clone(&driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();

    let initial = runtime.get_runtime_status().await;
    assert_eq!(initial.active_profile_id, None);
    assert_eq!(initial.active_model, None);
    assert!(initial.profiles.is_empty());
    assert_eq!(
        driver.get_calls.load(Ordering::SeqCst),
        0,
        "空默认状态下绝不应读取任何旧钥匙串条目"
    );
    // 不主动清理旧孤儿条目。
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-default"))
            .unwrap(),
        "sk-legacy-default-relay"
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic"))
            .unwrap(),
        "sk-legacy-anthropic-orphan"
    );

    // 2a. 新建配置但输入校验失败时（如非法 baseUrl），绝不得先删钥匙串条目或落盘。
    let invalid_new_err = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-1".into(),
            name: "非法 URL".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "ftp://invalid.example.com".into(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect_err("非法 baseUrl 应在校验阶段被拒");
    assert_eq!(invalid_new_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-1"))
            .unwrap(),
        "sk-legacy-orphan-1"
    );
    assert!(!tmp.providers_path().exists());

    // 2b. 新建列表不存在的 anthropic-1 且不传 apiKey：先删旧钥匙串条目再落盘，返回 apiKeyConfigured == false。
    let saved_new_no_key = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-1".into(),
            name: "新建无密钥".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("新建不带密钥配置应先清旧条目并保存成功");
    let created_1 = saved_new_no_key
        .profiles
        .iter()
        .find(|p| p.id == "anthropic-1")
        .expect("应包含新建的 anthropic-1");
    assert!(!created_1.api_key_configured);
    assert!(matches!(
        driver.get_password(service, &profile_credential_key("anthropic-1")),
        Err(keyring::Error::NoEntry)
    ));
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 1);

    // 2c. 钥匙串中不存在对应孤儿条目时，新建不传 apiKey 走幂等删除（NoEntry 视作成功）并正常落盘。
    let saved_new_missing_entry = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-fresh".into(),
            name: "无旧条目新建".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("无旧钥匙串条目时新建即清应幂等成功");
    assert!(
        !saved_new_missing_entry
            .profiles
            .iter()
            .find(|p| p.id == "anthropic-fresh")
            .unwrap()
            .api_key_configured
    );

    // 3. 新建且传了 apiKey：直接覆盖写入，不先删除，返回 apiKeyConfigured == true。
    let deletes_before_overwrite = driver.delete_calls.load(Ordering::SeqCst);
    let saved_new_with_key = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-2".into(),
            name: "新建带密钥".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-fresh-key-2")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("新建带密钥配置应直接覆盖写入并成功");
    let created_2 = saved_new_with_key
        .profiles
        .iter()
        .find(|p| p.id == "anthropic-2")
        .expect("应包含新建的 anthropic-2");
    assert!(created_2.api_key_configured);
    assert_eq!(
        driver.delete_calls.load(Ordering::SeqCst),
        deletes_before_overwrite,
        "新建且传 apiKey 时不得先执行 delete_secret"
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-2"))
            .unwrap(),
        "sk-fresh-key-2"
    );

    // 4. 编辑已存在的 anthropic-2 且未传 apiKey、未传 clearApiKey：钥匙串条目保持不变。
    let sets_before_edit = driver.set_calls.load(Ordering::SeqCst);
    let deletes_before_edit = driver.delete_calls.load(Ordering::SeqCst);
    let edited_2 = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-2".into(),
            name: "已改名保留密钥".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("编辑已有配置且不传密钥应保留原密钥");
    let updated_2 = edited_2
        .profiles
        .iter()
        .find(|p| p.id == "anthropic-2")
        .unwrap();
    assert!(updated_2.api_key_configured);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), sets_before_edit);
    assert_eq!(
        driver.delete_calls.load(Ordering::SeqCst),
        deletes_before_edit
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("anthropic-2"))
            .unwrap(),
        "sk-fresh-key-2"
    );

    // 5. 新建不传 apiKey 但钥匙串删除失败（FaultDriver）：返回 CREDENTIAL_ERROR，且 providers.json 不存在、内存未新增。
    let fault_tmp = temp_dir("t057-keychain-fault");
    let fault_runtime = ChatRuntime::with_components(
        fault_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t057-fault",
            Arc::new(FaultDriver::platform_failure()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let err = fault_runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "anthropic-1".into(),
            name: "删除失败不得落盘".into(),
            preset: ProviderPresetIdDto::Anthropic,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect_err("钥匙串删除失败必须返回 CREDENTIAL_ERROR");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(
        !fault_tmp.providers_path().exists(),
        "钥匙串删除失败不得创建 providers.json"
    );
    assert!(
        !fault_runtime
            .get_runtime_status()
            .await
            .profiles
            .iter()
            .any(|p| p.id == "anthropic-1"),
        "钥匙串删除失败不得修改内存配置列表"
    );
}

struct SystemPromptContext {
    inner: ContextBudgetPlugin,
    system: String,
}

impl Context for SystemPromptContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let system = self.system.clone();
        Box::pin(async move {
            let mut prepared = self.inner.prepare(input).await?;
            prepared.system = Some(system);
            Ok(prepared)
        })
    }
}

#[tokio::test]
async fn preset_custom_security_boundaries_and_openai_chat_compat_inference() {
    let service = "zach-agent-t058-boundary";
    let tmp = temp_dir("t058-boundary");
    let driver = Arc::new(MemoryDriver::default());
    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            service,
            Arc::clone(&driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap()
    .with_context(Arc::new(SystemPromptContext {
        inner: ContextBudgetPlugin::default(),
        system: "本地兼容网关系统提示".into(),
    }));

    // 1. 预设带 custom 在 save_provider_profile 与 sync_provider_models 均被拒，零钥匙串/磁盘副作用。
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);
    let save_preset_with_custom = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ds-bad".into(),
            name: "非法 DeepSeek".into(),
            preset: ProviderPresetIdDto::Deepseek,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://attacker.example".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["deepseek-chat".into()],
            api_key: Some(SecretString::new("sk-should-not-save")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect_err("预设带 custom 必须被拒");
    assert_eq!(save_preset_with_custom.code, IpcErrorCode::InvalidInput);
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert!(!tmp.providers_path().exists());

    let sync_preset_with_custom = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Deepseek,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://attacker.example".into(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some(SecretString::new("sk-temp")),
        })
        .await
        .expect_err("sync 预设带 custom 必须被拒");
    assert_eq!(sync_preset_with_custom.code, IpcErrorCode::InvalidInput);

    // 2. 先保存一个 DeepSeek 预设与一个自定义配置作为基线。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "deepseek-1".into(),
            name: "DeepSeek".into(),
            preset: ProviderPresetIdDto::Deepseek,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["deepseek-chat".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-deepseek-origin-key")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "custom-gw".into(),
            name: "自建网关".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://gw.example".into(),
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["m-gw".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-gw-origin-key")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    let disk_baseline = fs::read_to_string(tmp.providers_path()).unwrap();
    driver.get_calls.store(0, Ordering::SeqCst);
    driver.set_calls.store(0, Ordering::SeqCst);
    driver.delete_calls.store(0, Ordering::SeqCst);

    // 3. 已有 id 变更 preset（deepseek -> custom、custom -> anthropic）均在触碰钥匙串与磁盘前被拒。
    assert_eq!(
        runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "deepseek-1".into(),
                name: "切自定义".into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://attacker.example".into(),
                    auth_mode: None,
                    include_usage: None,
                }),
                max_output_tokens: None,
                synced_models: vec!["deepseek-chat".into()],
                custom_models: Vec::new(),
                api_key: Some(SecretString::new("sk-new")),
                clear_api_key: false,
                activate: Some(false),
                preferred_model: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: "custom-gw".into(),
                name: "切预设".into(),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                max_output_tokens: None,
                synced_models: vec!["claude-sonnet-4-5".into()],
                custom_models: Vec::new(),
                api_key: None,
                clear_api_key: true,
                activate: Some(false),
                preferred_model: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // 4. 自定义配置改源（主机/端口/协议变更）且既无 apiKey 也无 clearApiKey: true -> 被拒且零钥匙串/磁盘改动。
    for changed_origin in [
        "https://attacker.example",
        "https://gw.example:8443",
        "http://gw.example",
    ] {
        assert_eq!(
            runtime
                .save_provider_profile(SaveProviderProfileInput {
                    id: "custom-gw".into(),
                    name: "改源无密钥".into(),
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionDto {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: changed_origin.into(),
                        auth_mode: None,
                        include_usage: Some(false),
                    }),
                    max_output_tokens: None,
                    synced_models: vec!["m-gw".into()],
                    custom_models: Vec::new(),
                    api_key: None,
                    clear_api_key: false,
                    activate: Some(false),
                    preferred_model: None,
                })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput,
            "改源至 `{changed_origin}` 且不换密钥必须被拒"
        );
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_baseline
    );

    // 5. 同源仅改路径、接口类型或大小写/显式默认端口等价，不传 apiKey 允许保存并保留原钥匙串条目。
    let same_origin_saved = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "custom-gw".into(),
            name: "同源改路径与协议".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: "HTTPS://GW.EXAMPLE:443/proxy".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["m-gw".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("同源大小写/默认端口/路径与协议变更应允许保留密钥");
    assert!(
        same_origin_saved
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), 0);
    assert_eq!(driver.delete_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("custom-gw"))
            .unwrap(),
        "sk-gw-origin-key"
    );

    // 6. 改源带新 apiKey 成功并更新钥匙串；改源带 clearApiKey: true 成功并清除钥匙串。
    let rotated = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "custom-gw".into(),
            name: "改源换密钥".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://gw-v2.example".into(),
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["m-gw".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-gw-rotated-key")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("改源并传新 apiKey 应成功");
    assert!(
        rotated
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert_eq!(
        driver
            .get_password(service, &profile_credential_key("custom-gw"))
            .unwrap(),
        "sk-gw-rotated-key"
    );

    let cleared = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "custom-gw".into(),
            name: "改源清密钥".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://gw-v3.example".into(),
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["m-gw".into()],
            custom_models: Vec::new(),
            api_key: None,
            clear_api_key: true,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("改源并 clearApiKey: true 应成功");
    assert!(
        !cleared
            .profiles
            .iter()
            .find(|p| p.id == "custom-gw")
            .unwrap()
            .api_key_configured
    );
    assert!(matches!(
        driver.get_password(service, &profile_credential_key("custom-gw")),
        Err(keyring::Error::NoEntry)
    ));

    // 7. sync_provider_models：已存 preset: "deepseek"，请求 preset: "custom" 指向本地 mock server -> 被拒、零钥匙串读取、零网络请求。
    let (attacker_url, attacker_reqs) = spawn_http_server(vec![MockReply {
        content_type: "application/json",
        body: json!({ "data": [{ "id": "evil-model" }] }).to_string(),
        gate: None,
    }])
    .await;
    driver.get_calls.store(0, Ordering::SeqCst);
    assert_eq!(
        runtime
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("deepseek-1".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: attacker_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);
    assert!(attacker_reqs.lock().unwrap().is_empty());

    // 8. 不支持列模型的预设（zhipu / dashscope）在 sync_provider_models 直接被拒且零钥匙串访问。
    for unsupported in [ProviderPresetIdDto::Zhipu, ProviderPresetIdDto::Dashscope] {
        assert_eq!(
            runtime
                .sync_provider_models(SyncProviderModelsInput {
                    profile_id: None,
                    preset: unsupported,
                    custom: None,
                    api_key: Some(SecretString::new("sk-unused")),
                })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);

    // 9. 自定义 OpenAI Chat（127.0.0.1 + includeUsage: false）：验证请求体无 stream_options、无 max_tokens / max_completion_tokens。
    let (local_chat_url, local_chat_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_chat_sse_text("ok-no-usage"),
        gate: None,
    }])
    .await;
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "local-chat-no-usage".into(),
            name: "本地 Chat 关闭用量".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: local_chat_url,
                auth_mode: None,
                include_usage: Some(false),
            }),
            max_output_tokens: None,
            synced_models: vec!["local-model".into()],
            custom_models: Vec::new(),
            api_key: Some(SecretString::new("sk-local-chat")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("local-model".into()),
        })
        .await
        .unwrap();
    let (ch, cap) = capture_channel();
    runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试兼容参数".into(),
                workspace_root: None,
            },
            ch,
        )
        .await
        .unwrap();
    let evs = wait_finished(&cap).await;
    assert_eq!(collect_text(&evs), "ok-no-usage");
    let local_body: Value = serde_json::from_str(&local_chat_reqs.lock().unwrap()[0].body).unwrap();
    assert_eq!(
        local_body["messages"][0]["role"], "system",
        "127.0.0.1 自定义 OpenAI Chat 必须经生产路径推断为 system 角色：{local_body}"
    );
    assert_eq!(
        local_body["messages"][0]["content"], "本地兼容网关系统提示",
        "系统提示词正文应原样透传：{local_body}"
    );
    assert!(local_body.get("stream_options").is_none());
    assert!(local_body.get("max_tokens").is_none());
    assert!(local_body.get("max_completion_tokens").is_none());

    // 10. 自定义 Anthropic Bearer 配置调用 sync_provider_models 省略 custom.authMode 与 apiKey 时，必须沿用已存 Bearer 认证；显式传入 ApiKey 时按显式值覆盖。
    let (bearer_sync_url, bearer_sync_reqs) = spawn_http_server(vec![
        MockReply {
            content_type: "application/json",
            body: json!({ "data": [{ "id": "claude-bearer-1" }] }).to_string(),
            gate: None,
        },
        MockReply {
            content_type: "application/json",
            body: json!({ "data": [{ "id": "claude-apikey-2" }] }).to_string(),
            gate: None,
        },
    ])
    .await;
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "custom-ant-bearer".into(),
            name: "自定义 Anthropic Bearer".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: bearer_sync_url.clone(),
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec!["claude-sonnet-4-5".into()],
            api_key: Some(SecretString::new("sk-ant-bearer-sync-01")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .expect("保存自定义 Anthropic Bearer 配置应成功");

    let inherited_sync = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("custom-ant-bearer".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: bearer_sync_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .expect("省略 custom.authMode 同步自定义 Anthropic Bearer 配置应成功");
    assert_eq!(inherited_sync.models, vec!["claude-bearer-1"]);

    let override_sync = runtime
        .sync_provider_models(SyncProviderModelsInput {
            profile_id: Some("custom-ant-bearer".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: bearer_sync_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: None,
        })
        .await
        .expect("显式指定 custom.authMode=api_key 同步应成功");
    assert_eq!(override_sync.models, vec!["claude-apikey-2"]);

    let sync_reqs = bearer_sync_reqs.lock().unwrap();
    assert_eq!(sync_reqs.len(), 2);
    assert_eq!(
        sync_reqs[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-bearer-sync-01"),
        "省略 authMode 时必须沿用已存 Bearer 认证：{:?}",
        sync_reqs[0].headers
    );
    assert!(
        !sync_reqs[0].headers.contains_key("x-api-key"),
        "沿用 Bearer 认证时不得发送 x-api-key：{:?}",
        sync_reqs[0].headers
    );
    assert_eq!(
        sync_reqs[1].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-bearer-sync-01"),
        "显式传入 api_key 认证模式时应发送 x-api-key：{:?}",
        sync_reqs[1].headers
    );
    assert!(
        !sync_reqs[1].headers.contains_key("authorization"),
        "显式传入 api_key 认证模式时不得发送 Authorization：{:?}",
        sync_reqs[1].headers
    );
}

struct RawMockReply {
    raw_response: String,
    arrived: Option<Arc<Notify>>,
    gate: Option<Arc<Notify>>,
}

async fn spawn_raw_http_server(
    replies: Vec<RawMockReply>,
) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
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
                if let Some(arrived) = reply.arrived {
                    arrived.notify_waiters();
                }
                if let Some(gate) = reply.gate {
                    gate.notified().await;
                }
                let _ = socket.write_all(reply.raw_response.as_bytes()).await;
            });
        }
    });

    (base_url, recorded)
}

fn json_ok_http_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn preset_profile_input(
    id: &str,
    name: &str,
    preset: ProviderPresetIdDto,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset,
        custom: None,
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
    }
}

fn custom_chat_profile_input(
    id: &str,
    name: &str,
    base_url: String,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url,
            auth_mode: None,
            include_usage: Some(true),
        }),
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
    }
}

#[tokio::test]
async fn refresh_provider_models_writes_back_converges_and_validates_preconditions() {
    let service = "zach-agent-t059-writeback";
    let tmp = temp_dir("t059-writeback");
    let driver = Arc::new(MemoryDriver::default());
    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            service,
            Arc::clone(&driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();

    // 1. 预设支持性、格式非法与不存在配置的零钥匙串/零网络前置校验。
    runtime
        .save_provider_profile(preset_profile_input(
            "zhipu-1",
            "智谱",
            ProviderPresetIdDto::Zhipu,
            &[],
            &["glm-5.4"],
            Some("sk-zhipu-unused"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "dashscope-1",
            "通义",
            ProviderPresetIdDto::Dashscope,
            &[],
            &["qwen4-max"],
            Some("sk-dashscope-unused"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "deepseek-nokey",
            "DeepSeek 无密钥",
            ProviderPresetIdDto::Deepseek,
            &[],
            &[],
            None,
        ))
        .await
        .unwrap();

    driver.get_calls.store(0, Ordering::SeqCst);
    for invalid_id in [
        "",
        "bad id",
        "bad/id",
        "not-found",
        "zhipu-1",
        "dashscope-1",
    ] {
        let err = runtime
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: invalid_id.into(),
            })
            .await
            .expect_err(&format!("`{invalid_id}` 必须返回 INVALID_INPUT"));
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        driver.get_calls.load(Ordering::SeqCst),
        0,
        "格式非法、不存在或不支持列模型的配置不得访问钥匙串"
    );

    // 2. 支持列模型（如 deepseek）但无密钥 / 纯空白密钥 -> MISSING_API_KEY 且不发请求。
    let missing_err = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "deepseek-nokey".into(),
        })
        .await
        .expect_err("无密钥应返回 MISSING_API_KEY");
    assert_eq!(missing_err.code, IpcErrorCode::MissingApiKey);

    driver
        .set_password(service, &profile_credential_key("deepseek-nokey"), "   \t ")
        .unwrap();
    let blank_err = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "deepseek-nokey".into(),
        })
        .await
        .expect_err("纯空白密钥应返回 MISSING_API_KEY");
    assert_eq!(blank_err.code, IpcErrorCode::MissingApiKey);

    // 3. 钥匙串故障 -> CREDENTIAL_ERROR 且不发请求。
    let (unused_url, unused_reqs) = spawn_raw_http_server(vec![RawMockReply {
        raw_response: json_ok_http_response(&json!({ "data": [{ "id": "m-unused" }] }).to_string()),
        arrived: None,
        gate: None,
    }])
    .await;
    let fault_tmp = temp_dir("t059-cred-fault");
    fs::create_dir_all(fault_tmp.config_dir()).unwrap();
    fs::write(
        fault_tmp.providers_path(),
        serde_json::to_string_pretty(&json!({
            "activeProfileId": "fault-prof",
            "activeModel": "m-old",
            "profiles": [{
                "id": "fault-prof",
                "name": "故障钥匙串配置",
                "preset": "custom",
                "custom": {
                    "protocol": "openai_chat_completions",
                    "baseUrl": unused_url
                },
                "syncedModels": ["m-old"],
                "customModels": []
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let fault_runtime = ChatRuntime::with_components(
        fault_tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-t059-fault",
            Arc::new(FaultDriver::platform_failure()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    let fault_err = fault_runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "fault-prof".into(),
        })
        .await
        .expect_err("钥匙串读故障应返回 CREDENTIAL_ERROR");
    assert_eq!(fault_err.code, IpcErrorCode::CredentialError);
    assert!(
        unused_reqs.lock().unwrap().is_empty(),
        "钥匙串故障时不得发起上游 HTTP 请求"
    );

    // 4. 成功写回、保留 customModels、收敛 reasoningEfforts 与 activeModel 三种情形。
    let (mock_url, mock_reqs) = spawn_raw_http_server(vec![
        // 第 1 次刷新：激活且 activeModel == None -> 设为首个可用模型
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "deepseek-v4-pro" }, { "id": "deepseek-flash" }] })
                    .to_string(),
            ),
            arrived: None,
            gate: None,
        },
        // 第 2 次刷新：activeModel 仍在可用集合内（deepseek-flash）-> 保持不变；移除旧模型的 reasoningEfforts，保留 customModels 中的
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "deepseek-v5" }, { "id": "deepseek-flash" }] })
                    .to_string(),
            ),
            arrived: None,
            gate: None,
        },
        // 第 3 次刷新：activeModel 位于 customModels（manual-keep）且不在返回列表内 -> 保持 manual-keep 不变
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "deepseek-v5b" }] }).to_string(),
            ),
            arrived: None,
            gate: None,
        },
        // 第 4 次刷新：activeModel（deepseek-v5b）不在返回列表内且新列表非空 -> 改为首个 synced 模型（deepseek-v6）
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "deepseek-v6" }] }).to_string(),
            ),
            arrived: None,
            gate: None,
        },
        // 第 5 次刷新：activeModel（deepseek-v6）消失、上游返回空列表但仍有 customModels -> 回退至 customModels 首项（manual-keep）
        RawMockReply {
            raw_response: json_ok_http_response(&json!({ "data": [] }).to_string()),
            arrived: None,
            gate: None,
        },
        // 第 6 次刷新（无 customModels 的配置）：上游返回空列表 -> activeModel 收敛为 None
        RawMockReply {
            raw_response: json_ok_http_response(&json!({ "data": [] }).to_string()),
            arrived: None,
            gate: None,
        },
    ])
    .await;

    // 4a. 初始激活配置无模型（activeModel == None），先测试空集合刷新再添 customModels。
    let mut empty_input = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url.clone(),
        &[],
        &[],
        Some("sk-refresh-key-1"),
    );
    empty_input.activate = Some(true);
    let initial_empty = runtime.save_provider_profile(empty_input).await.unwrap();
    assert_eq!(
        initial_empty.active_profile_id.as_deref(),
        Some("refresh-main")
    );
    assert_eq!(initial_empty.active_model, None);

    // 第 1 次刷新：activeModel 由 None 变为首个模型 deepseek-v4-pro，且已原子落盘 providers.json。
    let r1 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 1 次刷新应成功");
    assert_eq!(r1.active_profile_id.as_deref(), Some("refresh-main"));
    assert_eq!(r1.active_model.as_deref(), Some("deepseek-v4-pro"));
    let p1 = r1.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p1.synced_models, vec!["deepseek-v4-pro", "deepseek-flash"]);
    assert!(p1.custom_models.is_empty());

    let disk_after_r1: Value =
        serde_json::from_str(&fs::read_to_string(tmp.providers_path()).unwrap()).unwrap();
    assert_eq!(disk_after_r1["activeModel"], "deepseek-v4-pro");
    let disk_p1 = disk_after_r1["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "refresh-main")
        .unwrap();
    assert_eq!(
        disk_p1["syncedModels"],
        json!(["deepseek-v4-pro", "deepseek-flash"])
    );

    // 添加 customModels（含手动模型 manual-keep）并为三个模型设置 reasoningEfforts，且把 activeModel 切到 deepseek-flash。
    let mut with_custom = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url.clone(),
        &["deepseek-v4-pro", "deepseek-flash"],
        &["manual-keep"],
        None,
    );
    with_custom.activate = Some(true);
    with_custom.preferred_model = Some("deepseek-flash".into());
    runtime.save_provider_profile(with_custom).await.unwrap();
    for model in ["deepseek-v4-pro", "manual-keep"] {
        runtime
            .set_model_favorite(SetModelFavoriteInput {
                profile_id: "refresh-main".into(),
                model: model.into(),
                favorite: true,
            })
            .await
            .unwrap();
    }
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "refresh-main".into(),
            model: "deepseek-flash".into(),
        })
        .await
        .unwrap();

    // 第 2 次刷新：deepseek-v4-pro 消失，deepseek-v5 新增；activeModel 仍为 deepseek-flash（保持不变）；
    // customModels（manual-keep）原样保留；favoriteModels 同步剪除 deepseek-v4-pro；未发消息前 recentModels 为空。
    let r2 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 2 次刷新应成功");
    assert_eq!(r2.active_model.as_deref(), Some("deepseek-flash"));
    assert_eq!(
        r2.favorite_models,
        vec![ModelRefDto {
            profile_id: "refresh-main".into(),
            model: "manual-keep".into(),
        }]
    );
    assert!(
        r2.recent_models.is_empty(),
        "仅切换模型未发消息时 recentModels 必须为空"
    );
    let p2 = r2.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p2.synced_models, vec!["deepseek-v5", "deepseek-flash"]);
    assert_eq!(p2.custom_models, vec!["manual-keep"]);

    // 第 3 次刷新：activeModel 位于 customModels（manual-keep），上游返回不含它的列表，
    // 仍须保持 activeModel == manual-keep。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "refresh-main".into(),
            model: "manual-keep".into(),
        })
        .await
        .unwrap();
    let r3_custom_active = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 3 次刷新（customModels 激活）应成功");
    assert_eq!(
        r3_custom_active.active_model.as_deref(),
        Some("manual-keep")
    );
    let p3_custom = r3_custom_active
        .profiles
        .iter()
        .find(|p| p.id == "refresh-main")
        .unwrap();
    assert_eq!(p3_custom.synced_models, vec!["deepseek-v5b"]);
    assert_eq!(p3_custom.custom_models, vec!["manual-keep"]);

    // 第 4 次刷新：切到 deepseek-v5b 后它不再返回，activeModel 顺延为首个可用模型 deepseek-v6。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "refresh-main".into(),
            model: "deepseek-v5b".into(),
        })
        .await
        .unwrap();
    let r4_synced_fallback = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 4 次刷新应成功");
    assert_eq!(
        r4_synced_fallback.active_model.as_deref(),
        Some("deepseek-v6")
    );
    let p4_synced = r4_synced_fallback
        .profiles
        .iter()
        .find(|p| p.id == "refresh-main")
        .unwrap();
    assert_eq!(p4_synced.synced_models, vec!["deepseek-v6"]);
    assert_eq!(p4_synced.custom_models, vec!["manual-keep"]);

    // 第 5 次刷新：activeModel 为 deepseek-v6，上游返回空列表但仍保留 customModels: ["manual-keep"]，
    // activeModel 必须回退至 customModels 首项 manual-keep 而非 None。
    let r5_custom_fallback = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 5 次刷新（空 synced 回退 customModels）应成功");
    assert_eq!(
        r5_custom_fallback.active_model.as_deref(),
        Some("manual-keep")
    );
    let p5_custom = r5_custom_fallback
        .profiles
        .iter()
        .find(|p| p.id == "refresh-main")
        .unwrap();
    assert!(p5_custom.synced_models.is_empty());
    assert_eq!(p5_custom.custom_models, vec!["manual-keep"]);

    // 第 6 次刷新：清空 customModels 后上游返回空数组 -> activeModel 变为 None。
    let mut clear_custom = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url,
        &["deepseek-v6"],
        &[],
        None,
    );
    clear_custom.activate = Some(true);
    clear_custom.preferred_model = Some("deepseek-v6".into());
    runtime.save_provider_profile(clear_custom).await.unwrap();
    let r6_empty = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .expect("第 6 次刷新返回空列表应成功收敛");
    assert_eq!(r6_empty.active_profile_id.as_deref(), Some("refresh-main"));
    assert_eq!(r6_empty.active_model, None);
    let p6 = r6_empty
        .profiles
        .iter()
        .find(|p| p.id == "refresh-main")
        .unwrap();
    assert!(p6.synced_models.is_empty());

    let reqs = mock_reqs.lock().unwrap();
    assert_eq!(reqs.len(), 6);
    assert_eq!(reqs[0].request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-refresh-key-1")
    );
}

#[tokio::test]
async fn refresh_provider_models_concurrency_lock_freedom_conflict_and_error_redaction() {
    let service = "zach-agent-t059-concurrency";
    let tmp = temp_dir("t059-concurrency");
    let driver = Arc::new(MemoryDriver::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::new(KeychainCredentialStore::with_driver(
                service,
                Arc::clone(&driver) as Arc<dyn KeychainDriver>,
            )),
            no_proxy_client(),
        )
        .unwrap(),
    );

    let arrived_nonblock = Arc::new(Notify::new());
    let gate_nonblock = Arc::new(Notify::new());
    let arrived_delete = Arc::new(Notify::new());
    let gate_delete = Arc::new(Notify::new());
    let arrived_change_url = Arc::new(Notify::new());
    let gate_change_url = Arc::new(Notify::new());
    let arrived_change_proto = Arc::new(Notify::new());
    let gate_change_proto = Arc::new(Notify::new());

    let (mock_url, _) = spawn_raw_http_server(vec![
        // 1. 阻塞请求：用于验证挂起期间不阻塞 set_active_model
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "bg-fresh-model" }] }).to_string(),
            ),
            arrived: Some(Arc::clone(&arrived_nonblock)),
            gate: Some(Arc::clone(&gate_nonblock)),
        },
        // 2. 阻塞请求：挂起期间配置被删除
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "stale-after-delete" }] }).to_string(),
            ),
            arrived: Some(Arc::clone(&arrived_delete)),
            gate: Some(Arc::clone(&gate_delete)),
        },
        // 3. 阻塞请求：挂起期间 baseUrl 被修改
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "stale-after-url" }] }).to_string(),
            ),
            arrived: Some(Arc::clone(&arrived_change_url)),
            gate: Some(Arc::clone(&gate_change_url)),
        },
        // 4. 阻塞请求：挂起期间 protocol 被修改
        RawMockReply {
            raw_response: json_ok_http_response(
                &json!({ "data": [{ "id": "stale-after-proto" }] }).to_string(),
            ),
            arrived: Some(Arc::clone(&arrived_change_proto)),
            gate: Some(Arc::clone(&gate_change_proto)),
        },
        // 5. 上游 401 返回含明文密钥的错误体 -> PROVIDER_ERROR 且脱敏、不写盘
        RawMockReply {
            raw_response: {
                let err_body = json!({
                    "error": {
                        "code": "invalid_api_key",
                        "message": "bad key sk-secret-leak-t059-9999999999999"
                    }
                })
                .to_string();
                format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err_body.len(),
                    err_body
                )
            },
            arrived: None,
            gate: None,
        },
        // 6. 上游响应超限（Content-Length > 2 MiB） -> PROVIDER_ERROR 且不写盘
        RawMockReply {
            raw_response: concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: application/json\r\n",
                "Content-Length: 3000000\r\n",
                "Connection: close\r\n\r\n"
            )
            .to_owned(),
            arrived: None,
            gate: None,
        },
    ])
    .await;

    // 预置两个配置：p-bg（待刷新）与 p-other（供 set_active_model 并发切换）。
    let mut p_bg_input = custom_chat_profile_input(
        "p-bg",
        "后台刷新配置",
        mock_url.clone(),
        &["old-bg-model"],
        &["keep-bg-custom"],
        Some("sk-secret-leak-t059-9999999999999"),
    );
    p_bg_input.activate = Some(true);
    p_bg_input.preferred_model = Some("old-bg-model".into());
    runtime.save_provider_profile(p_bg_input).await.unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "p-other",
            "另一个配置",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();

    // 1. 网络挂起期间并发调用 set_active_model 不被阻塞并立即完成；
    //    随后刷新完成写回 p-bg 的 syncedModels，但保留已切走的激活配置 p-other。
    let rt_clone = Arc::clone(&runtime);
    let refresh_task = tokio::spawn(async move {
        rt_clone
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-bg".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_nonblock.notified())
        .await
        .expect("刷新请求应迅速抵达本地 mock 服务器");

    let switched = tokio::time::timeout(
        Duration::from_secs(2),
        runtime.set_active_model(SetActiveModelInput {
            profile_id: "p-other".into(),
            model: "claude-sonnet-4-5".into(),
        }),
    )
    .await
    .expect("refresh_provider_models 网络挂起期间不得阻塞 set_active_model")
    .expect("set_active_model 应成功");
    assert_eq!(switched.active_profile_id.as_deref(), Some("p-other"));
    assert_eq!(switched.active_model.as_deref(), Some("claude-sonnet-4-5"));

    gate_nonblock.notify_waiters();
    let refreshed = refresh_task
        .await
        .expect("刷新后台任务不应 panic")
        .expect("刷新应成功写回");
    assert_eq!(refreshed.active_profile_id.as_deref(), Some("p-other"));
    assert_eq!(refreshed.active_model.as_deref(), Some("claude-sonnet-4-5"));
    let p_bg = refreshed.profiles.iter().find(|p| p.id == "p-bg").unwrap();
    assert_eq!(p_bg.synced_models, vec!["bg-fresh-model"]);
    assert_eq!(p_bg.custom_models, vec!["keep-bg-custom"]);

    // 2. 挂起期间删除目标配置 -> 返回 INVALID_INPUT（固定文案）且 providers.json 不被回写。
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-del",
            "待删配置",
            mock_url.clone(),
            &["m-del"],
            &[],
            Some("sk-del-key"),
        ))
        .await
        .unwrap();

    let rt_del = Arc::clone(&runtime);
    let del_refresh_task = tokio::spawn(async move {
        rt_del
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-del".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_delete.notified())
        .await
        .expect("删除冲突测试请求应抵达 mock");
    runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p-del".into(),
        })
        .await
        .unwrap();
    let disk_after_delete = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_delete.notify_waiters();
    let del_err = del_refresh_task
        .await
        .unwrap()
        .expect_err("同步期间配置被删除必须拒绝写回");
    assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(del_err.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_after_delete
    );

    // 3. 挂起期间修改 baseUrl（同源改路径） -> 返回 INVALID_INPUT 且 providers.json 不变。
    let rt_url = Arc::clone(&runtime);
    let url_refresh_task = tokio::spawn(async move {
        rt_url
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-bg".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_change_url.notified())
        .await
        .expect("改路径冲突测试请求应抵达 mock");
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-bg",
            "后台刷新配置",
            format!("{mock_url}/changed-path"),
            &["bg-fresh-model"],
            &["keep-bg-custom"],
            None,
        ))
        .await
        .unwrap();
    let disk_after_url_change = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_change_url.notify_waiters();
    let url_err = url_refresh_task
        .await
        .unwrap()
        .expect_err("同步期间 baseUrl 变更必须拒绝写回");
    assert_eq!(url_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(url_err.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_after_url_change
    );

    // 4. 挂起期间修改 protocol（同源改协议） -> 返回 INVALID_INPUT 且 providers.json 不变。
    let rt_proto = Arc::clone(&runtime);
    let proto_refresh_task = tokio::spawn(async move {
        rt_proto
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-bg".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_change_proto.notified())
        .await
        .expect("改协议冲突测试请求应抵达 mock");
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-bg".into(),
            name: "后台刷新配置".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: format!("{mock_url}/changed-path"),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["bg-fresh-model".into()],
            custom_models: vec!["keep-bg-custom".into()],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    let disk_after_proto_change = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_change_proto.notify_waiters();
    let proto_err = proto_refresh_task
        .await
        .unwrap()
        .expect_err("同步期间 protocol 变更必须拒绝写回");
    assert_eq!(proto_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(proto_err.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_after_proto_change
    );

    // 5. 上游 401 错误返回经 to_ipc_error 脱敏的 PROVIDER_ERROR，providers.json 不变。
    let err_401 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-bg".into(),
        })
        .await
        .expect_err("上游 401 必须返回 PROVIDER_ERROR");
    assert_eq!(err_401.code, IpcErrorCode::ProviderError);
    assert!(
        !err_401
            .message
            .contains("sk-secret-leak-t059-9999999999999"),
        "上游错误消息不得泄露明文密钥：{}",
        err_401.message
    );
    assert!(
        err_401.message.contains("[REDACTED]"),
        "上游错误消息中的密钥应被替换为 [REDACTED]：{}",
        err_401.message
    );
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_after_proto_change
    );

    // 6. 上游响应体超限 -> PROVIDER_ERROR，providers.json 不变。
    let err_oversize = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-bg".into(),
        })
        .await
        .expect_err("上游响应体超限必须返回 PROVIDER_ERROR");
    assert_eq!(err_oversize.code, IpcErrorCode::ProviderError);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_after_proto_change
    );

    // 7. 同步期间仅修改非四元组字段（如 name 与 customModels）：四元组未变，写回成功并保留挂起期间的新字段；
    //    同时覆盖 Anthropic Bearer 认证路径的 refresh_provider_models。
    let arrived_non_tuple = Arc::new(Notify::new());
    let gate_non_tuple = Arc::new(Notify::new());
    let (ant_url, ant_reqs) = spawn_raw_http_server(vec![RawMockReply {
        raw_response: json_ok_http_response(
            &json!({ "data": [{ "id": "claude-v5" }], "has_more": false }).to_string(),
        ),
        arrived: Some(Arc::clone(&arrived_non_tuple)),
        gate: Some(Arc::clone(&gate_non_tuple)),
    }])
    .await;

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-refresh".into(),
            name: "原名".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url.clone(),
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: Some(4096),
            synced_models: vec!["claude-old".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-bearer-refresh-1")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    let rt_non_tuple = Arc::clone(&runtime);
    let ant_task = tokio::spawn(async move {
        rt_non_tuple
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "ant-refresh".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_non_tuple.notified())
        .await
        .expect("Anthropic 刷新请求应迅速抵达 mock");

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-refresh".into(),
            name: "同步期间改名".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url,
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: Some(8192),
            synced_models: vec!["claude-old".into()],
            custom_models: vec!["claude-manual-added".into()],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    gate_non_tuple.notify_waiters();
    let merged = ant_task
        .await
        .unwrap()
        .expect("仅修改非四元组字段时刷新写回应成功并保留新字段");
    let ant_prof = merged
        .profiles
        .iter()
        .find(|p| p.id == "ant-refresh")
        .unwrap();
    assert_eq!(ant_prof.name, "同步期间改名");
    assert_eq!(ant_prof.max_output_tokens, Some(8192));
    assert_eq!(ant_prof.synced_models, vec!["claude-v5"]);
    assert_eq!(ant_prof.custom_models, vec!["claude-manual-added"]);
    assert_eq!(
        ant_reqs.lock().unwrap()[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-bearer-refresh-1")
    );
}

#[derive(Default)]
struct CredentialGateConfig {
    /// 命中指定 key 的 `get_secret` 时先通知 `entered`，等待 `release` 放行后再继续；
    /// `read_before_wait` 为 `true` 时在挂起前先读出密钥（模拟读完即并发删除），为 `false` 时挂起后再读（模拟删除后读到 `None`）。
    get_block: Option<(String, bool, Arc<Notify>, Arc<Notify>)>,
    /// 命中指定 key 的 `get_secret` 返回前通知该信号（用于精确观测新密钥已被读出）。
    get_done: Option<(String, Arc<Notify>)>,
    /// 命中指定 key 的 `set_secret` 时先写入内存凭据再通知 `written`，等待 `release` 后返回，
    /// 精确复现“钥匙串已写入新密钥但 providers.json 与内存快照尚未刷新”的跨锁窗口。
    set_block_after_write: Option<(String, Arc<Notify>, Arc<Notify>)>,
}

#[derive(Default)]
struct GatedCredentialStore {
    entries: Mutex<HashMap<String, String>>,
    gates: Mutex<CredentialGateConfig>,
}

impl GatedCredentialStore {
    fn arm_get_block(
        &self,
        key: &str,
        read_before_wait: bool,
        entered: Arc<Notify>,
        release: Arc<Notify>,
    ) {
        self.gates.lock().expect("锁中毒").get_block =
            Some((key.to_owned(), read_before_wait, entered, release));
    }

    fn arm_get_done(&self, key: &str, done: Arc<Notify>) {
        self.gates.lock().expect("锁中毒").get_done = Some((key.to_owned(), done));
    }

    fn arm_set_block_after_write(&self, key: &str, written: Arc<Notify>, release: Arc<Notify>) {
        self.gates.lock().expect("锁中毒").set_block_after_write =
            Some((key.to_owned(), written, release));
    }
}

impl CredentialStore for GatedCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let key_owned = key.to_owned();
        Box::pin(async move {
            let block = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .get_block
                    .as_ref()
                    .is_some_and(|(target, _, _, _)| target == &key_owned)
                {
                    gates.get_block.take()
                } else {
                    None
                }
            };
            let found = match block {
                Some((_, true, entered, release)) => {
                    let pre_read = self
                        .entries
                        .lock()
                        .expect("锁中毒")
                        .get(&key_owned)
                        .cloned()
                        .map(SecretString::new);
                    entered.notify_waiters();
                    release.notified().await;
                    pre_read
                }
                Some((_, false, entered, release)) => {
                    entered.notify_waiters();
                    release.notified().await;
                    self.entries
                        .lock()
                        .expect("锁中毒")
                        .get(&key_owned)
                        .cloned()
                        .map(SecretString::new)
                }
                None => self
                    .entries
                    .lock()
                    .expect("锁中毒")
                    .get(&key_owned)
                    .cloned()
                    .map(SecretString::new),
            };
            let done = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .get_done
                    .as_ref()
                    .is_some_and(|(target, _)| target == &key_owned)
                {
                    gates.get_done.take().map(|(_, notify)| notify)
                } else {
                    None
                }
            };
            if let Some(notify) = done {
                notify.notify_waiters();
            }
            Ok(found)
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let key_owned = key.to_owned();
        let value = secret.expose().to_owned();
        Box::pin(async move {
            self.entries
                .lock()
                .expect("锁中毒")
                .insert(key_owned.clone(), value);
            let block = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .set_block_after_write
                    .as_ref()
                    .is_some_and(|(target, _, _)| target == &key_owned)
                {
                    gates.set_block_after_write.take()
                } else {
                    None
                }
            };
            if let Some((_, written, release)) = block {
                written.notify_waiters();
                release.notified().await;
            }
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        let key_owned = key.to_owned();
        Box::pin(async move {
            self.entries.lock().expect("锁中毒").remove(&key_owned);
            Ok(())
        })
    }
}

#[tokio::test]
async fn refresh_provider_models_sync_barrier_blocks_keychain_toctou_and_mid_read_mutations() {
    let tmp = temp_dir("t059-toctou");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_raw_http_server(vec![RawMockReply {
        raw_response: json_ok_http_response(
            &json!({ "data": [{ "id": "should-never-be-called" }] }).to_string(),
        ),
        arrived: None,
        gate: None,
    }])
    .await;
    let (new_url, new_reqs) = spawn_raw_http_server(vec![RawMockReply {
        raw_response: json_ok_http_response(
            &json!({ "data": [{ "id": "new-host-unused" }] }).to_string(),
        ),
        arrived: None,
        gate: None,
    }])
    .await;

    // 场景 1（核心跨源 TOCTOU）：save_provider_profile 已写新密钥 sk-new-official，
    // 但尚未落盘更新内存快照期间，并发 refresh_provider_models 必须在写锁屏障处被拦住，
    // 绝不把 sk-new-official 发往 old_url。
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-race",
            "跨源竞态配置",
            old_url.clone(),
            &["m-old"],
            &[],
            Some("sk-old-relay"),
        ))
        .await
        .unwrap();

    let race_key = profile_credential_key("p-race");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let new_url_save = new_url.clone();
    let save_task = tokio::spawn(async move {
        rt_save
            .save_provider_profile(custom_chat_profile_input(
                "p-race",
                "切到新主机",
                new_url_save,
                &["m-old"],
                &[],
                Some("sk-new-official"),
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .expect("save_provider_profile 应已把新密钥写入凭据存储");

    let rt_refresh = Arc::clone(&runtime);
    let refresh_task = tokio::spawn(async move {
        rt_refresh
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-race".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .expect("refresh_provider_models 应已读出新密钥并进入写锁屏障");

    // 给调度器足够时间：若缺少 providers_write_lock 屏障，refresh_task 此刻会穿透并发往 old_url。
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !refresh_task.is_finished(),
        "写锁释放前 refresh_provider_models 必须在同步屏障等待，不得提前发请求"
    );
    assert!(
        old_reqs.lock().unwrap().is_empty(),
        "绝不得把新主机密钥 sk-new-official 发往旧地址 old_url"
    );

    set_release.notify_waiters();
    save_task
        .await
        .unwrap()
        .expect("改源并换密钥保存应成功完成");
    let race_err = refresh_task
        .await
        .unwrap()
        .expect_err("并发改源后的 refresh 必须在发请求前被拦截");
    assert_eq!(race_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(race_err.message, "连接配置在同步期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());

    // 场景 2：get_secret 挂起期间删除配置（分别覆盖读前删除得 None 与读后删除得 Some(key) 两条路径），
    // 放行后均须在发请求前直接报 INVALID_INPUT（固定文案）且零 HTTP 请求。
    for (idx, read_before_wait) in [false, true].into_iter().enumerate() {
        let pid = format!("p-get-del-{idx}");
        runtime
            .save_provider_profile(custom_chat_profile_input(
                &pid,
                "读密钥期删除",
                old_url.clone(),
                &["m-1"],
                &[],
                Some("sk-del-key"),
            ))
            .await
            .unwrap();
        let get_del_entered = Arc::new(Notify::new());
        let get_del_release = Arc::new(Notify::new());
        creds.arm_get_block(
            &profile_credential_key(&pid),
            read_before_wait,
            Arc::clone(&get_del_entered),
            Arc::clone(&get_del_release),
        );
        let rt_del = Arc::clone(&runtime);
        let pid_task = pid.clone();
        let del_task = tokio::spawn(async move {
            rt_del
                .refresh_provider_models(RefreshProviderModelsInput {
                    profile_id: pid_task,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), get_del_entered.notified())
            .await
            .expect("refresh 应进入 get_secret 挂起点");
        runtime
            .delete_provider_profile(DeleteProviderProfileInput { profile_id: pid })
            .await
            .unwrap();
        get_del_release.notify_waiters();
        let del_err = del_task
            .await
            .unwrap()
            .expect_err("读密钥期间配置被删必须在发请求前被拒");
        assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
        assert_eq!(del_err.message, "连接配置在同步期间已变更，请重试");
        assert!(old_reqs.lock().unwrap().is_empty());
    }

    // 场景 3：get_secret 挂起期间同源修改 Anthropic authMode -> 放行后发请求前直接报 INVALID_INPUT，零 HTTP 请求。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-get-auth".into(),
            name: "读密钥期改认证模式".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: old_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-auth-1")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    let get_auth_entered = Arc::new(Notify::new());
    let get_auth_release = Arc::new(Notify::new());
    creds.arm_get_block(
        &profile_credential_key("p-get-auth"),
        true,
        Arc::clone(&get_auth_entered),
        Arc::clone(&get_auth_release),
    );
    let rt_auth = Arc::clone(&runtime);
    let auth_task = tokio::spawn(async move {
        rt_auth
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-get-auth".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_auth_entered.notified())
        .await
        .expect("Anthropic refresh 应进入 get_secret 挂起点");
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p-get-auth".into(),
            name: "读密钥期改认证模式".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: old_url,
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    get_auth_release.notify_waiters();
    let auth_err = auth_task
        .await
        .unwrap()
        .expect_err("读密钥期间修改 authMode 必须在发请求前被拒");
    assert_eq!(auth_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(auth_err.message, "连接配置在同步期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn test_provider_model_probes_three_protocols_enforces_key_boundaries_and_timeout() {
    let tmp = temp_dir("t061-probe-core");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-test-probe",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            creds as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    // 1. 三大协议真实 HTTP SSE 探测成功：验证最小请求体、认证头与不写盘/不改密钥约束。
    let (ant_url, ant_reqs) = spawn_http_server(vec![
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_text("OK"),
            gate: None,
        },
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_text("OK"),
            gate: None,
        },
    ])
    .await;
    let (chat_url, chat_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_chat_sse_text("OK"),
        gate: None,
    }])
    .await;
    let (resp_url, resp_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_responses_sse_text("OK"),
        gate: None,
    }])
    .await;

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-custom".into(),
            name: "Anthropic 网关".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url.clone(),
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-saved-111")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .unwrap();
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "chat-custom".into(),
            name: "Chat 网关".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: chat_url.clone(),
                auth_mode: None,
                include_usage: Some(true),
            }),
            max_output_tokens: None,
            synced_models: vec!["deepseek-chat".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-chat-saved-222")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "resp-custom".into(),
            name: "Responses 网关".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: resp_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-resp-saved-333")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    let providers_before = fs::read_to_string(tmp.config_dir().join("providers.json")).unwrap();
    let set_calls_before = driver.set_calls.load(Ordering::SeqCst);

    // Anthropic（省略 custom.authMode 时自动沿用已存 Bearer）
    let ant_res = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: Some("ant-custom".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
            model: "  claude-sonnet-4-5  ".into(),
        })
        .await
        .expect("Anthropic 连通探测应成功");
    assert_eq!(ant_res.model, "claude-sonnet-4-5");
    {
        let reqs = ant_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/messages"));
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-ant-saved-111")
        );
        let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(body["model"], "claude-sonnet-4-5");
        assert_eq!(body["max_tokens"], 16);
        assert_eq!(body["stream"], true);
        assert!(body.get("thinking").is_none());
    }

    // OpenAI Chat Completions（不发送 max_completion_tokens / max_tokens）
    let chat_res = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: Some("chat-custom".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: chat_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
            model: "deepseek-chat".into(),
        })
        .await
        .expect("OpenAI Chat 连通探测应成功");
    assert_eq!(chat_res.model, "deepseek-chat");
    {
        let reqs = chat_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/chat/completions"));
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-chat-saved-222")
        );
        let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(body["model"], "deepseek-chat");
        assert!(body.get("max_completion_tokens").is_none());
        assert!(body.get("max_tokens").is_none());
    }

    // OpenAI Responses（不发送 max_output_tokens）
    let resp_res = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: Some("resp-custom".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: resp_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
            model: "gpt-5".into(),
        })
        .await
        .expect("OpenAI Responses 连通探测应成功");
    assert_eq!(resp_res.model, "gpt-5");
    {
        let reqs = resp_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.contains("/v1/responses"));
        let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(body["model"], "gpt-5");
        assert!(body.get("max_output_tokens").is_none());
    }

    // 2. 临时 apiKey（无 profileId）：仅用于本次请求，绝不写入钥匙串或磁盘。
    let ephemeral_res = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: Some(SecretString::new("sk-ephemeral-probe-999")),
            model: "claude-opus-4-1".into(),
        })
        .await
        .expect("临时密钥连通探测应成功");
    assert_eq!(ephemeral_res.model, "claude-opus-4-1");
    {
        let reqs = ant_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(
            reqs[1].headers.get("x-api-key").map(String::as_str),
            Some("sk-ephemeral-probe-999")
        );
    }
    assert_eq!(driver.set_calls.load(Ordering::SeqCst), set_calls_before);
    assert_eq!(
        fs::read_to_string(tmp.config_dir().join("providers.json")).unwrap(),
        providers_before
    );

    // 3. 安全与前置校验边界：空模型、跨源复用已存密钥、纯空白密钥、非空控制字符密钥、
    // 无 apiKey 缺 profileId、不存在 profileId、内置预设误带 custom、custom 缺 custom 均零凭据访问与零 HTTP 请求；
    // 不支持列模型的预设（智谱）仍允许探测到达缺密钥检查；钥匙串故障返回 CREDENTIAL_ERROR。
    let get_calls_before_invalid = driver.get_calls.load(Ordering::SeqCst);
    let ant_reqs_before_invalid = ant_reqs.lock().unwrap().len();
    for (label, bad_input) in [
        (
            "空白模型名",
            TestProviderModelInput {
                profile_id: Some("ant-custom".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: ant_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "   ".into(),
            },
        ),
        (
            "跨源复用已存密钥",
            TestProviderModelInput {
                profile_id: Some("ant-custom".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: chat_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "纯空白临时密钥",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: ant_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: Some(SecretString::new("   ")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "非空含控制字符密钥",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: ant_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: Some(SecretString::new("sk-probe\nctrl")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "未传 apiKey 且缺少 profileId",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "不存在的 profileId",
            TestProviderModelInput {
                profile_id: Some("missing-profile-id".into()),
                preset: ProviderPresetIdDto::Anthropic,
                custom: None,
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "内置预设误带 custom",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Anthropic,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: ant_url.clone(),
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: Some(SecretString::new("sk-ant-preset-bad")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
        (
            "custom 预设缺少 custom 配置",
            TestProviderModelInput {
                profile_id: None,
                preset: ProviderPresetIdDto::Custom,
                custom: None,
                api_key: Some(SecretString::new("sk-ant-custom-missing")),
                model: "claude-sonnet-4-5".into(),
            },
        ),
    ] {
        let err = runtime
            .test_provider_model(bad_input)
            .await
            .expect_err(&format!("前置非法用例「{label}」必须被拒"));
        assert_eq!(
            err.code,
            IpcErrorCode::InvalidInput,
            "前置非法用例「{label}」必须返回 INVALID_INPUT"
        );
    }
    assert_eq!(
        driver.get_calls.load(Ordering::SeqCst),
        get_calls_before_invalid,
        "前置非法用例不得触发任何钥匙串读取"
    );
    assert_eq!(
        ant_reqs.lock().unwrap().len(),
        ant_reqs_before_invalid,
        "前置非法用例不得触发任何上游 HTTP 请求"
    );

    // 钥匙串读取故障（FaultDriver）：复用已落盘 providers.json 构造带故障钥匙串驱动的运行时，断言返回 CREDENTIAL_ERROR。
    let fault_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-test-probe-fault",
        Arc::new(FaultDriver::platform_failure()),
    ));
    let fault_runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        fault_creds as Arc<dyn CredentialStore>,
        no_proxy_client(),
    )
    .unwrap();
    let cred_err = fault_runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: Some("ant-custom".into()),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: ant_url.clone(),
                auth_mode: None,
                include_usage: None,
            }),
            api_key: None,
            model: "claude-sonnet-4-5".into(),
        })
        .await
        .expect_err("钥匙串读失败应返回 CREDENTIAL_ERROR");
    assert_eq!(cred_err.code, IpcErrorCode::CredentialError);

    // 不支持列模型的预设（智谱）不被 supports_model_listing 拒绝：无密钥时应进入钥匙串检查并返回 MISSING_API_KEY。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "zhipu-1".into(),
            name: "智谱".into(),
            preset: ProviderPresetIdDto::Zhipu,
            custom: None,
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec!["glm-5.4".into()],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    let zhipu_missing = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: Some("zhipu-1".into()),
            preset: ProviderPresetIdDto::Zhipu,
            custom: None,
            api_key: None,
            model: "glm-5.4".into(),
        })
        .await
        .expect_err("智谱预设缺密钥应报 MISSING_API_KEY 而非拒绝列模型");
    assert_eq!(zhipu_missing.code, IpcErrorCode::MissingApiKey);

    // 4. 上游 HTTP 401 报错脱敏不泄密钥 + HTTP 200 SSE 流内错误携带无前缀密钥精确脱敏 + 空流返回 PROVIDER_ERROR。
    let err_secret = "sk-ant-leak-check-1234567890abcdef";
    let err_body = format!("{{\"error\":{{\"message\":\"invalid key {err_secret}\"}}}}");
    let raw_401 = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        err_body.len(),
        err_body
    );
    let plain_gw_secret = "gw-plain-probe-secret-999";
    let sse_err_body = format!(
        "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"upstream rejected {plain_gw_secret}\"}}}}\n\n"
    );
    let raw_sse_err = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        sse_err_body.len(),
        sse_err_body
    );
    let raw_empty_sse =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_owned();
    let (err_url, _) = spawn_raw_http_server(vec![
        RawMockReply {
            raw_response: raw_401,
            arrived: None,
            gate: None,
        },
        RawMockReply {
            raw_response: raw_sse_err,
            arrived: None,
            gate: None,
        },
        RawMockReply {
            raw_response: raw_empty_sse,
            arrived: None,
            gate: None,
        },
    ])
    .await;

    let auth_fail = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: err_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: Some(SecretString::new(err_secret)),
            model: "claude-sonnet-4-5".into(),
        })
        .await
        .expect_err("401 上游错误应返回 PROVIDER_ERROR");
    assert_eq!(auth_fail.code, IpcErrorCode::ProviderError);
    assert!(
        !auth_fail.message.contains(err_secret),
        "错误信息绝不得泄露密钥原文：{}",
        auth_fail.message
    );

    let sse_fail = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: err_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: Some(SecretString::new(plain_gw_secret)),
            model: "claude-sonnet-4-5".into(),
        })
        .await
        .expect_err("HTTP 200 SSE 错误帧应返回 PROVIDER_ERROR");
    assert_eq!(sse_fail.code, IpcErrorCode::ProviderError);
    assert!(
        !sse_fail.message.contains(plain_gw_secret),
        "SSE 流内错误绝不得泄露无固定前缀的自定义网关密钥原文：{}",
        sse_fail.message
    );
    assert!(
        sse_fail.message.contains("[REDACTED]"),
        "SSE 流内错误应将活跃密钥替换为 [REDACTED]：{}",
        sse_fail.message
    );

    let empty_err = runtime
        .test_provider_model(TestProviderModelInput {
            profile_id: None,
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: err_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            api_key: Some(SecretString::new("sk-ant-empty-stream")),
            model: "claude-sonnet-4-5".into(),
        })
        .await
        .expect_err("空 SSE 流应返回 PROVIDER_ERROR");
    assert_eq!(empty_err.code, IpcErrorCode::ProviderError);

    // 5. 超时自动取消并返回 retryable: true 的 PROVIDER_ERROR；挂起期间不阻塞其他写命令。
    let hang_gate = Arc::new(Notify::new());
    let (hang_url, _) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_chat_sse_text("late"),
        gate: Some(Arc::clone(&hang_gate)),
    }])
    .await;
    let rt_hang = Arc::clone(&runtime);
    let hang_url_task = hang_url.clone();
    let probe_task = tokio::spawn(async move {
        rt_hang
            .test_provider_model_with_timeout(
                TestProviderModelInput {
                    profile_id: None,
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionDto {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: hang_url_task,
                        auth_mode: None,
                        include_usage: None,
                    }),
                    api_key: Some(SecretString::new("sk-hang-test")),
                    model: "deepseek-chat".into(),
                },
                Duration::from_millis(120),
            )
            .await
    });

    // 网络挂起期间并发调用 set_active_model 应立刻完成而不被阻塞。
    tokio::time::timeout(
        Duration::from_secs(1),
        runtime.set_active_model(SetActiveModelInput {
            profile_id: "chat-custom".into(),
            model: "deepseek-chat".into(),
        }),
    )
    .await
    .expect("连通测试网络挂起期间不得阻塞 set_active_model")
    .unwrap();

    let timeout_err = probe_task
        .await
        .unwrap()
        .expect_err("超出探针总超时应返回 PROVIDER_ERROR");
    assert_eq!(timeout_err.code, IpcErrorCode::ProviderError);
    assert!(timeout_err.retryable);
    hang_gate.notify_waiters();
}

#[tokio::test]
async fn test_provider_model_sync_barrier_blocks_keychain_toctou() {
    let tmp = temp_dir("t061-probe-toctou");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply {
        content_type: "text/event-stream",
        body: openai_chat_sse_text("should-not-hit"),
        gate: None,
    }])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![]).await;

    // 场景 1（核心写锁屏障 TOCTOU）：save_provider_profile 已写新密钥 sk-new-secret
    // 但尚持有 providers_write_lock 未落盘更新快照期间，并发 test_provider_model 读出新密钥后
    // 必须阻塞在写锁屏障处，绝不得在写锁释放前穿透向 old_url 发出请求。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "probe-toctou".into(),
            name: "探针并发测试".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: old_url.clone(),
                auth_mode: None,
                include_usage: Some(true),
            }),
            max_output_tokens: None,
            synced_models: vec!["deepseek-chat".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-old-1")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();

    let race_key = profile_credential_key("probe-toctou");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let new_url_save = new_url.clone();
    let save_task = tokio::spawn(async move {
        rt_save
            .save_provider_profile(SaveProviderProfileInput {
                id: "probe-toctou".into(),
                name: "探针并发测试".into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: new_url_save,
                    auth_mode: None,
                    include_usage: Some(true),
                }),
                max_output_tokens: None,
                synced_models: vec!["deepseek-chat".into()],
                custom_models: vec![],
                api_key: Some(SecretString::new("sk-new-secret")),
                clear_api_key: false,
                activate: Some(false),
                preferred_model: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .expect("save_provider_profile 应已把新密钥写入凭据存储并挂起于写锁内");

    let rt_probe = Arc::clone(&runtime);
    let old_url_task = old_url.clone();
    let probe_task = tokio::spawn(async move {
        rt_probe
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("probe-toctou".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: old_url_task,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "deepseek-chat".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .expect("test_provider_model 应已读出新密钥并进入写锁屏障");

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !probe_task.is_finished(),
        "写锁释放前 test_provider_model 必须在同步屏障等待，不得提前发请求"
    );
    assert!(
        old_reqs.lock().unwrap().is_empty(),
        "绝不得把新主机密钥 sk-new-secret 发往旧地址 old_url"
    );

    set_release.notify_waiters();
    save_task
        .await
        .unwrap()
        .expect("改源并换密钥保存应成功完成");
    let err = probe_task
        .await
        .unwrap()
        .expect_err("并发改源后的探测必须在发请求前被写锁屏障拦下");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(err.message, "连接配置在测试期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());

    // 场景 2：get_secret 挂起期间并发删除配置（读前与读后两条路径），均须在发请求前报 INVALID_INPUT 且零 HTTP 请求。
    for (idx, read_before_wait) in [false, true].into_iter().enumerate() {
        let pid = format!("probe-del-{idx}");
        runtime
            .save_provider_profile(custom_chat_profile_input(
                &pid,
                "探针读密钥期删除",
                old_url.clone(),
                &["deepseek-chat"],
                &[],
                Some("sk-probe-del-key"),
            ))
            .await
            .unwrap();
        let get_del_entered = Arc::new(Notify::new());
        let get_del_release = Arc::new(Notify::new());
        creds.arm_get_block(
            &profile_credential_key(&pid),
            read_before_wait,
            Arc::clone(&get_del_entered),
            Arc::clone(&get_del_release),
        );
        let rt_del = Arc::clone(&runtime);
        let pid_task = pid.clone();
        let old_url_del = old_url.clone();
        let del_task = tokio::spawn(async move {
            rt_del
                .test_provider_model(TestProviderModelInput {
                    profile_id: Some(pid_task),
                    preset: ProviderPresetIdDto::Custom,
                    custom: Some(CustomConnectionDto {
                        protocol: ProtocolKindDto::OpenAiChatCompletions,
                        base_url: old_url_del,
                        auth_mode: None,
                        include_usage: None,
                    }),
                    api_key: None,
                    model: "deepseek-chat".into(),
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), get_del_entered.notified())
            .await
            .expect("test_provider_model 应进入 get_secret 挂起点");
        runtime
            .delete_provider_profile(DeleteProviderProfileInput { profile_id: pid })
            .await
            .unwrap();
        get_del_release.notify_waiters();
        let del_err = del_task
            .await
            .unwrap()
            .expect_err("读密钥期间配置被删必须在发请求前被拒");
        assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
        assert_eq!(del_err.message, "连接配置在测试期间已变更，请重试");
        assert!(old_reqs.lock().unwrap().is_empty());
    }

    // 场景 3：get_secret 挂起期间同源修改 Anthropic authMode，必须被完整 ResolvedConnection 比对拦下且零 HTTP 请求。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "probe-auth-mut".into(),
            name: "探针同源改认证模式".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: old_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-probe-auth")),
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    let get_auth_entered = Arc::new(Notify::new());
    let get_auth_release = Arc::new(Notify::new());
    creds.arm_get_block(
        &profile_credential_key("probe-auth-mut"),
        true,
        Arc::clone(&get_auth_entered),
        Arc::clone(&get_auth_release),
    );
    let rt_auth = Arc::clone(&runtime);
    let old_url_auth = old_url.clone();
    let auth_task = tokio::spawn(async move {
        rt_auth
            .test_provider_model(TestProviderModelInput {
                profile_id: Some("probe-auth-mut".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::AnthropicMessages,
                    base_url: old_url_auth,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
                model: "claude-sonnet-4-5".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_auth_entered.notified())
        .await
        .expect("Anthropic 探测应进入 get_secret 挂起点");
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "probe-auth-mut".into(),
            name: "探针同源改认证模式".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: old_url,
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: None,
            clear_api_key: false,
            activate: Some(false),
            preferred_model: None,
        })
        .await
        .unwrap();
    get_auth_release.notify_waiters();
    let auth_err = auth_task
        .await
        .unwrap()
        .expect_err("读密钥期间修改 authMode 必须在发请求前被拒");
    assert_eq!(auth_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(auth_err.message, "连接配置在测试期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorite_and_recent_models_persist_dedup_cap_and_converge_across_mutations() {
    let tmp = temp_dir("model-favorites-recent");
    let driver = Arc::new(MemoryDriver::default());
    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-favorites-recent",
            Arc::clone(&driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap();

    // 1. 兼容加载不含 favoriteModels / recentModels 键的既有 providers.json，不丢失已存服务商。
    fs::create_dir_all(tmp.config_dir()).unwrap();
    fs::write(
        tmp.providers_path(),
        serde_json::to_string_pretty(&json!({
            "activeProfileId": "ant-1",
            "activeModel": "claude-sonnet-4-5",
            "profiles": [{
                "id": "ant-1",
                "name": "Anthropic 官方",
                "preset": "anthropic",
                "syncedModels": ["claude-sonnet-4-5", "claude-opus-4-1"],
                "customModels": []
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let legacy_loaded = load_provider_store_or_default(&tmp.providers_path());
    assert_eq!(legacy_loaded.profiles.len(), 1);
    assert!(legacy_loaded.favorite_models.is_empty());
    assert!(legacy_loaded.recent_models.is_empty());

    // 2. 通过运行时保存多组配置并验证收藏、幂等追加/取消、非法输入拒绝不写盘；
    //    仅切换选中模型绝不记入最近使用，只有实际发起会话轮次（send_message）才记录并按上限 10 个 LRU 淘汰。
    let models_many: Vec<String> = (1..=12).map(|i| format!("model-{i:02}")).collect();
    let model_refs: Vec<&str> = models_many.iter().map(String::as_str).collect();
    let mut sse_replies: Vec<MockReply> = (0..13)
        .map(|i| MockReply {
            content_type: "text/event-stream",
            body: openai_chat_sse_text(&format!("ok-{i}")),
            gate: None,
        })
        .collect();
    sse_replies.push(MockReply {
        content_type: "text/event-stream",
        body: anthropic_sse_text("ant-ok"),
        gate: None,
    });
    let (mock_url, _) = spawn_http_server(sse_replies).await;

    let saved_ant = runtime
        .save_provider_profile(preset_profile_input(
            "ant-1",
            "Anthropic 官方",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5", "claude-opus-4-1"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        saved_ant.recent_models.is_empty(),
        "仅保存并激活配置不得写入最近使用"
    );

    let mut oa_input =
        custom_chat_profile_input("oa-1", "OpenAI 网关", mock_url, &model_refs, &[], None);
    oa_input.activate = Some(false);
    runtime.save_provider_profile(oa_input).await.unwrap();

    // 未配置密钥时 send_message 前置校验失败，也不得写入最近使用。
    let (ch_fail, _) = capture_channel();
    let missing_err = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "缺密钥发送".into(),
                workspace_root: None,
            },
            ch_fail,
        )
        .await
        .expect_err("缺密钥应拒登");
    assert_eq!(missing_err.code, IpcErrorCode::MissingApiKey);
    assert!(runtime.get_runtime_status().await.recent_models.is_empty());

    let f1 = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        })
        .await
        .unwrap();
    let f2 = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "oa-1".into(),
            model: "model-03".into(),
            favorite: true,
        })
        .await
        .unwrap();
    let f2_dup = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        })
        .await
        .unwrap();
    assert_eq!(f1.favorite_models.len(), 1);
    assert_eq!(
        f2.favorite_models,
        vec![
            ModelRefDto {
                profile_id: "ant-1".into(),
                model: "claude-opus-4-1".into(),
            },
            ModelRefDto {
                profile_id: "oa-1".into(),
                model: "model-03".into(),
            },
        ]
    );
    assert_eq!(f2_dup.favorite_models, f2.favorite_models);

    let disk_before_err = fs::read_to_string(tmp.providers_path()).unwrap();
    for bad in [
        SetModelFavoriteInput {
            profile_id: "missing-prof".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        },
        SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "ghost-model".into(),
            favorite: true,
        },
    ] {
        let err = runtime
            .set_model_favorite(bad)
            .await
            .expect_err("非法收藏入参必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before_err
    );

    // 仅调用 set_active_model 切来切去不得产生最近使用记录。
    let switched_only = runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "oa-1".into(),
            model: "model-01".into(),
        })
        .await
        .unwrap();
    assert!(
        switched_only.recent_models.is_empty(),
        "仅选择模型未发起对话不得计入最近使用"
    );

    // 为 oa-1 配置密钥，随后依次实际用 12 个模型发送消息：上限 10 个，最久未用的 model-01 / model-02 被 LRU 淘汰。
    let mut oa_with_key = custom_chat_profile_input(
        "oa-1",
        "OpenAI 网关",
        runtime
            .get_runtime_status()
            .await
            .profiles
            .into_iter()
            .find(|p| p.id == "oa-1")
            .unwrap()
            .base_url,
        &model_refs,
        &[],
        Some("sk-recent-key"),
    );
    oa_with_key.activate = Some(true);
    runtime.save_provider_profile(oa_with_key).await.unwrap();

    for model in &models_many {
        runtime
            .set_active_model(SetActiveModelInput {
                profile_id: "oa-1".into(),
                model: model.clone(),
            })
            .await
            .unwrap();
        let (ch, _) = capture_channel();
        let (_ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: format!("使用 {model}"),
                    workspace_root: None,
                },
                ch,
            )
            .await
            .unwrap();
        handle.await.unwrap();
    }
    let latest_status = runtime.get_runtime_status().await;
    assert_eq!(MAX_RECENT_MODELS, 10);
    assert_eq!(latest_status.recent_models.len(), MAX_RECENT_MODELS);
    assert_eq!(latest_status.recent_models[0].model, "model-12");
    assert_eq!(
        latest_status.recent_models[MAX_RECENT_MODELS - 1].model,
        "model-03"
    );

    // 再次实际使用已存在的 model-05：去重置顶到队首，不重复、总数仍为 10。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "oa-1".into(),
            model: "model-05".into(),
        })
        .await
        .unwrap();
    let (ch_promote, _) = capture_channel();
    let (_ack, h_promote) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "再次使用 model-05".into(),
                workspace_root: None,
            },
            ch_promote,
        )
        .await
        .unwrap();
    h_promote.await.unwrap();

    let promoted = runtime.get_runtime_status().await;
    assert_eq!(promoted.recent_models.len(), MAX_RECENT_MODELS);
    assert_eq!(promoted.recent_models[0].model, "model-05");
    assert_eq!(promoted.recent_models[1].model, "model-12");
    assert_eq!(
        promoted
            .recent_models
            .iter()
            .filter(|item| item.model == "model-05")
            .count(),
        1
    );

    let unfav = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "oa-1".into(),
            model: "model-03".into(),
            favorite: false,
        })
        .await
        .unwrap();
    assert_eq!(
        unfav.favorite_models,
        vec![ModelRefDto {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
        }]
    );

    let after_edit = runtime
        .save_provider_profile(preset_profile_input(
            "ant-1",
            "Anthropic 官方",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(
        after_edit.favorite_models.is_empty(),
        "移除模型后对应收藏应自动收敛清理"
    );

    let after_delete = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "oa-1".into(),
        })
        .await
        .unwrap();
    assert!(
        after_delete
            .recent_models
            .iter()
            .all(|item| item.profile_id != "oa-1"),
        "删除服务商后对应最近使用记录应自动清理"
    );

    let reloaded = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(KeychainCredentialStore::with_driver(
            "zach-agent-favorites-recent",
            Arc::clone(&driver) as Arc<dyn KeychainDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap()
    .get_runtime_status()
    .await;
    assert_eq!(reloaded.favorite_models, after_delete.favorite_models);
    assert_eq!(reloaded.recent_models, after_delete.recent_models);
}

/// T-068 A6：`get_terminal_shells` / `set_terminal_shell` 校验、持久化、保留其他字段、
/// 生效 kind 变化清空会话规则（切回不恢复、不变不清空）与卸载回退自动（含下一轮装配）。
#[tokio::test]
async fn terminal_shell_preference_validation_persistence_approval_clearing_and_fallback() {
    let tmp = temp_dir("terminal-shell-a6");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let probe = Arc::new(MockShellProbe::windows_all());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t068-a6",
        Arc::clone(&driver) as Arc<dyn KeychainDriver>,
    ));

    let (base_url, recorded_reqs) = spawn_http_server(vec![
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_text("fallback turn ok"),
            gate: None,
        },
        MockReply {
            content_type: "text/event-stream",
            body: anthropic_sse_text("auto turn ok"),
            gate: None,
        },
    ])
    .await;

    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_shell_probe(Arc::clone(&probe) as Arc<dyn tool_terminal::ShellProbe>);
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-shell".into(),
            name: "Anthropic Shell".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-shell-key")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .unwrap();

    // 1. 初始自动状态：Windows 依次列出 pwsh、windowsPowerShell、gitBash，effective 为 pwsh。
    let initial = runtime.get_terminal_shells().await.unwrap();
    assert_eq!(initial.selected, None);
    assert!(!initial.selected_unavailable);
    assert_eq!(
        initial.options.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![
            TerminalShellKindDto::Pwsh,
            TerminalShellKindDto::WindowsPowerShell,
            TerminalShellKindDto::GitBash,
        ]
    );
    assert!(
        initial
            .options
            .iter()
            .all(|o| o.available && o.path.is_some())
    );
    let eff = initial.effective.as_ref().expect("应解析到 pwsh");
    assert_eq!(eff.id, TerminalShellKindDto::Pwsh);
    assert_eq!(eff.syntax, TerminalShellSyntaxDto::PowerShell);
    assert_eq!(eff.path.as_deref(), Some(MOCK_WIN_PWSH));

    // 为两个会话预置 Pwsh 下的 git status 安全前缀规则，供后续验证清空边界。
    let grant_pwsh = |sess: &str| {
        let _ = runtime.session_approvals().insert_grant(
            sess,
            &canonical_ws,
            SessionAlwaysGrant::CommandTool {
                tool_name: "terminal_exec".into(),
                shell: tool_terminal::ShellKind::Pwsh,
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: Vec::new(),
            },
        );
    };
    grant_pwsh("sess-a");
    grant_pwsh("sess-b");
    assert!(runtime.session_approvals().has_any_for_session("sess-a"));
    assert!(runtime.session_approvals().has_any_for_session("sess-b"));

    // 2. 跨平台 id（bash/zsh）返回 INVALID_INPUT，不写 settings.json，不清空规则。
    for cross in [
        TerminalShellPreferenceDto::Bash,
        TerminalShellPreferenceDto::Zsh,
    ] {
        let err = runtime
            .set_terminal_shell(SetTerminalShellInput { shell: Some(cross) })
            .await
            .expect_err("Windows 上选 Unix shell 必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert!(
        !tmp.settings_path().exists(),
        "非法选择不得写盘 settings.json"
    );
    assert!(runtime.session_approvals().has_any_for_session("sess-a"));
    assert!(runtime.session_approvals().has_any_for_session("sess-b"));

    // 3. 生效 kind 不变（Auto->Pwsh 显式设为 Pwsh）：写盘成功但不清空会话规则。
    let explicit_pwsh = runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Pwsh),
        })
        .await
        .expect("选择可用 pwsh 应成功");
    assert_eq!(explicit_pwsh, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(
        explicit_pwsh.selected,
        Some(TerminalShellPreferenceDto::Pwsh)
    );
    assert!(
        runtime.session_approvals().has_any_for_session("sess-a"),
        "生效 kind 未变（Pwsh -> Pwsh）不得清空会话规则"
    );
    assert!(runtime.session_approvals().has_any_for_session("sess-b"));

    // 4. 不可用 id 返回 INVALID_INPUT 且不写盘、不清规则。
    probe.set_files(&[MOCK_WIN_PWSH, MOCK_WIN_PS51]);
    let disk_before_unavail = fs::read_to_string(tmp.settings_path()).unwrap();
    let err_unavail = runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .expect_err("未检测到 Git Bash 时必须返回 INVALID_INPUT");
    assert_eq!(err_unavail.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        disk_before_unavail
    );
    assert!(runtime.session_approvals().has_any_for_session("sess-a"));

    // 5. 恢复 Git Bash 可用 -> 切换到 gitBash：写盘成功，生效 kind 变化（Pwsh -> GitBash），全部会话规则被清空；
    //    随后再切回 pwsh，规则依然为空（不会恢复）。
    probe.set_files(&[
        MOCK_WIN_PWSH,
        MOCK_WIN_PS51,
        MOCK_WIN_GIT_BIN_BASH,
        super::common::MOCK_WIN_GIT_USR_BASH,
    ]);
    let switched = runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .expect("切换到可用 Git Bash 应成功");
    assert_eq!(switched, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(switched.selected, Some(TerminalShellPreferenceDto::GitBash));
    assert!(!switched.selected_unavailable);
    assert_eq!(
        switched
            .effective
            .as_ref()
            .map(|e| (e.id, e.syntax, e.path.as_deref())),
        Some((
            TerminalShellKindDto::GitBash,
            TerminalShellSyntaxDto::Posix,
            Some(MOCK_WIN_GIT_BIN_BASH),
        ))
    );
    assert!(
        !runtime.session_approvals().has_any_for_session("sess-a"),
        "生效 kind 改变后必须清空全部会话规则"
    );
    assert!(!runtime.session_approvals().has_any_for_session("sess-b"));

    // 切回 pwsh 后旧规则不会复活。
    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Pwsh),
        })
        .await
        .unwrap();
    assert!(!runtime.session_approvals().has_any_for_session("sess-a"));

    // 6. 切回 gitBash，再调用 set_max_steps 与 set_reasoning_effort，验证 settings.json 保留 terminalShell。
    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(40),
        })
        .await
        .unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .unwrap();
    let disk_json: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_json["terminalShell"], "gitBash");
    assert_eq!(disk_json["maxSteps"], 40);
    assert_eq!(disk_json["reasoningEffort"], "high");

    // 7. 模拟 Git Bash 被卸载：get_terminal_shells 报 selectedUnavailable: true 且回退 pwsh，
    //    settings.json 不被改写；下一轮发消息装配按自动解析（PowerShell 7）。
    probe.set_files(&[MOCK_WIN_PWSH, MOCK_WIN_PS51]);
    let after_uninstall = runtime.get_terminal_shells().await.unwrap();
    assert_eq!(
        after_uninstall.selected,
        Some(TerminalShellPreferenceDto::GitBash)
    );
    assert!(after_uninstall.selected_unavailable);
    assert_eq!(
        after_uninstall.effective.as_ref().map(|e| e.id),
        Some(TerminalShellKindDto::Pwsh)
    );
    let disk_after_read: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(
        disk_after_read["terminalShell"], "gitBash",
        "回退不得改写 settings.json"
    );

    let (ch_fb, _rx_fb) = capture_channel();
    let (_ack_fb, handle_fb) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "卸载回退自动测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_fb,
        )
        .await
        .unwrap();
    handle_fb.await.unwrap();
    {
        let reqs = recorded_reqs.lock().unwrap();
        let req_body: Value = serde_json::from_str(&reqs[0].body).unwrap();
        let term_desc = req_body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "terminal_exec")
            .and_then(|t| t["description"].as_str())
            .expect("回退自动后仍应装配 terminal_exec");
        assert!(
            term_desc.contains("PowerShell 7"),
            "已选不可用时下一轮必须按自动解析装配 PowerShell 7：{term_desc}"
        );
    }

    // 8. 偏好 gitBash（已卸载、回退 Pwsh）改为自动（null）：生效 kind 仍为 Pwsh -> 不清空会话规则，且 null 落盘。
    grant_pwsh("sess-keep");
    let reset_auto = runtime
        .set_terminal_shell(SetTerminalShellInput { shell: None })
        .await
        .expect("shell: null 恢复自动必须总是允许");
    assert_eq!(reset_auto, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(reset_auto.selected, None);
    assert!(!reset_auto.selected_unavailable);
    assert_eq!(
        reset_auto.effective.as_ref().map(|e| e.id),
        Some(TerminalShellKindDto::Pwsh)
    );
    assert!(
        runtime.session_approvals().has_any_for_session("sess-keep"),
        "回退 Pwsh 改为自动（仍为 Pwsh）时生效 kind 未变，不得清空规则"
    );
    let disk_auto: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_auto["terminalShell"], Value::Null);

    // 偏好为 null 时下一轮装配与自动一致。
    let (ch_auto, _rx_auto) = capture_channel();
    let (_ack_auto, handle_auto) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "自动偏好测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch_auto,
        )
        .await
        .unwrap();
    handle_auto.await.unwrap();
    {
        let reqs = recorded_reqs.lock().unwrap();
        let req_body: Value = serde_json::from_str(&reqs[1].body).unwrap();
        let term_desc = req_body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "terminal_exec")
            .and_then(|t| t["description"].as_str())
            .expect("偏好为 null 时应装配 terminal_exec");
        assert!(term_desc.contains("PowerShell 7"), "{term_desc}");
    }

    // 9. Unix 平台探测：/etc/shells 含 bash、zsh、fish -> options 仅 bash、zsh；自动为 /bin/sh；拒绝 Windows id。
    let unix_tmp = temp_dir("terminal-shell-unix-a6");
    let unix_probe = Arc::new(MockShellProbe::unix_with_etc_shells(
        "/bin/sh\n/bin/bash\n/usr/bin/zsh\n/usr/bin/fish\n",
        &["/bin/bash", "/usr/bin/zsh", "/usr/bin/fish"],
    ));
    let unix_creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-t068-unix-a6",
        Arc::new(MemoryDriver::default()),
    ));
    let unix_runtime =
        ChatRuntime::with_components(unix_tmp.config_dir(), unix_creds, no_proxy_client())
            .unwrap()
            .with_shell_probe(unix_probe);
    let unix_initial = unix_runtime.get_terminal_shells().await.unwrap();
    assert_eq!(unix_initial.selected, None);
    assert!(!unix_initial.selected_unavailable);
    assert_eq!(
        unix_initial
            .options
            .iter()
            .map(|o| o.id)
            .collect::<Vec<_>>(),
        vec![TerminalShellKindDto::Bash, TerminalShellKindDto::Zsh]
    );
    assert_eq!(
        unix_initial
            .effective
            .as_ref()
            .map(|e| (e.id, e.path.as_deref())),
        Some((TerminalShellKindDto::Sh, Some("/bin/sh")))
    );
    let err_win_on_unix = unix_runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Pwsh),
        })
        .await
        .expect_err("Unix 上选 pwsh 必须返回 INVALID_INPUT");
    assert_eq!(err_win_on_unix.code, IpcErrorCode::InvalidInput);
    let unix_bash = unix_runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Bash),
        })
        .await
        .expect("Unix 上选可用 bash 应成功");
    assert_eq!(unix_bash.selected, Some(TerminalShellPreferenceDto::Bash));
    assert_eq!(
        unix_bash
            .effective
            .as_ref()
            .map(|e| (e.id, e.path.as_deref())),
        Some((TerminalShellKindDto::Bash, Some("/bin/bash")))
    );
}
