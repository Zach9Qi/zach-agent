//! OpenAI Responses 协议专有端点、有状态字段、推理往返、`response.failed`/断流与运行时工具回合集成测试。
//!
//! 通用 HTTP 重试、退避、取消、有界错误体、401 脱敏与传输错误已在 `provider-common/tests/http_stream.rs` 覆盖。

use std::sync::Arc;

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, ContentBlock, CoreError, CredentialStore, Message,
    ModelProvider, ModelRequest, ProtocolKind, ProviderRecoveryAction, ReasoningConfig,
    ReasoningEffort, ReasoningOpaque, ResponseAccumulator, Role, RunOutcome, StopReason,
    SystemPrompt, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolResultContent,
    TurnRequest,
};
use provider_common::test_support::{
    MemoryCredentials, MockReply, expect_stream_err, next_event, no_proxy_client,
    spawn_http_server, spawn_sse_server,
};
use provider_openai_responses::{OpenAiResponsesConfig, OpenAiResponsesProvider};
use serde_json::{Value, json};

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "o4-mini-2025-04-16".into(),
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
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_foreign".into(),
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
        max_tokens: Some(1024),
        temperature: None,
        stop_sequences: vec![],
        reasoning: Some(ReasoningConfig {
            effort: ReasoningEffort::Medium,
        }),
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

fn minimal_ok_sse() -> &'static str {
    concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_ok\",\"model\":\"o4-mini-2025-04-16\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_ok\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"全部检查完成。\"}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"全部检查完成。\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_ok\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"全部检查完成。\"}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"model\":\"o4-mini-2025-04-16\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_ok\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"全部检查完成。\"}]}],\"usage\":{\"input_tokens\":120,\"output_tokens\":16,\"total_tokens\":136}}}\n\n",
    )
}

#[tokio::test]
async fn stream_happy_path_verifies_headers_body_stateful_options_and_chunked_utf8_sse() {
    let fixture = include_str!("fixtures/reasoning_redacted_tool_stream.sse");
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

    // 1. 默认无状态配置 + extra_headers + 尾部斜杠 base_url
    let provider = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url: format!("{base_url}/"),
            extra_headers: vec![("X-Gateway-Tenant".into(), "team-alpha".into())],
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-test-key-001"),
        no_proxy_client(),
    );
    assert_eq!(provider.id(), "openai-responses");
    assert_eq!(provider.protocol(), ProtocolKind::OpenAiResponses);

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
    assert_eq!(response.usage.input_tokens, 1800);
    assert_eq!(response.usage.output_tokens, 240);
    assert_eq!(response.usage.cache_read_tokens, Some(1200));
    assert_eq!(response.usage.reasoning_tokens, Some(150));
    assert_eq!(response.usage.total_tokens, Some(2040));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));
    assert!(json_text.contains("gAAAAAB_enc_summary_01"));
    assert!(json_text.contains("gAAAAAB_enc_redacted_02"));

    // 2. 显式有状态配置：store: Some(true) + previous_response_id
    let stateful_provider = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            provider_id: "stateful-resp".into(),
            base_url,
            credential_key: "gateway".into(),
            store: Some(true),
            previous_response_id: Some("resp_prev_77".into()),
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut stateful_stream = stateful_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("有状态建连应成功");
    let mut acc2 = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stateful_stream).await {
        acc2.push(&item.expect("事件不应报错")).expect("推入失败");
    }
    let resp2 = acc2.finish().expect("收敛失败");
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(resp2.usage.input_tokens, 120);

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/responses HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-proj-test-key-001")
    );
    assert_eq!(
        reqs[0].headers.get("x-gateway-tenant").map(String::as_str),
        Some("team-alpha")
    );
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("请求体应为 JSON");
    assert_eq!(body0["stream"], true);
    assert_eq!(body0["store"], false);
    assert_eq!(body0["instructions"], "你是桌面开发助手");
    assert_eq!(body0["max_output_tokens"], 1024);
    assert_eq!(
        body0["reasoning"],
        json!({ "effort": "medium", "summary": "auto" })
    );
    assert_eq!(body0["include"], json!(["reasoning.encrypted_content"]));
    assert!(body0.get("previous_response_id").is_none());
    assert_eq!(body0["input"].as_array().expect("input").len(), 2);

    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    let body1: Value = serde_json::from_str(&reqs[1].body).expect("请求体应为 JSON");
    assert_eq!(body1["store"], true);
    assert_eq!(body1["previous_response_id"], "resp_prev_77");
}

struct ReadFileTool;

impl Tool for ReadFileTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "read_file".into(),
            description: "读取配置".into(),
            input_schema: json!({"type": "object"}),
            strict: Some(true),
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

struct GetStatusTool;

impl Tool for GetStatusTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "get_status".into(),
            description: "获取状态".into(),
            input_schema: json!({"type": "object"}),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: agent_core::CancelToken,
        _progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async move {
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("运行正常".into())],
                is_error: false,
                display_text: None,
            })
        })
    }
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn_with_reasoning_roundtrip() {
    let step0 = include_str!("fixtures/reasoning_redacted_tool_stream.sse").to_owned();
    let step1 = minimal_ok_sse().to_owned();
    let (base_url, recorded) = spawn_sse_server(vec![step0, step1]).await;

    let provider = Arc::new(OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url,
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-rt-test"),
        no_proxy_client(),
    ));
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::new(ReadFileTool), Arc::new(GetStatusTool)]);

    let mut turn = TurnRequest::new(
        "sess_rt",
        "o4-mini-2025-04-16",
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "检查配置与状态".into(),
            }],
        }],
    );
    turn.reasoning = Some(ReasoningConfig {
        effort: ReasoningEffort::High,
    });

    let result = runtime
        .run_turn(turn, CancelSource::new().token())
        .await
        .expect("AgentRuntime 驱动 OpenAI Responses 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1920);
    assert_eq!(result.usage.output_tokens, 256);

    // 校验第二轮请求：完整回传 reasoning item、RedactedThinking、function_call 与 function_call_output
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let second_body = reqs[1].body_json();
    assert_eq!(second_body["store"], false);
    assert_eq!(
        second_body["include"],
        json!(["reasoning.encrypted_content"])
    );
    let items = second_body["input"].as_array().expect("input 应为数组");
    assert_eq!(items.len(), 8, "items={items:#?}");
    assert_eq!(
        items[1],
        json!({
            "type": "reasoning",
            "id": "rs_01summary",
            "summary": [{ "type": "summary_text", "text": "先分析目录结构，再读取配置文件并列出状态。" }],
            "encrypted_content": "gAAAAAB_enc_summary_01"
        })
    );
    assert_eq!(
        items[2],
        json!({
            "type": "reasoning",
            "id": "rs_02redacted",
            "summary": [],
            "encrypted_content": "gAAAAAB_enc_redacted_02"
        })
    );
    assert_eq!(
        items[3],
        json!({
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": "我来检查工作区配置。" }]
        })
    );
    assert_eq!(
        items[4],
        json!({
            "type": "function_call",
            "call_id": "call_01read",
            "name": "read_file",
            "arguments": "{\"path\":\"配置/设置.json\"}"
        })
    );
    assert_eq!(
        items[5],
        json!({
            "type": "function_call",
            "call_id": "call_02noop",
            "name": "get_status",
            "arguments": "{}"
        })
    );
    assert_eq!(
        items[6],
        json!({
            "type": "function_call_output",
            "call_id": "call_01read",
            "output": "已读取 配置/设置.json"
        })
    );
    assert_eq!(
        items[7],
        json!({
            "type": "function_call_output",
            "call_id": "call_02noop",
            "output": "运行正常"
        })
    );
}

#[tokio::test]
async fn mid_stream_disconnect_without_terminal_event_returns_error_without_silent_retry() {
    let partial = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_drop\",\"model\":\"o4-mini\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_d\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"半截\"}\n\n",
    );
    let (base_url, reqs) = spawn_http_server(vec![MockReply::sse(partial)]).await;

    let provider = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url,
            max_retries: 2,
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-disconnect"),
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
        saw_error.expect("未收到终止事件提前断连必须在流内返回错误"),
        CoreError::Provider {
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        }
    ));
    assert_eq!(reqs.lock().unwrap().len(), 1, "首包后断连不得静默重试");
}

#[tokio::test]
async fn blank_base_url_fails_fast_without_reading_credentials() {
    let creds = MemoryCredentials::with_key("openai", "sk-proj-unused");
    let provider = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url: "   ".into(),
            ..OpenAiResponsesConfig::default()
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
async fn sse_failed_and_error_events_redact_unprefixed_custom_gateway_secret() {
    let custom_gw_secret = "gw-token-custom-alpha-42";
    let payloads = vec![
        format!(
            concat!(
                "event: response.created\n",
                "data: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_gw_fail\",\"model\":\"o4-mini\"}}}}\n\n",
                "event: response.failed\n",
                "data: {{\"type\":\"response.failed\",\"response\":{{\"id\":\"resp_gw_fail\",\"status\":\"failed\",\"error\":{{\"code\":\"authentication_error\",\"message\":\"rejected custom token {secret}\"}}}}}}\n\n",
            ),
            secret = custom_gw_secret
        ),
        format!(
            concat!(
                "event: error\n",
                "data: {{\"type\":\"invalid_request_error\",\"code\":\"invalid_api_key\",\"message\":\"bad gateway key {secret}\"}}\n\n",
            ),
            secret = custom_gw_secret
        ),
    ];
    let (base_url, _) = spawn_sse_server(payloads).await;

    let provider = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url,
            credential_key: "gateway".into(),
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::with_key("gateway", custom_gw_secret),
        no_proxy_client(),
    );

    for expected_code in ["authentication_error", "invalid_api_key"] {
        let mut stream = provider
            .stream(sample_request(), CancelSource::new().token())
            .await
            .expect("首包建连应成功");
        let mut found = None;
        while let Some(item) = next_event(&mut stream).await {
            if let Err(err) = item {
                found = Some(err);
                break;
            }
        }
        let err = found.expect("必须产出流内错误");
        match &err {
            CoreError::Provider {
                code,
                message,
                recovery,
                ..
            } => {
                assert_eq!(code.as_deref(), Some(expected_code));
                assert_eq!(*recovery, ProviderRecoveryAction::Fatal);
                assert!(!message.contains(custom_gw_secret));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider({expected_code})，实际：{other:?}"),
        }
        assert!(!format!("{err}").contains(custom_gw_secret));
        assert!(!format!("{err:?}").contains(custom_gw_secret));
    }
}
