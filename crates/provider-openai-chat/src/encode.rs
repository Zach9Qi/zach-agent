//! 将协议无关 `ModelRequest` 编码为 OpenAI Chat Completions (`/v1/chat/completions`) JSON 请求体。

use agent_core::{
    ContentBlock, CoreError, ImageSource, ModelRequest, ReasoningEffort, Role, ToolResultContent,
};
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::{MaxTokensField, SystemRole};

/// 请求编码期的网关兼容选项（由 `OpenAiChatConfig` 派生）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EncodeOptions {
    pub(crate) system_role: SystemRole,
    pub(crate) max_tokens_field: MaxTokensField,
    pub(crate) include_usage: bool,
}

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<WireStreamOptions>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stop: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct WireStreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionDef<'a>,
}

#[derive(Debug, Serialize)]
struct WireFunctionDef<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum WireMessage {
    Developer {
        content: String,
    },
    System {
        content: String,
    },
    User {
        #[serde(serialize_with = "serialize_user_content")]
        content: Vec<WireUserPart>,
    },
    Assistant {
        // 仅有 tool_calls 时显式发送 `content: null`，符合官方 Schema 且兼容要求该字段存在的网关。
        content: Option<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<WireToolCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireUserPart {
    Text { text: String },
    ImageUrl { image_url: WireImageUrl },
}

#[derive(Debug, Serialize)]
struct WireImageUrl {
    url: String,
}

#[derive(Debug, Serialize)]
struct WireToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionCall,
}

#[derive(Debug, Serialize)]
struct WireFunctionCall {
    name: String,
    arguments: String,
}

/// 单段纯文本编码为字符串，其余编码为 content parts 数组，兼容不支持 parts 的旧网关。
fn serialize_user_content<S: Serializer>(
    parts: &[WireUserPart],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match parts {
        [WireUserPart::Text { text }] => serializer.serialize_str(text),
        _ => parts.serialize(serializer),
    }
}

fn image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => format!("data:{media_type};base64,{data}"),
        ImageSource::Url { url } => url.clone(),
    }
}

/// Chat Completions 的 `role: "tool"` 只接受文本：错误加前缀、图片按 ADR-0007 降级为占位文本。
fn encode_tool_result_text(content: &[ToolResultContent], is_error: bool) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(content.len());
    for item in content {
        match item {
            ToolResultContent::Text(text) => {
                if !text.is_empty() {
                    lines.push(text.clone());
                }
            }
            ToolResultContent::Image(ImageSource::Base64 { media_type, .. }) => {
                lines.push(format!("[image omitted: {media_type}]"));
            }
            ToolResultContent::Image(ImageSource::Url { .. }) => {
                lines.push("[image omitted: url]".to_owned());
            }
        }
    }
    let body = lines.join("\n");
    if is_error {
        format!("[tool_error]\n{body}")
    } else {
        body
    }
}

fn encode_tool_call(id: &str, name: &str, input: &Value) -> Result<WireToolCall, CoreError> {
    let arguments = match input {
        Value::Object(_) => serde_json::to_string(input).map_err(|err| CoreError::Internal {
            message: format!("序列化工具 `{name}` 入参失败: {err}"),
        })?,
        Value::Null => "{}".to_owned(),
        _ => {
            return Err(CoreError::InvalidInput {
                message: format!("工具调用 `{name}` 的 input 必须为 JSON 对象"),
            });
        }
    };
    Ok(WireToolCall {
        id: id.to_owned(),
        kind: "function",
        function: WireFunctionCall {
            name: name.to_owned(),
            arguments,
        },
    })
}

/// 追加消息；相邻 user 或相邻 assistant 合并（ADR-0007 第 2 节：跳过空消息后重新合并相邻同角色消息）。
fn push_message(messages: &mut Vec<WireMessage>, message: WireMessage) {
    match (messages.last_mut(), message) {
        (Some(WireMessage::User { content: prev }), WireMessage::User { content }) => {
            prev.extend(content);
        }
        (
            Some(WireMessage::Assistant {
                content: prev_text,
                tool_calls: prev_calls,
            }),
            WireMessage::Assistant {
                content,
                tool_calls,
            },
        ) => {
            *prev_text = match (prev_text.take(), content) {
                (Some(a), Some(b)) => Some(format!("{a}\n{b}")),
                (a, b) => a.or(b),
            };
            prev_calls.extend(tool_calls);
        }
        (_, message) => messages.push(message),
    }
}

fn encode_assistant(
    content: &[ContentBlock],
    messages: &mut Vec<WireMessage>,
) -> Result<(), CoreError> {
    let mut texts: Vec<&str> = Vec::new();
    let mut tool_calls = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => texts.push(text),
            ContentBlock::ToolUse { id, name, input } => {
                tool_calls.push(encode_tool_call(id, name, input)?);
            }
            // Chat Completions 没有推理输入结构，ADR-0007 规定出站丢弃全部 Thinking/RedactedThinking，
            // 绝不降级为 assistant 文本；assistant 也不支持图片与 ToolResult。
            ContentBlock::Text { .. }
            | ContentBlock::Image { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. } => {}
        }
    }
    if texts.is_empty() && tool_calls.is_empty() {
        return Ok(());
    }
    let text = (!texts.is_empty()).then(|| texts.join("\n"));
    push_message(
        messages,
        WireMessage::Assistant {
            content: text,
            tool_calls,
        },
    );
    Ok(())
}

fn encode_user_or_tool(content: &[ContentBlock], messages: &mut Vec<WireMessage>) {
    let mut parts = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => {
                parts.push(WireUserPart::Text { text: text.clone() });
            }
            ContentBlock::Image { source } => parts.push(WireUserPart::ImageUrl {
                image_url: WireImageUrl {
                    url: image_url(source),
                },
            }),
            // 每个 ToolResult 拆为独立 tool 消息，且先于同条消息内的用户文本发出，
            // 保证它们紧跟在发起调用的 assistant 消息之后。
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => messages.push(WireMessage::Tool {
                tool_call_id: tool_use_id.clone(),
                content: encode_tool_result_text(content, *is_error),
            }),
            ContentBlock::Text { .. }
            | ContentBlock::ToolUse { .. }
            | ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. } => {}
        }
    }
    if !parts.is_empty() {
        push_message(messages, WireMessage::User { content: parts });
    }
}

fn reasoning_effort_wire(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
    }
}

/// 将协议无关 `ModelRequest` 编码为 Chat Completions 请求 JSON。
pub(crate) fn encode_request(
    request: &ModelRequest,
    options: &EncodeOptions,
) -> Result<Value, CoreError> {
    if request.model.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "模型名称不能为空".into(),
        });
    }
    if request.max_tokens == Some(0) {
        return Err(CoreError::InvalidInput {
            message: "max_tokens 必须大于 0".into(),
        });
    }
    if let Some(temp) = request.temperature
        && !temp.is_finite()
    {
        return Err(CoreError::InvalidInput {
            message: "temperature 必须为有限数值".into(),
        });
    }

    let mut messages: Vec<WireMessage> = Vec::with_capacity(request.messages.len() + 1);
    if let Some(system) = request.system.as_deref().filter(|s| !s.is_empty()) {
        let content = system.to_owned();
        messages.push(match options.system_role {
            SystemRole::Developer => WireMessage::Developer { content },
            SystemRole::System => WireMessage::System { content },
        });
    }
    let system_count = messages.len();

    for msg in &request.messages {
        match msg.role {
            Role::Assistant => encode_assistant(&msg.content, &mut messages)?,
            Role::User | Role::Tool => encode_user_or_tool(&msg.content, &mut messages),
        }
    }

    if messages.len() == system_count {
        return Err(CoreError::InvalidInput {
            message: "过滤空内容与推理块后没有可发送的有效消息".into(),
        });
    }

    let tools = request
        .tools
        .iter()
        .map(|tool| WireTool {
            kind: "function",
            function: WireFunctionDef {
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.input_schema,
                strict: tool.strict,
            },
        })
        .collect();

    let (max_completion_tokens, max_tokens) = match options.max_tokens_field {
        MaxTokensField::MaxCompletionTokens => (request.max_tokens, None),
        MaxTokensField::MaxTokens => (None, request.max_tokens),
    };

    let wire = WireRequest {
        model: &request.model,
        messages,
        stream: true,
        stream_options: options.include_usage.then_some(WireStreamOptions {
            include_usage: true,
        }),
        tools,
        max_completion_tokens,
        max_tokens,
        temperature: request.temperature,
        stop: request.stop_sequences.iter().map(String::as_str).collect(),
        reasoning_effort: request
            .reasoning
            .as_ref()
            .and_then(|r| r.effort)
            .map(reasoning_effort_wire),
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 Chat Completions 请求 JSON 失败: {err}"),
    })
}

#[cfg(test)]
mod tests {
    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningConfig,
        ReasoningEffort, ReasoningOpaque, Role, ToolDefinition, ToolResultContent,
    };
    use serde_json::{Value, json};

    use super::{EncodeOptions, encode_request};
    use crate::{MaxTokensField, SystemRole};

    fn default_options() -> EncodeOptions {
        EncodeOptions {
            system_role: SystemRole::Developer,
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            include_usage: true,
        }
    }

    fn user_text(text: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    fn base_request(messages: Vec<Message>) -> ModelRequest {
        ModelRequest {
            model: "gpt-4.1".into(),
            system: None,
            messages,
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        }
    }

    #[test]
    fn encodes_full_request_drops_all_reasoning_skips_empty_messages_and_splits_tool_results() {
        let request = ModelRequest {
            model: "gpt-4.1-2025-04-14".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: String::new(),
                        },
                        ContentBlock::Text {
                            text: "看看这两张图".into(),
                        },
                        ContentBlock::Image {
                            source: ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            },
                        },
                        ContentBlock::Image {
                            source: ImageSource::Url {
                                url: "https://example.invalid/b.jpg".into(),
                            },
                        },
                    ],
                },
                // 仅含推理块与空文本：过滤后为空，整条跳过，且两侧 user 合并为一条。
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "Anthropic 推理".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_anthropic".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "redacted_anthropic".into(),
                                item_id: None,
                            },
                        },
                        ContentBlock::Text {
                            text: String::new(),
                        },
                    ],
                },
                user_text("再补充一句"),
                Message {
                    role: Role::Assistant,
                    content: vec![
                        // 本协议标记的推理同样不得回传（Chat Completions 无推理输入结构）。
                        ContentBlock::Thinking {
                            text: "兼容网关 reasoning_content".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiChatCompletions,
                                payload: "chat_payload".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::Thinking {
                            text: "无载荷推理".into(),
                            opaque: None,
                        },
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_responses".into(),
                                item_id: Some("rs_1".into()),
                            },
                        },
                        ContentBlock::Text {
                            text: "我来读取文件".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "call_1".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "Cargo.toml" }),
                        },
                        ContentBlock::ToolUse {
                            id: "call_2".into(),
                            name: "list_dir".into(),
                            input: Value::Null,
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![
                        ContentBlock::ToolResult {
                            tool_use_id: "call_1".into(),
                            content: vec![
                                ToolResultContent::Text("内容正常".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/jpeg".into(),
                                    data: "/9j/4AAQ".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "call_2".into(),
                            content: vec![
                                ToolResultContent::Text("目录不存在".into()),
                                ToolResultContent::Image(ImageSource::Url {
                                    url: "https://example.invalid/err.png".into(),
                                }),
                            ],
                            is_error: true,
                        },
                    ],
                },
            ],
            tools: vec![
                ToolDefinition {
                    name: "read_file".into(),
                    description: "读取文件".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"],
                        "additionalProperties": false
                    }),
                    strict: Some(true),
                },
                ToolDefinition {
                    name: "list_dir".into(),
                    description: "列出目录".into(),
                    input_schema: json!({ "type": "object" }),
                    strict: None,
                },
            ],
            max_tokens: Some(2048),
            temperature: Some(0.25),
            stop_sequences: vec!["</done>".into()],
            reasoning: Some(ReasoningConfig {
                effort: Some(ReasoningEffort::High),
                budget_tokens: Some(4096),
            }),
        };

        let body = encode_request(&request, &default_options()).expect("编码合法请求应成功");
        assert_eq!(body["model"], "gpt-4.1-2025-04-14");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"], json!({ "include_usage": true }));
        assert_eq!(body["max_completion_tokens"], 2048);
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["temperature"], 0.25);
        assert_eq!(body["stop"], json!(["</done>"]));
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(
            body["tools"],
            json!([
                {
                    "type": "function",
                    "function": {
                        "name": "read_file",
                        "description": "读取文件",
                        "parameters": {
                            "type": "object",
                            "properties": { "path": { "type": "string" } },
                            "required": ["path"],
                            "additionalProperties": false
                        },
                        "strict": true
                    }
                },
                {
                    "type": "function",
                    "function": {
                        "name": "list_dir",
                        "description": "列出目录",
                        "parameters": { "type": "object" }
                    }
                }
            ])
        );

        let messages = body["messages"].as_array().expect("messages 必须为数组");
        assert_eq!(messages.len(), 5, "实际 messages：{messages:#?}");
        assert_eq!(
            messages[0],
            json!({ "role": "developer", "content": "你是桌面开发助手" })
        );
        assert_eq!(
            messages[1],
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "看看这两张图" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0KGgo=" } },
                    { "type": "image_url", "image_url": { "url": "https://example.invalid/b.jpg" } },
                    { "type": "text", "text": "再补充一句" }
                ]
            })
        );

        let assistant = &messages[2];
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(assistant["content"], "我来读取文件");
        let calls = assistant["tool_calls"]
            .as_array()
            .expect("tool_calls 必须为数组");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["id"], "call_1");
        assert_eq!(calls[0]["type"], "function");
        assert_eq!(calls[0]["function"]["name"], "read_file");
        let args0: Value = serde_json::from_str(
            calls[0]["function"]["arguments"]
                .as_str()
                .expect("arguments 必须为 JSON 字符串"),
        )
        .expect("arguments 必须是合法 JSON");
        assert_eq!(args0, json!({ "path": "Cargo.toml" }));
        assert_eq!(calls[1]["function"]["arguments"], "{}");
        let serialized = serde_json::to_string(&body).expect("序列化失败");
        for leaked in [
            "Anthropic 推理",
            "sig_anthropic",
            "redacted_anthropic",
            "兼容网关 reasoning_content",
            "chat_payload",
            "无载荷推理",
            "enc_responses",
        ] {
            assert!(
                !serialized.contains(leaked),
                "推理块 `{leaked}` 不得出站：{serialized}"
            );
        }

        assert_eq!(
            messages[3],
            json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "内容正常\n[image omitted: image/jpeg]"
            })
        );
        assert_eq!(
            messages[4],
            json!({
                "role": "tool",
                "tool_call_id": "call_2",
                "content": "[tool_error]\n目录不存在\n[image omitted: url]"
            })
        );
    }

    #[test]
    fn honors_gateway_compat_options_and_omits_empty_optional_fields() {
        let mut request = base_request(vec![user_text("你好")]);
        request.system = Some("系统提示".into());
        request.max_tokens = Some(512);
        let options = EncodeOptions {
            system_role: SystemRole::System,
            max_tokens_field: MaxTokensField::MaxTokens,
            include_usage: false,
        };
        let body = encode_request(&request, &options).expect("编码应成功");
        let obj = body.as_object().expect("请求体必须为对象");
        assert_eq!(
            body["messages"][0],
            json!({ "role": "system", "content": "系统提示" })
        );
        // 单段纯文本 user 消息编码为字符串，兼容不支持 content parts 的旧网关。
        assert_eq!(
            body["messages"][1],
            json!({ "role": "user", "content": "你好" })
        );
        assert_eq!(body["max_tokens"], 512);
        assert!(!obj.contains_key("max_completion_tokens"));
        assert!(!obj.contains_key("stream_options"));
        assert_eq!(body["stream"], true);

        let mut minimal = base_request(vec![user_text("你好")]);
        minimal.system = Some(String::new());
        minimal.reasoning = Some(ReasoningConfig {
            effort: None,
            budget_tokens: Some(1024),
        });
        let body = encode_request(&minimal, &default_options()).expect("编码应成功");
        let obj = body.as_object().expect("请求体必须为对象");
        for absent in [
            "tools",
            "max_completion_tokens",
            "max_tokens",
            "temperature",
            "stop",
            "reasoning_effort",
        ] {
            assert!(
                !obj.contains_key(absent),
                "不应发送空字段 `{absent}`：{body}"
            );
        }
        let messages = body["messages"].as_array().expect("messages 必须为数组");
        assert_eq!(messages.len(), 1, "空 system 不得编码为消息");
        assert_eq!(messages[0]["role"], "user");

        for (effort, wire) in [
            (ReasoningEffort::Low, "low"),
            (ReasoningEffort::Medium, "medium"),
        ] {
            let mut req = base_request(vec![user_text("推理档位")]);
            req.reasoning = Some(ReasoningConfig {
                effort: Some(effort),
                budget_tokens: None,
            });
            let body = encode_request(&req, &default_options()).expect("编码应成功");
            assert_eq!(body["reasoning_effort"], wire);
        }
    }

    #[test]
    fn handles_tool_only_assistant_empty_tool_output_and_role_mismatched_blocks() {
        let request = base_request(vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "执行".into(),
                    },
                    // user 角色携带 ToolUse 与推理块属于错位，静默过滤。
                    ContentBlock::ToolUse {
                        id: "call_user".into(),
                        name: "bad".into(),
                        input: json!({}),
                    },
                    ContentBlock::Thinking {
                        text: "user 推理".into(),
                        opaque: None,
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "只有推理和工具".into(),
                        opaque: None,
                    },
                    ContentBlock::Text {
                        text: String::new(),
                    },
                    // assistant 不支持图片与 ToolResult，静默过滤。
                    ContentBlock::Image {
                        source: ImageSource::Url {
                            url: "https://example.invalid/x.png".into(),
                        },
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call_wrong".into(),
                        content: vec![ToolResultContent::Text("错位".into())],
                        is_error: false,
                    },
                    ContentBlock::ToolUse {
                        id: "call_noop".into(),
                        name: "noop".into(),
                        input: json!({}),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call_noop".into(),
                    content: vec![],
                    is_error: false,
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "第一段".into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "第二段".into(),
                }],
            },
        ]);
        let body = encode_request(&request, &default_options()).expect("编码应成功");
        assert_eq!(
            body["messages"],
            json!([
                { "role": "user", "content": "执行" },
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_noop",
                        "type": "function",
                        "function": { "name": "noop", "arguments": "{}" }
                    }]
                },
                { "role": "tool", "tool_call_id": "call_noop", "content": "" },
                { "role": "assistant", "content": "第一段\n第二段" }
            ])
        );
    }

    #[test]
    fn tool_results_inside_user_message_precede_user_text() {
        let request = base_request(vec![
            user_text("开始"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call_a".into(),
                    name: "pwd".into(),
                    input: json!({}),
                }],
            },
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "附加说明".into(),
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call_a".into(),
                        content: vec![ToolResultContent::Text("/home".into())],
                        is_error: false,
                    },
                ],
            },
        ]);
        let body = encode_request(&request, &default_options()).expect("编码应成功");
        let messages = body["messages"].as_array().expect("messages 必须为数组");
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages[2],
            json!({ "role": "tool", "tool_call_id": "call_a", "content": "/home" })
        );
        assert_eq!(
            messages[3],
            json!({ "role": "user", "content": "附加说明" })
        );
    }

    #[test]
    fn validates_preconditions() {
        let base = base_request(vec![user_text("hi")]);

        let mut blank_model = base.clone();
        blank_model.model = "  ".into();
        assert!(matches!(
            encode_request(&blank_model, &default_options()),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut zero_max = base.clone();
        zero_max.max_tokens = Some(0);
        assert!(matches!(
            encode_request(&zero_max, &default_options()),
            Err(CoreError::InvalidInput { .. })
        ));

        for bad_temp in [f32::NAN, f32::INFINITY] {
            let mut bad = base.clone();
            bad.temperature = Some(bad_temp);
            assert!(matches!(
                encode_request(&bad, &default_options()),
                Err(CoreError::InvalidInput { .. })
            ));
        }

        let mut bad_tool_input = base.clone();
        bad_tool_input.messages.push(Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: "call_bad".into(),
                name: "bad_tool".into(),
                input: json!(["not", "object"]),
            }],
        });
        assert!(matches!(
            encode_request(&bad_tool_input, &default_options()),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut all_empty = base;
        all_empty.system = Some("只有系统提示".into());
        all_empty.messages = vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: String::new(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Thinking {
                    text: "仅推理".into(),
                    opaque: None,
                }],
            },
        ];
        assert!(matches!(
            encode_request(&all_empty, &default_options()),
            Err(CoreError::InvalidInput { .. })
        ));
    }
}
