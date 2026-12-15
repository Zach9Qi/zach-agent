//! OpenAI Chat Completions 协议专有端点、兼容选项、前缀、`[DONE]` 断流与运行时工具回合集成测试。
//!
//! 通用 HTTP 重试、退避、取消、有界错误体、401 脱敏与传输错误已在 `provider-common/tests/http_stream.rs` 覆盖。

use std::sync::Arc;

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, ContentBlock, CoreError, CredentialStore, Message,
    ModelProvider, ModelRequest, ProtocolKind, ProviderRecoveryAction, ReasoningOpaque,
    ResponseAccumulator, Role, RunOutcome, StopReason, SystemPrompt, Tool, ToolCallContext,
    ToolDefinition, ToolOutput, ToolResultContent, TurnRequest,
};
use provider_common::test_support::{
    MemoryCredentials, MockReply, expect_stream_err, next_event, no_proxy_client,
    spawn_http_server, spawn_sse_server,
};
use provider_openai_chat::{MaxTokensParam, OpenAiChatConfig, OpenAiChatProvider, SystemRole};
use serde_json::{Value, json};

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "gpt-4o-2024-11-20".into(),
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
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

fn minimal_ok_sse() -> &'static str {
    concat!(
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"重试成功\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":6,\"total_tokens\":56}}\n\n",
        "data: [DONE]\n\n",
    )
}

#[tokio::test]
async fn stream_happy_path_verifies_headers_body_compat_options_and_chunked_utf8_sse() {
    let fixture = include_str!("fixtures/reasoning_multi_tool_stream.sse");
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

    // 1. 默认配置 + extra_headers + 尾部斜杠 base_url
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("{base_url}/"),
            extra_headers: vec![("X-Gateway-Tenant".into(), "team-alpha".into())],
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-test-key-001"),
        no_proxy_client(),
    );
    assert_eq!(provider.id(), "openai-chat");
    assert_eq!(provider.protocol(), ProtocolKind::OpenAiChatCompletions);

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
    assert_eq!(response.usage.reasoning_tokens, Some(42));
    assert_eq!(response.usage.total_tokens, Some(1596));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. 兼容网关配置：system role + max_tokens 字段 + 关闭 stream_options
    let compat_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            provider_id: "compat-gw".into(),
            base_url,
            credential_key: "gateway".into(),
            system_role: SystemRole::System,
            max_tokens_param: MaxTokensParam::MaxTokens,
            include_usage: false,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut compat_stream = compat_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("兼容网关建连应成功");
    let mut acc2 = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut compat_stream).await {
        acc2.push(&item.expect("事件不应报错")).expect("推入失败");
    }
    let resp2 = acc2.finish().expect("收敛失败");
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(resp2.usage.input_tokens, 50);

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/chat/completions HTTP/1.1");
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
    assert_eq!(body0["stream_options"], json!({ "include_usage": true }));
    assert_eq!(body0["max_completion_tokens"], 1024);
    assert_eq!(body0["messages"][0]["role"], "developer");
    assert_eq!(body0["messages"].as_array().expect("messages").len(), 3);

    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    let body1: Value = serde_json::from_str(&reqs[1].body).expect("请求体应为 JSON");
    assert_eq!(body1["messages"][0]["role"], "system");
    assert_eq!(body1["max_tokens"], 1024);
    assert!(body1.get("max_completion_tokens").is_none());
    assert!(body1.get("stream_options").is_none());
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn() {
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

    let step0 = include_str!("fixtures/reasoning_multi_tool_stream.sse").to_owned();
    let step1 = minimal_ok_sse().to_owned();
    let (base_url, recorded) = spawn_sse_server(vec![step0, step1]).await;

    let provider = Arc::new(OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-rt-test"),
        no_proxy_client(),
    ));
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::new(ReadFileTool), Arc::new(GetStatusTool)]);
    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_rt",
                "gpt-4o-2024-11-20",
                vec![Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "检查配置与状态".into(),
                    }],
                }],
            ),
            CancelSource::new().token(),
        )
        .await
        .expect("AgentRuntime 驱动 OpenAI Chat 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1550);
    assert_eq!(result.usage.output_tokens, 102);

    // 校验第二轮请求：不含第一轮的 Thinking 推理文本，且拆出两条 role="tool" 消息
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(!reqs[1].body.contains("先分析目录结构"));
    let second_body = reqs[1].body_json();
    let msgs = second_body["messages"]
        .as_array()
        .expect("messages 应为数组");
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(
        msgs[1]["tool_calls"].as_array().expect("tool_calls").len(),
        2
    );
    assert_eq!(msgs[2]["role"], "tool");
    assert_eq!(msgs[2]["tool_call_id"], "call_01read");
    assert_eq!(msgs[2]["content"], "已读取 配置/设置.json");
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "call_02noop");
    assert_eq!(msgs[3]["content"], "运行正常");
}

#[tokio::test]
async fn mid_stream_disconnect_without_done_returns_error_without_silent_retry() {
    let partial = "data: {\"id\":\"chatcmpl-drop\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"半截\"},\"finish_reason\":null}]}\n\n";
    let (base_url, reqs) = spawn_http_server(vec![MockReply::sse(partial)]).await;

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url,
            max_retries: 2,
            ..OpenAiChatConfig::default()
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
        saw_error.expect("未收到 [DONE] 提前断连必须在流内返回错误"),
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
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: "   ".into(),
            ..OpenAiChatConfig::default()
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
async fn post_200_sse_error_redacts_unprefixed_custom_secret() {
    let custom_secret = "gw-chat-opaque-stream-secret-55";
    let sse = format!(
        "data: {{\"error\":{{\"code\":\"authentication_error\",\"message\":\"denied key {custom_secret}\"}}}}\n\n"
    );
    let (base_url, _) = spawn_sse_server(vec![sse]).await;

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url,
            credential_key: "gw".into(),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gw", custom_secret),
        no_proxy_client(),
    );
    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut found = None;
    while let Some(item) = next_event(&mut stream).await {
        if let Err(err) = item {
            found = Some(err);
            break;
        }
    }
    let err = found.expect("必须产出 SSE 内嵌错误");
    assert!(!format!("{err}").contains(custom_secret));
    assert!(!format!("{err:?}").contains(custom_secret));
    assert!(format!("{err}").contains("[REDACTED]"));
}

#[tokio::test]
async fn stream_applies_api_path_prefix_and_omits_max_tokens_when_unset() {
    let cases = [
        ("", "POST /chat/completions HTTP/1.1"),
        ("/v1", "POST /v1/chat/completions HTTP/1.1"),
        ("/v4", "POST /v4/chat/completions HTTP/1.1"),
    ];
    let sse = minimal_ok_sse();
    let (base_url, recorded) = spawn_sse_server(vec![sse.into(); cases.len()]).await;

    for (prefix, _) in cases {
        let provider = OpenAiChatProvider::with_client(
            OpenAiChatConfig {
                base_url: base_url.clone(),
                api_path_prefix: prefix.to_owned(),
                ..OpenAiChatConfig::default()
            },
            MemoryCredentials::with_key("openai", "sk-prefix-test"),
            no_proxy_client(),
        );
        let mut req = sample_request();
        req.max_tokens = None;
        let mut stream = provider
            .stream(req, CancelSource::new().token())
            .await
            .expect("带自定义前缀建连应成功");
        let mut acc = ResponseAccumulator::new();
        while let Some(item) = next_event(&mut stream).await {
            acc.push(&item.expect("事件不应报错")).expect("推入失败");
        }
        assert_eq!(
            acc.finish().expect("收敛失败").stop_reason,
            StopReason::EndTurn
        );
    }

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), cases.len());
    for ((_, expected_line), req) in cases.iter().zip(reqs.iter()) {
        assert_eq!(req.request_line, *expected_line);
        let body = req.body_json();
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("max_completion_tokens").is_none());
    }
}
