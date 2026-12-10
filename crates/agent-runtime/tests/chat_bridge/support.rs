use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, SecretString, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolOutputChannel, ToolOutputDelta, ToolProgress,
};
use agent_runtime::{
    AuthModeDto, ChatRuntime, CustomConnectionDto, InMemoryStorage, ProtocolKindDto,
    ProviderPresetIdDto, SaveProviderProfileInput,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, spawn_http_server, sse_event};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

pub const TEST_CUSTOM_PROFILE_ID: &str = "anthropic-mock";
pub const TEST_PROFILE_NAME: &str = "Anthropic";
pub const TEST_MODEL: &str = "claude-sonnet-4-5";
pub const TOOL_SECRET_ARGS: &str = "sk-ant-api03-TOOLARGSECRET019";
pub const TOOL_SECRET_OUTPUT: &str = "ghp_ToolOutputLeak0123456789abcdefAB";

pub fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("bridge", tag, Some("nested"))
}

pub fn anthropic_profile_input(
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
        model_context_windows: Default::default(),
    }
}

pub fn make_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-bridge-test",
        driver.clone(),
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败"),
    );
    (runtime, driver)
}

pub fn make_runtime_with_tool(tmp: &TempDir, tool: ScriptedTool) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-trace-bridge-test",
        driver,
    ));
    let storage = Arc::new(InMemoryStorage::new());
    Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败")
            .with_storage(storage)
            .with_tools(vec![Arc::new(tool) as Arc<dyn Tool>]),
    )
}

pub async fn configure_mock(runtime: &ChatRuntime, responses: Vec<MockReply>) {
    let (base_url, _recorded) = spawn_http_server(responses).await;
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

pub fn gated_text_sse(
    msg_id: &str,
    delta_text: &str,
    entered: Arc<Notify>,
    release: Arc<Notify>,
) -> MockReply {
    let first_chunk = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":msg_id,"model":"claude-sonnet-4-5","usage":{"input_tokens":5,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":delta_text}}),
        ),
    ]
    .concat();
    let tail_chunk = [
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat();
    MockReply::GatedSse {
        first_chunk,
        entered,
        release,
        tail_chunk,
    }
}

/// 先输出 1 个 `redacted_thinking` 块，再输出带入参的 `tool_use` 块。
pub fn sse_redacted_then_tool_use(tool_id: &str, tool_name: &str, args: &Value) -> String {
    [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_tool","model":"claude-sonnet-4-5","usage":{"input_tokens":21,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"redacted_opaque_must_not_leak_003"}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":tool_id,"name":tool_name,"input":{}}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":args.to_string()}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":1}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":6}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat()
}

pub fn secret_tool_args() -> Value {
    json!({
        "path": "README.md",
        "api_key": TOOL_SECRET_ARGS,
        "mirror": "https://deploy:hunter2@git.example.com/repo.git"
    })
}

pub fn assert_no_tool_secrets(raw: &str) {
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

pub enum ToolScript {
    Output(ToolOutput),
    HostError(&'static str),
    /// 通知已进入执行后永久挂起，由运行时取消竞速退出。
    HangAfter(Arc<Notify>),
    /// 依次发出指定增量后返回最终输出。
    StreamThenOutput {
        deltas: Vec<(ToolOutputChannel, &'static str)>,
        output: ToolOutput,
    },
    /// 发出部分增量并通知已进入后挂起，验证取消路径下的增量位置与残行不补发。
    StreamThenHang {
        deltas: Vec<(ToolOutputChannel, &'static str)>,
        entered: Arc<Notify>,
    },
}

pub struct ScriptedTool {
    pub name: &'static str,
    pub script: ToolScript,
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
        progress: ToolProgress,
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
                        progress.emit(ToolOutputDelta {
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
                        progress.emit(ToolOutputDelta {
                            channel,
                            text: text.into(),
                        });
                        tokio::task::yield_now().await;
                    }
                    entered.notify_one();
                    std::future::pending::<Result<ToolOutput, CoreError>>().await
                })
            }
        }
    }
}
