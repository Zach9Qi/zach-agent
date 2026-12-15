//! T-025/T-083 集成测试：验证 `ChatRuntime` 挂载 `ContextManagerPlugin`、按 `(protocol, active_model)`
//! 注入 `TurnRequest.max_context_tokens` 以及三协议适配器真实 HTTP 编码往返合法性。
//! （SQLite 持久化裁剪测试归属 `src-tauri/tests/context_budget.rs`。）

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CancelSource, ContentBlock, Context, ContextInput, CoreError, CredentialStore,
    Message, ModelProvider, ModelRequest, PreparedContext, ProtocolKind, ReasoningOpaque, Role,
    ToolDefinition, ToolResultContent,
};
use agent_runtime::{
    AuthModeDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto,
    ModelOverrideDto, ProtocolKindDto, ProviderPresetIdDto, ReasoningEffortDto,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput, SetActiveModelInput,
    SetReasoningEffortInput, StreamSink,
};
use context_manager::{ContextManagerConfig, ContextManagerPlugin};
use provider_anthropic::{AnthropicConfig, AnthropicProvider};
use provider_openai_chat::{OpenAiChatConfig, OpenAiChatProvider};
use provider_openai_responses::{OpenAiResponsesConfig, OpenAiResponsesProvider};
use serde_json::{Value, json};

use super::common::http_mock::{
    anthropic_sse_text, openai_chat_sse_text, openai_responses_sse_text, spawn_sse_server,
};
use super::common::{CallbackSink, MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("ctx-budget", tag, Some("config"))
}

fn make_event_collector() -> (Arc<dyn StreamSink>, Arc<Mutex<Vec<ChatStreamEnvelope>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let sink: Arc<dyn StreamSink> = Arc::new(CallbackSink(move |env: ChatStreamEnvelope| {
        events_clone.lock().expect("事件锁中毒").push(env);
        Ok(())
    }));
    (sink, events)
}

type RecordedBudgetValues = Arc<Mutex<Vec<Option<u64>>>>;

struct RecordingContext {
    inner: ContextManagerPlugin,
    seen_windows: RecordedBudgetValues,
    seen_max_output_tokens: RecordedBudgetValues,
}

impl RecordingContext {
    fn new() -> (Self, RecordedBudgetValues, RecordedBudgetValues) {
        let seen_windows = Arc::new(Mutex::new(Vec::new()));
        let seen_max_output_tokens = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner: ContextManagerPlugin::default(),
                seen_windows: Arc::clone(&seen_windows),
                seen_max_output_tokens: Arc::clone(&seen_max_output_tokens),
            },
            seen_windows,
            seen_max_output_tokens,
        )
    }
}

impl Context for RecordingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        self.seen_windows
            .lock()
            .expect("seen_windows 锁中毒")
            .push(input.max_context_tokens);
        self.seen_max_output_tokens
            .lock()
            .expect("seen_max_output_tokens 锁中毒")
            .push(input.max_output_tokens);
        self.inner.prepare(input)
    }
}

async fn drain_stream_to_end(mut stream: agent_core::ModelStream) {
    use std::future::poll_fn;
    use std::task::Poll;

    loop {
        let next = poll_fn(|cx| match stream.as_mut().poll_next(cx) {
            Poll::Ready(item) => Poll::Ready(item),
            Poll::Pending => Poll::Pending,
        })
        .await;
        match next {
            Some(Ok(_)) => {}
            Some(Err(err)) => panic!("流式响应意外报错: {err}"),
            None => break,
        }
    }
}

#[tokio::test]
async fn chat_runtime_resolves_and_injects_model_window_across_three_protocols() {
    let tmp = temp_dir("window-inject");
    let (base_url, _recorded) = spawn_sse_server(vec![
        anthropic_sse_text("a-ok"),
        openai_chat_sse_text("gpt-4", "c-ok"),
        openai_responses_sse_text("gpt-5", "r-ok"),
        openai_chat_sse_text("custom-local-llm", "u-ok"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-ctx-test",
        driver,
    ));
    let (recording_ctx, seen_windows, seen_max_outputs) = RecordingContext::new();
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(recording_ctx));

    let cases = [
        (
            "p-anth",
            ProtocolKindDto::AnthropicMessages,
            Some(AuthModeDto::ApiKey),
            None,
            "claude-fable-5",
            1_000_000u64,
        ),
        (
            "p-chat",
            ProtocolKindDto::OpenAiChatCompletions,
            None,
            Some(true),
            "deepseek-chat",
            163_840u64,
        ),
        (
            "p-resp",
            ProtocolKindDto::OpenAiResponses,
            None,
            None,
            "gpt-5",
            400_000u64,
        ),
        (
            "p-unk",
            ProtocolKindDto::OpenAiChatCompletions,
            None,
            Some(true),
            "custom-local-llm",
            200_000u64,
        ),
    ];

    for (id, protocol, auth_mode, include_usage, model, _expected_window) in cases {
        runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: id.into(),
                name: id.into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol,
                    base_url: base_url.clone(),
                    auth_mode,
                    include_usage,
                }),
                max_output_tokens: None,
                synced_models: Vec::new(),
                custom_models: vec![model.into()],
                api_key: Some(agent_core::SecretString::new("sk-test-key")),
                clear_api_key: false,
                model_overrides: Default::default(),
            })
            .await
            .expect("保存测试配置失败");
        runtime
            .set_active_model(agent_runtime::SetActiveModelInput {
                profile_id: id.into(),
                model: model.into(),
            })
            .await
            .expect("切换测试模型失败");

        let (channel, events) = make_event_collector();
        let (_ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: format!("测试模型 {model}"),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                channel,
            )
            .await
            .expect("启动对话失败");
        handle.await.expect("后台任务异常退出");

        let finished_ok = events.lock().expect("事件锁中毒").iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Completed,
                    ..
                }
            )
        });
        assert!(finished_ok, "模型 {model} 应正常完成对话");
    }

    let recorded_windows = seen_windows.lock().expect("seen_windows 锁中毒").clone();
    assert_eq!(
        recorded_windows,
        vec![Some(1_000_000), Some(163_840), Some(400_000), Some(200_000)]
    );
    let recorded_outputs = seen_max_outputs
        .lock()
        .expect("seen_max_output_tokens 锁中毒")
        .clone();
    assert_eq!(recorded_outputs, vec![Some(32_000), None, None, None]);
}

#[tokio::test]
async fn anthropic_max_tokens_aligns_context_input_and_wire_body_across_effort_and_override() {
    let tmp = temp_dir("anthropic-max-tokens-invariant");
    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("high-ok"),
        anthropic_sse_text("xhigh-ok"),
        anthropic_sse_text("override-ok"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-ctx-anthropic-max",
        driver,
    ));
    let (recording_ctx, seen_windows, seen_max_outputs) = RecordingContext::new();
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(recording_ctx));

    // 1. Anthropic 200k 窗口、未填 maxOutputTokens、effort = high -> 32_000。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-200k".into(),
            name: "Anthropic 200k".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: base_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into()],
            api_key: Some(agent_core::SecretString::new("sk-ant-ctx-max")),
            clear_api_key: false,
            model_overrides: Default::default(),
        })
        .await
        .expect("保存 Anthropic 配置失败");

    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .expect("设置 high 档位失败");

    let (ch1, _) = make_event_collector();
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第一轮 high".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("启动 high 运行失败");
    h1.await.expect("high 运行异常退出");

    // 2. 切到 xhigh -> 受 200k * 25% - 1024 = 48_976 封顶，output_config.effort 仍为 xhigh。
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .expect("设置 xhigh 档位失败");

    let (ch2, _) = make_event_collector();
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第二轮 xhigh".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("启动 xhigh 运行失败");
    h2.await.expect("xhigh 运行异常退出");

    // 3. 填 maxOutputTokens = 8192，保留 xhigh -> 发送 8192，output_config.effort 仍为 xhigh。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-200k".into(),
            name: "Anthropic 200k".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: Some(8_192),
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into()],
            api_key: None,
            clear_api_key: false,
            model_overrides: Default::default(),
        })
        .await
        .expect("保存 maxOutputTokens 失败");

    let (ch3, _) = make_event_collector();
    let (_ack3, h3) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第三轮 8192".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch3,
        )
        .await
        .expect("启动 8192 运行失败");
    h3.await.expect("8192 运行异常退出");

    let windows = seen_windows.lock().expect("windows 锁中毒").clone();
    assert_eq!(windows, vec![Some(200_000), Some(200_000), Some(200_000)]);

    let context_outputs = seen_max_outputs.lock().expect("max_outputs 锁中毒").clone();
    assert_eq!(
        context_outputs,
        vec![Some(32_000), Some(48_976), Some(8_192)]
    );

    let reqs = recorded.lock().expect("recorded 锁中毒").clone();
    assert_eq!(reqs.len(), 3);
    for ((req, expected_max), expected_effort) in reqs
        .iter()
        .zip([32_000u64, 48_976, 8_192])
        .zip(["high", "xhigh", "xhigh"])
    {
        let body: Value = serde_json::from_str(&req.body).expect("解析请求 JSON 失败");
        assert_eq!(body["max_tokens"], expected_max);
        assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
        assert_eq!(body["output_config"], json!({ "effort": expected_effort }));
    }
}

#[tokio::test]
async fn anthropic_model_override_max_output_precedence_and_window_clamp() {
    let tmp = temp_dir("anthropic-model-override-max-output");
    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("per-model-override-ok"),
        anthropic_sse_text("small-window-clamped-ok"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-ctx-model-ov-max",
        driver,
    ));
    let (recording_ctx, seen_windows, seen_max_outputs) = RecordingContext::new();
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(recording_ctx));

    let model_overrides = BTreeMap::from([
        (
            "claude-sonnet-4-5".into(),
            ModelOverrideDto {
                max_output_tokens: Some(16_384),
                ..ModelOverrideDto::default()
            },
        ),
        (
            "claude-small-win".into(),
            ModelOverrideDto {
                context_window: Some(32_768),
                max_output_tokens: Some(100_000),
                ..ModelOverrideDto::default()
            },
        ),
    ]);

    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-ov".into(),
            name: "Anthropic 单模型覆写".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: Some(8_192),
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into(), "claude-small-win".into()],
            api_key: Some(agent_core::SecretString::new("sk-ant-ov-max")),
            clear_api_key: false,
            model_overrides,
        })
        .await
        .expect("保存 Anthropic 单模型覆写配置失败");

    // 1. 单模型 max_output_tokens=16_384 覆盖 Profile 级 8_192，上下文窗口沿用 200k。
    let (ch1, _) = make_event_collector();
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "验证单模型最大输出优先级".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("启动单模型覆写运行失败");
    h1.await.expect("单模型覆写运行异常退出");

    // 2. 切至 32_768 小窗口且单模型 max_output_tokens=100_000 -> 钳位至 32_768*25% - 1_024 = 7_168。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-ov".into(),
            model: "claude-small-win".into(),
        })
        .await
        .expect("切换小窗口模型失败");

    let (ch2, _) = make_event_collector();
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "验证小窗口输出封顶钳位".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("启动小窗口模型运行失败");
    h2.await.expect("小窗口模型运行异常退出");

    assert_eq!(
        seen_windows.lock().expect("windows 锁中毒").clone(),
        vec![Some(200_000), Some(32_768)]
    );
    assert_eq!(
        seen_max_outputs.lock().expect("max_outputs 锁中毒").clone(),
        vec![Some(16_384), Some(7_168)]
    );

    let reqs = recorded.lock().expect("recorded 锁中毒").clone();
    assert_eq!(reqs.len(), 2);
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("解析首次请求 JSON 失败");
    let body1: Value = serde_json::from_str(&reqs[1].body).expect("解析二次请求 JSON 失败");
    assert_eq!(body0["max_tokens"], 16_384);
    assert_eq!(body1["max_tokens"], 7_168);
}

fn parallel_tool_test_tools() -> Vec<ToolDefinition> {
    vec![ToolDefinition {
        name: "read".into(),
        description: "读取文件内容".into(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
        strict: None,
    }]
}

/// 构造带前导碎片、旧轮次、以及末轮两组并行工具调用（每组 1 Assistant[2 ToolUse] + 2 拆分 Role::Tool，
/// 且最新组含超大中英+Emoji 输出）的复杂历史。
fn dirty_parallel_tool_history() -> Vec<Message> {
    vec![
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: "前导孤立助手消息".into(),
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "orphan_pre".into(),
                content: vec![ToolResultContent::Text("前导孤立结果".into())],
                is_error: false,
            }],
        },
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: format!("OLD_TURN {}", "旧轮内容".repeat(100)),
            }],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: format!("OLD_REPLY {}", "旧回复".repeat(100)),
            }],
        },
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "ANCHOR_USER 请并行读取两个配置文件并总结".into(),
            }],
        },
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::ToolUse {
                    id: "old_p1".into(),
                    name: "read".into(),
                    input: json!({ "path": "old1.toml" }),
                },
                ContentBlock::ToolUse {
                    id: "old_p2".into(),
                    name: "read".into(),
                    input: json!({ "path": "old2.toml" }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "old_p1".into(),
                content: vec![ToolResultContent::Text("旧工具结果1".repeat(80))],
                is_error: false,
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "old_p2".into(),
                content: vec![ToolResultContent::Text("旧工具结果2".repeat(80))],
                is_error: false,
            }],
        },
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "读取最新配置".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_xyz".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::ToolUse {
                    id: "new_p1".into(),
                    name: "read".into(),
                    input: json!({ "path": "Cargo.toml" }),
                },
                ContentBlock::ToolUse {
                    id: "new_p2".into(),
                    name: "read".into(),
                    input: json!({ "path": "README.md" }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "new_p1".into(),
                content: vec![ToolResultContent::Text("短结果 ok".into())],
                is_error: false,
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "new_p2".into(),
                content: vec![ToolResultContent::Text(
                    "超长文档内容\u{1F680}\u{2728}".repeat(160),
                )],
                is_error: false,
            }],
        },
    ]
}

fn prepare_pruned_parallel_tool_context() -> (Vec<ToolDefinition>, PreparedContext) {
    let plugin = ContextManagerPlugin::new(ContextManagerConfig::default());
    let tools = parallel_tool_test_tools();
    // 窗口 800 -> input_budget = 600：裁掉旧轮与旧并行组，并安全截断最新组超大工具输出。
    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "tri-proto".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(agent_core::SystemPrompt::from_plain("你是严谨的桌面助手")),
            history: dirty_parallel_tool_history()
                .into_iter()
                .enumerate()
                .map(|(seq, message)| agent_core::StoredMessage {
                    id: format!("tri-proto:msg:{seq}"),
                    session_id: "tri-proto".into(),
                    seq: seq as u64,
                    message,
                    created_at_ms: seq as i64,
                })
                .collect(),
            tools: tools.clone(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(800),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("裁剪失败");
    (tools, prepared)
}

#[test]
fn pruned_parallel_tool_history_retains_latest_group_and_truncates_oversized_output() {
    let (_tools, prepared) = prepare_pruned_parallel_tool_context();
    assert_eq!(prepared.messages.len(), 4);
    assert_eq!(prepared.messages[0].role, Role::User);
    let serialized = serde_json::to_string(&prepared.messages).expect("序列化失败");
    assert!(!serialized.contains("OLD_TURN"));
    assert!(!serialized.contains("old_p1"));
    assert!(serialized.contains("new_p1"));
    assert!(serialized.contains("new_p2"));
    assert!(matches!(
        &prepared.messages[2].content[0],
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } if tool_use_id == "new_p1"
            && matches!(content.first(), Some(ToolResultContent::Text(t)) if t == "短结果 ok")
    ));
    let ContentBlock::ToolResult {
        tool_use_id,
        content,
        ..
    } = &prepared.messages[3].content[0]
    else {
        panic!("第 4 条应为 new_p2 的 ToolResult");
    };
    assert_eq!(tool_use_id, "new_p2");
    let ToolResultContent::Text(truncated_text) = &content[0] else {
        panic!("new_p2 应保留截断后的文本");
    };
    assert!(prepared.telemetry.applied_micro_prune);
    assert!(
        truncated_text.contains("...[内容已按上下文预算截断]"),
        "当前步 <= 32 KiB 结果免受第 1 层 4 KiB 裁剪，超 800-token 小窗时由末级预算收口，实际={truncated_text:?}"
    );
}

fn assert_three_protocol_tool_pairs(reqs: &[super::common::http_mock::RecordedHttp]) {
    assert_eq!(reqs.len(), 3);
    let expected = HashSet::from(["new_p1", "new_p2"]);

    let anth_json = reqs[0].body_json();
    let anth_msgs = anth_json["messages"].as_array().expect("messages 数组");
    assert_eq!(anth_msgs[0]["role"], "user");
    let anth_use_ids: HashSet<&str> = anth_msgs[1]["content"]
        .as_array()
        .expect("assistant content")
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .filter_map(|b| b["id"].as_str())
        .collect();
    let anth_res_ids: HashSet<&str> = anth_msgs[2]["content"]
        .as_array()
        .expect("tool_result user content")
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .filter_map(|b| b["tool_use_id"].as_str())
        .collect();
    assert_eq!(anth_use_ids, expected);
    assert_eq!(anth_res_ids, anth_use_ids);

    let chat_json = reqs[1].body_json();
    let chat_msgs = chat_json["messages"].as_array().expect("messages 数组");
    let chat_use_ids: HashSet<&str> = chat_msgs
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
        .filter_map(|tc| tc["id"].as_str())
        .collect();
    let chat_res_ids: HashSet<&str> = chat_msgs
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["tool_call_id"].as_str())
        .collect();
    assert_eq!(chat_use_ids, expected);
    assert_eq!(chat_res_ids, chat_use_ids);

    let resp_json = reqs[2].body_json();
    let resp_input = resp_json["input"].as_array().expect("input 数组");
    let resp_call_ids: HashSet<&str> = resp_input
        .iter()
        .filter(|item| item["type"] == "function_call")
        .filter_map(|item| item["call_id"].as_str())
        .collect();
    let resp_out_ids: HashSet<&str> = resp_input
        .iter()
        .filter(|item| item["type"] == "function_call_output")
        .filter_map(|item| item["call_id"].as_str())
        .collect();
    assert_eq!(resp_call_ids, expected);
    assert_eq!(resp_out_ids, resp_call_ids);
}

#[tokio::test]
async fn pruned_parallel_tool_history_encodes_cleanly_across_all_three_providers() {
    let (tools, prepared) = prepare_pruned_parallel_tool_context();
    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("anth-done"),
        openai_chat_sse_text("gpt-4o", "chat-done"),
        openai_responses_sse_text("gpt-5", "resp-done"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-tri-test",
        driver,
    ));
    creds
        .set_secret("tri-key", agent_core::SecretString::new("sk-tri-test"))
        .await
        .expect("写入测试密钥失败");

    let base_request = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: prepared.system,
        messages: prepared.messages,
        tools,
        max_tokens: Some(512),
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    let cancel = CancelSource::new();
    let anth = AnthropicProvider::with_client(
        AnthropicConfig {
            provider_id: "anth".into(),
            base_url: base_url.clone(),
            credential_key: "tri-key".into(),
            ..AnthropicConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );
    drain_stream_to_end(
        anth.stream(base_request.clone(), cancel.token())
            .await
            .expect("Anthropic 编码与请求必须成功"),
    )
    .await;

    let mut chat_req = base_request.clone();
    chat_req.model = "gpt-4o".into();
    let chat = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            provider_id: "chat".into(),
            base_url: base_url.clone(),
            credential_key: "tri-key".into(),
            ..OpenAiChatConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );
    drain_stream_to_end(
        chat.stream(chat_req, cancel.token())
            .await
            .expect("OpenAI Chat 编码与请求必须成功"),
    )
    .await;

    let mut resp_req = base_request;
    resp_req.model = "gpt-5".into();
    let resp = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            provider_id: "resp".into(),
            base_url,
            credential_key: "tri-key".into(),
            ..OpenAiResponsesConfig::default()
        },
        creds as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );
    drain_stream_to_end(
        resp.stream(resp_req, cancel.token())
            .await
            .expect("OpenAI Responses 编码与请求必须成功"),
    )
    .await;

    let reqs = recorded.lock().expect("记录锁中毒");
    assert_three_protocol_tool_pairs(&reqs);
}
