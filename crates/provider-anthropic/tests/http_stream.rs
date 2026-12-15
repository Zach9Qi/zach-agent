//! Anthropic Messages 协议专有端点、认证模式、缓存断点、推理参数、SSE 终态与运行时工具回合集成测试。
//!
//! 通用 HTTP 重试、退避、取消、有界错误体、401 脱敏与超窗不重试已在 `provider-common/tests/http_stream.rs` 覆盖。

use std::sync::Arc;

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, ContentBlock, CoreError, CredentialStore, Message,
    ModelProvider, ModelRequest, ProtocolKind, ProviderRecoveryAction, ReasoningConfig,
    ReasoningEffort, ReasoningOpaque, ResponseAccumulator, Role, RunOutcome, StopReason,
    SystemPrompt, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolResultContent,
    TurnRequest,
};
use provider_anthropic::{ANTHROPIC_VERSION, AnthropicConfig, AnthropicProvider, AuthMode};
use provider_common::test_support::{
    MemoryCredentials, MockReply, expect_stream_err, next_event, no_proxy_client,
    spawn_http_server, spawn_sse_server,
};
use serde_json::{Value, json};

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-4-5-20250929".into(),
        system: Some(SystemPrompt::from_plain("你是桌面开发助手")),
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "请检查工作区配置".into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Thinking {
                    text: "异协议推理应过滤".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_foreign".into(),
                        item_id: None,
                    }),
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "顺便输出中文摘要".into(),
                }],
            },
        ],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

fn minimal_ok_sse() -> &'static str {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ok\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":40,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"重试成功\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
}

#[tokio::test]
async fn stream_happy_path_verifies_headers_body_auth_modes_and_chunked_utf8_sse() {
    let fixture = include_str!("fixtures/thinking_tool_use_stream.sse");
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::ChunkedBytes {
            content_type: "text/event-stream",
            body: fixture.replace('\n', "\r\n").into_bytes(),
            chunk_size: 7,
        },
        MockReply::ChunkedBytes {
            content_type: "text/event-stream",
            body: minimal_ok_sse().as_bytes().to_vec(),
            chunk_size: 7,
        },
    ])
    .await;

    // 1. 默认 ApiKey 模式 + extra_headers + 尾部斜杠 base_url
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("{base_url}/"),
            extra_headers: vec![(
                "anthropic-beta".into(),
                "interleaved-thinking-2025-05-14".into(),
            )],
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-test-key-001"),
        no_proxy_client(),
    );
    assert_eq!(provider.id(), "anthropic");
    assert_eq!(provider.protocol(), ProtocolKind::AnthropicMessages);

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("流式建连应成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        acc.push(&item.expect("合法流事件不应出错"))
            .expect("ResponseAccumulator 推入失败");
    }
    let response = acc.finish().expect("ResponseAccumulator 收敛失败");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1500);
    assert_eq!(response.usage.output_tokens, 96);
    assert_eq!(response.usage.cache_read_tokens, Some(1000));
    assert_eq!(response.usage.cache_creation_tokens, Some(180));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. Bearer 认证模式
    let bearer_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url,
            credential_key: "gateway".into(),
            auth_mode: AuthMode::Bearer,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut bearer_stream = bearer_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("Bearer 模式建连应成功");
    let mut acc2 = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut bearer_stream).await {
        acc2.push(&item.expect("事件不应报错")).expect("推入失败");
    }
    let resp2 = acc2.finish().expect("收敛失败");
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(resp2.usage.input_tokens, 50);

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/messages HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-test-key-001")
    );
    assert_eq!(
        reqs[0].headers.get("anthropic-version").map(String::as_str),
        Some(ANTHROPIC_VERSION)
    );
    assert_eq!(
        reqs[0].headers.get("anthropic-beta").map(String::as_str),
        Some("interleaved-thinking-2025-05-14")
    );
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("请求体应为 JSON");
    assert_eq!(body0["stream"], true);
    assert_eq!(body0["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(
        body0["system"],
        json!([{
            "type": "text",
            "text": "你是桌面开发助手",
            "cache_control": { "type": "ephemeral" }
        }])
    );
    assert_eq!(
        body0["messages"].as_array().expect("messages").len(),
        1,
        "中间变空的 Assistant 跳过后两侧 User 应合并为 1 条"
    );

    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    assert!(!reqs[1].headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn() {
    struct EchoTool;
    impl Tool for EchoTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "inspect_screen".into(),
                description: "读取配置".into(),
                input_schema: json!({"type": "object"}),
                strict: None,
            }
        }

        fn execute(
            &self,
            call: ToolCallContext,
            _cancel: agent_core::CancelToken,
            _progress: agent_core::ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(async move {
                Ok(ToolOutput {
                    content: vec![ToolResultContent::Text(format!(
                        "已读取 {}",
                        call.arguments["path"].as_str().unwrap_or("")
                    ))],
                    is_error: false,
                    display_text: None,
                })
            })
        }
    }

    let step0 = include_str!("fixtures/thinking_tool_use_stream.sse").to_owned();
    let step1 = minimal_ok_sse().to_owned();
    let (base_url, _) = spawn_sse_server(vec![step0, step1]).await;

    let provider = Arc::new(AnthropicProvider::with_client(
        AnthropicConfig {
            base_url,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-rt-test"),
        no_proxy_client(),
    ));
    let runtime = AgentRuntime::new(provider).with_tools(vec![Arc::new(EchoTool)]);
    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_rt",
                "claude-sonnet-4-5-20250929",
                vec![Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "检查配置".into(),
                    }],
                }],
            ),
            CancelSource::new().token(),
        )
        .await
        .expect("AgentRuntime 驱动 Anthropic 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1550);
    assert_eq!(result.usage.output_tokens, 102);
}

#[tokio::test]
async fn mid_stream_disconnect_returns_error_without_silent_retry() {
    let partial = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_drop\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半截\"}}\n\n",
    );
    let (base_url, reqs) = spawn_http_server(vec![MockReply::sse(partial)]).await;

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url,
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-disconnect"),
        no_proxy_client(),
    );

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    let mut saw_error = None;
    while let Some(item) = next_event(&mut stream).await {
        if let Err(err) = item {
            saw_error = Some(err);
            break;
        }
    }
    assert!(matches!(
        saw_error.expect("未发送 message_stop 断连必须返回错误"),
        CoreError::Provider {
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        }
    ));
    assert_eq!(reqs.lock().unwrap().len(), 1, "首包后断连不得静默重试");
}

#[test]
fn anthropic_src_contains_no_legacy_budget_tokens() {
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&src_dir).expect("读取 provider-anthropic/src 失败") {
        let path = entry.expect("读取目录项失败").path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("读取源码失败");
        assert!(
            !content.contains("budget_tokens"),
            "{} 不得再出现已废弃的 budget_tokens",
            path.display()
        );
    }
}

#[tokio::test]
async fn unsupported_effort_http_400_returns_provider_error_without_retry() {
    let err_json = r#"{"type":"error","error":{"type":"invalid_request_error","message":"This model does not support effort level xhigh"}}"#;
    let (base_url, reqs) = spawn_http_server(vec![MockReply::error(400, err_json)]).await;

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url,
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-effort-400"),
        no_proxy_client(),
    );

    let mut req = sample_request();
    req.reasoning = Some(ReasoningConfig {
        effort: ReasoningEffort::XHigh,
    });
    let err = expect_stream_err(
        provider.stream(req, CancelSource::new().token()).await,
        "上游 400 必须返回 Provider 错误",
    );
    match err {
        CoreError::Provider {
            code,
            message,
            recovery,
            status_code,
            ..
        } => {
            assert_eq!(status_code, Some(400));
            assert_eq!(recovery, ProviderRecoveryAction::Fatal);
            assert_eq!(code.as_deref(), Some("invalid_request_error"));
            assert!(message.contains("does not support effort level xhigh"));
        }
        other => panic!("预期 Provider 错误，实际：{other:?}"),
    }
    let guard = reqs.lock().unwrap();
    assert_eq!(guard.len(), 1, "上游 400 不得自动降档重试");
    let body = guard[0].body_json();
    assert_eq!(body["output_config"]["effort"], "xhigh");
    assert_eq!(body["thinking"]["type"], "adaptive");
}

#[tokio::test]
async fn blank_base_url_fails_fast_without_reading_credentials() {
    let creds = MemoryCredentials::with_key("anthropic", "sk-ant-unused");
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: "   ".into(),
            ..AnthropicConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "空白 base_url 必须快速返回 InvalidInput",
    );
    assert!(matches!(err, CoreError::InvalidInput { .. }));
    assert_eq!(creds.read_count(), 0, "空白 base_url 不得触发凭据读取");
}

#[tokio::test]
async fn post_200_sse_error_redacts_api_key_and_bearer_secrets() {
    let api_key_secret = "gw-anthropic-apikey-opaque-77";
    let bearer_secret = "gw-anthropic-bearer-opaque-88";
    let sse1 = format!(
        "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"bad x-api-key value {api_key_secret}\"}}}}\n\n"
    );
    let sse2 = format!(
        "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"bad gateway key {bearer_secret}\"}}}}\n\n"
    );
    let (base_url, _) = spawn_sse_server(vec![sse1, sse2]).await;

    for (auth_mode, key, secret) in [
        (AuthMode::ApiKey, "gw-api", api_key_secret),
        (AuthMode::Bearer, "gw-bearer", bearer_secret),
    ] {
        let provider = AnthropicProvider::with_client(
            AnthropicConfig {
                base_url: base_url.clone(),
                credential_key: key.into(),
                auth_mode,
                ..AnthropicConfig::default()
            },
            MemoryCredentials::with_key(key, secret),
            no_proxy_client(),
        );
        let mut s = provider
            .stream(sample_request(), CancelSource::new().token())
            .await
            .expect("建连应成功");
        let mut found = None;
        while let Some(item) = next_event(&mut s).await {
            if let Err(err) = item {
                found = Some(err);
                break;
            }
        }
        let err = found.expect("必须产出流内错误");
        assert!(!format!("{err}").contains(secret));
        assert!(!format!("{err:?}").contains(secret));
        assert!(format!("{err}").contains("[REDACTED]"));
    }
}
