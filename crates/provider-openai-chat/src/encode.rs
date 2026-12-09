//! 将协议无关 `ModelRequest` 编码为 OpenAI Chat Completions (`/v1/chat/completions`) 请求 JSON。

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ReasoningEffort, Role,
    ToolResultContent,
};
use serde::Serialize;
use serde_json::Value;

use crate::{MaxTokensParam, OpenAiChatConfig, SystemRole};

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<WireStreamOptions>,
    messages: Vec<WireMessage>,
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
    reasoning_effort: Option<ReasoningEffort>,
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
#[serde(untagged)]
enum WireMessage {
    System {
        role: &'static str,
        content: String,
    },
    User {
        role: &'static str,
        content: WireUserContent,
    },
    Assistant {
        role: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<WireToolCall>,
    },
    Tool {
        role: &'static str,
        tool_call_id: String,
        content: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum WireUserContent {
    Text(String),
    Parts(Vec<WireUserPart>),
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

fn encode_image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => {
            format!("data:{media_type};base64,{data}")
        }
        ImageSource::Url { url } => url.clone(),
    }
}

fn encode_user_message(msg: &Message) -> Option<WireMessage> {
    let mut parts = Vec::with_capacity(msg.content.len());
    for block in &msg.content {
        match block {
            ContentBlock::Text { text } => {
                if !text.is_empty() {
                    parts.push(WireUserPart::Text { text: text.clone() });
                }
            }
            ContentBlock::Image { source } => {
                parts.push(WireUserPart::ImageUrl {
                    image_url: WireImageUrl {
                        url: encode_image_url(source),
                    },
                });
            }
            // 用户消息中不应携带推理或工具块，静默过滤。
            ContentBlock::ToolUse { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. } => {}
        }
    }

    if parts.is_empty() {
        return None;
    }

    let content = if parts.len() == 1 {
        match parts.pop() {
            Some(WireUserPart::Text { text }) => WireUserContent::Text(text),
            Some(other) => WireUserContent::Parts(vec![other]),
            None => return None,
        }
    } else {
        WireUserContent::Parts(parts)
    };

    Some(WireMessage::User {
        role: "user",
        content,
    })
}

fn encode_assistant_message(msg: &Message) -> Result<Option<WireMessage>, CoreError> {
    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();

    for block in &msg.content {
        match block {
            ContentBlock::Text { text } => {
                if !text.is_empty() {
                    text_parts.push(text.as_str());
                }
            }
            ContentBlock::ToolUse { id, name, input } => {
                let arguments = match input {
                    Value::Object(_) => {
                        serde_json::to_string(input).map_err(|err| CoreError::Internal {
                            message: format!("序列化工具 `{name}` 参数失败: {err}"),
                        })?
                    }
                    Value::Null => "{}".to_owned(),
                    _ => {
                        return Err(CoreError::InvalidInput {
                            message: format!("工具调用 `{name}` 的 input 必须为 JSON 对象"),
                        });
                    }
                };
                tool_calls.push(WireToolCall {
                    id: id.clone(),
                    kind: "function",
                    function: WireFunctionCall {
                        name: name.clone(),
                        arguments,
                    },
                });
            }
            // 按 ADR-0007 规则，Chat Completions 出站严格丢弃全部 Thinking 与 RedactedThinking，
            // 绝不降级伪装为普通 assistant 文本；其余角色错位块同样静默过滤。
            ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. }
            | ContentBlock::Image { .. }
            | ContentBlock::ToolResult { .. } => {}
        }
    }

    if text_parts.is_empty() && tool_calls.is_empty() {
        return Ok(None);
    }

    let content = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join("\n"))
    };

    Ok(Some(WireMessage::Assistant {
        role: "assistant",
        content,
        tool_calls,
    }))
}

fn encode_tool_messages(msg: &Message, out: &mut Vec<WireMessage>) {
    for block in &msg.content {
        let ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } = block
        else {
            continue;
        };

        let mut segments = Vec::with_capacity(content.len());
        for item in content {
            match item {
                ToolResultContent::Text(text) => {
                    if !text.is_empty() {
                        segments.push(text.clone());
                    }
                }
                ToolResultContent::Image(ImageSource::Base64 { media_type, .. }) => {
                    segments.push(format!("[image omitted: {media_type}]"));
                }
                ToolResultContent::Image(ImageSource::Url { .. }) => {
                    segments.push("[image omitted: url]".to_owned());
                }
            }
        }

        let joined = segments.join("\n");
        let rendered = if *is_error {
            format!("[tool_error]\n{joined}")
        } else {
            joined
        };

        out.push(WireMessage::Tool {
            role: "tool",
            tool_call_id: tool_use_id.clone(),
            content: rendered,
        });
    }
}

/// 将协议无关 `ModelRequest` 编码为 OpenAI Chat Completions 请求 JSON。
pub(crate) fn encode_request(
    request: &ModelRequest,
    config: &OpenAiChatConfig,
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

    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    if let Some(system) = request.system.as_deref().filter(|s| !s.is_empty()) {
        let role = match config.system_role {
            SystemRole::Developer => "developer",
            SystemRole::System => "system",
        };
        messages.push(WireMessage::System {
            role,
            content: system.to_owned(),
        });
    }

    let mut conversation_count = 0usize;
    for msg in &request.messages {
        match msg.role {
            Role::User => {
                if let Some(encoded) = encode_user_message(msg) {
                    messages.push(encoded);
                    conversation_count += 1;
                }
            }
            Role::Assistant => {
                if let Some(encoded) = encode_assistant_message(msg)? {
                    messages.push(encoded);
                    conversation_count += 1;
                }
            }
            Role::Tool => {
                let before = messages.len();
                encode_tool_messages(msg, &mut messages);
                conversation_count += messages.len() - before;
            }
        }
    }

    if conversation_count == 0 {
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

    let (max_completion_tokens, max_tokens) = match (request.max_tokens, config.max_tokens_param) {
        (Some(n), MaxTokensParam::MaxCompletionTokens) => (Some(n), None),
        (Some(n), MaxTokensParam::MaxTokens) => (None, Some(n)),
        (None, _) => (None, None),
    };

    let stop = request
        .stop_sequences
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();

    let reasoning_effort = request.reasoning.as_ref().map(|r| r.effort);
    let stream_options = config.include_usage.then_some(WireStreamOptions {
        include_usage: true,
    });

    let wire = WireRequest {
        model: &request.model,
        stream: true,
        stream_options,
        messages,
        tools,
        max_completion_tokens,
        max_tokens,
        temperature: request.temperature,
        stop,
        reasoning_effort,
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 OpenAI Chat Completions 请求 JSON 失败: {err}"),
    })
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningConfig,
        ReasoningEffort, ReasoningOpaque, Role, ToolDefinition, ToolResultContent,
    };
    use serde_json::{Value, json};

    use super::encode_request;
    use crate::{MaxTokensParam, OpenAiChatConfig, SystemRole};

    #[test]
    fn encodes_full_request_drops_all_thinking_skips_empty_assistant_and_splits_tool_results() {
        let request = ModelRequest {
            model: "gpt-4o-2024-11-20".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: String::new(),
                        },
                        ContentBlock::Text {
                            text: "请分析这两张图".into(),
                        },
                        ContentBlock::Image {
                            source: ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            },
                        },
                        ContentBlock::Image {
                            source: ImageSource::Url {
                                url: "https://example.invalid/a.png".into(),
                            },
                        },
                    ],
                },
                // 仅含外源/本协议推理块与空文本的 Assistant：过滤后变空，整条必须被跳过。
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "Anthropic 内部推理".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_ant_01".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::Thinking {
                            text: "兼容网关 reasoning_content".into(),
                            opaque: None,
                        },
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_resp_02".into(),
                                item_id: Some("rs_02".into()),
                            },
                        },
                        ContentBlock::Text {
                            text: String::new(),
                        },
                    ],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "绝不可伪装成普通文本的推理".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiChatCompletions,
                                payload: "ignored".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::Text {
                            text: "我先调用两个工具。".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "call_01".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "Cargo.toml" }),
                        },
                        ContentBlock::ToolUse {
                            id: "call_02".into(),
                            name: "noop".into(),
                            input: Value::Null,
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![
                        ContentBlock::ToolResult {
                            tool_use_id: "call_01".into(),
                            content: vec![
                                ToolResultContent::Text("读取正常".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/webp".into(),
                                    data: "UklGRg==".into(),
                                }),
                                ToolResultContent::Image(ImageSource::Url {
                                    url: "https://example.invalid/tool.png".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "call_02".into(),
                            content: vec![
                                ToolResultContent::Text("权限不足".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/jpeg".into(),
                                    data: "/9j/4AAQ".into(),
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
                        "required": ["path"]
                    }),
                    strict: Some(true),
                },
                ToolDefinition {
                    name: "noop".into(),
                    description: "空操作".into(),
                    input_schema: json!({ "type": "object" }),
                    strict: None,
                },
            ],
            max_tokens: Some(2048),
            temperature: Some(0.25),
            stop_sequences: vec!["</done>".into(), "END".into()],
            reasoning: Some(ReasoningConfig {
                effort: ReasoningEffort::High,
            }),
        };

        let body =
            encode_request(&request, &OpenAiChatConfig::default()).expect("编码合法请求应成功");
        assert_eq!(body["model"], "gpt-4o-2024-11-20");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"], json!({ "include_usage": true }));
        assert_eq!(body["max_completion_tokens"], 2048);
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["temperature"], 0.25);
        assert_eq!(body["stop"], json!(["</done>", "END"]));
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
                            "required": ["path"]
                        },
                        "strict": true
                    }
                },
                {
                    "type": "function",
                    "function": {
                        "name": "noop",
                        "description": "空操作",
                        "parameters": { "type": "object" }
                    }
                }
            ])
        );

        let messages = body["messages"].as_array().expect("messages 必须为数组");
        // system(developer) + user + assistant(跳过变空的那条) + 2 条 tool = 5 条
        assert_eq!(messages.len(), 5);

        assert_eq!(
            messages[0],
            json!({ "role": "developer", "content": "你是桌面开发助手" })
        );
        assert_eq!(
            messages[1],
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "请分析这两张图" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0KGgo=" } },
                    { "type": "image_url", "image_url": { "url": "https://example.invalid/a.png" } }
                ]
            })
        );
        assert_eq!(
            messages[2],
            json!({
                "role": "assistant",
                "content": "我先调用两个工具。",
                "tool_calls": [
                    {
                        "id": "call_01",
                        "type": "function",
                        "function": {
                            "name": "read_file",
                            "arguments": "{\"path\":\"Cargo.toml\"}"
                        }
                    },
                    {
                        "id": "call_02",
                        "type": "function",
                        "function": {
                            "name": "noop",
                            "arguments": "{}"
                        }
                    }
                ]
            })
        );
        assert_eq!(
            messages[3],
            json!({
                "role": "tool",
                "tool_call_id": "call_01",
                "content": "读取正常\n[image omitted: image/webp]\n[image omitted: url]"
            })
        );
        assert_eq!(
            messages[4],
            json!({
                "role": "tool",
                "tool_call_id": "call_02",
                "content": "[tool_error]\n权限不足\n[image omitted: image/jpeg]"
            })
        );

        let serialized = serde_json::to_string(&body).expect("序列化失败");
        assert!(
            !serialized.contains("绝不可伪装成普通文本的推理"),
            "不得把 Thinking 文本混入出站请求：{serialized}"
        );
        assert!(!serialized.contains("Anthropic 内部推理"));
    }

    #[test]
    fn supports_compat_options_and_omits_optional_fields() {
        let req = ModelRequest {
            model: "deepseek-chat".into(),
            system: Some("系统提示".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "你好".into(),
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::ToolUse {
                        id: "call_only".into(),
                        name: "ping".into(),
                        input: json!({}),
                    }],
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentBlock::ToolResult {
                        tool_use_id: "call_only".into(),
                        content: vec![ToolResultContent::Text(String::new())],
                        is_error: false,
                    }],
                },
            ],
            tools: vec![],
            max_tokens: Some(512),
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };

        let compat_cfg = OpenAiChatConfig {
            system_role: SystemRole::System,
            max_tokens_param: MaxTokensParam::MaxTokens,
            include_usage: false,
            ..OpenAiChatConfig::default()
        };

        let body = encode_request(&req, &compat_cfg).expect("兼容模式编码应成功");
        let obj = body.as_object().expect("应为对象");
        assert!(!obj.contains_key("stream_options"));
        assert!(!obj.contains_key("max_completion_tokens"));
        assert_eq!(body["max_tokens"], 512);
        assert!(!obj.contains_key("tools"));
        assert!(!obj.contains_key("temperature"));
        assert!(!obj.contains_key("stop"));
        assert!(!obj.contains_key("reasoning_effort"));
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(
            body["messages"][1],
            json!({ "role": "user", "content": "你好" })
        );
        // 纯 tool_calls 的 assistant 不带冗余空 content
        assert!(body["messages"][2].get("content").is_none());
        // 空输出 ToolResult 仍必须保留对应 tool 消息以维持 tool_call_id 配对
        assert_eq!(
            body["messages"][3],
            json!({ "role": "tool", "tool_call_id": "call_only", "content": "" })
        );

        // system: Some("") 不得生成空 developer/system 消息
        let mut empty_sys_req = req;
        empty_sys_req.system = Some(String::new());
        let empty_sys_body =
            encode_request(&empty_sys_req, &compat_cfg).expect("空 system 应正常编码");
        assert_eq!(empty_sys_body["messages"][0]["role"], "user");
        assert_eq!(
            empty_sys_body["messages"]
                .as_array()
                .expect("messages 必须为数组")
                .len(),
            3
        );
    }

    #[test]
    fn validates_preconditions_and_filters_role_mismatched_blocks() {
        let base = ModelRequest {
            model: "gpt-4o".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "hi".into() }],
            }],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        let cfg = OpenAiChatConfig::default();

        // 1. 空白模型名
        let mut blank = base.clone();
        blank.model = "  ".into();
        assert!(matches!(
            encode_request(&blank, &cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 2. max_tokens == 0
        let mut zero_max = base.clone();
        zero_max.max_tokens = Some(0);
        assert!(matches!(
            encode_request(&zero_max, &cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 3. 非有限温度
        for bad_temp in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bad = base.clone();
            bad.temperature = Some(bad_temp);
            assert!(matches!(
                encode_request(&bad, &cfg),
                Err(CoreError::InvalidInput { .. })
            ));
        }

        // 4. 非对象 ToolUse.input
        let mut bad_input = base.clone();
        bad_input.messages.push(Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: "call_bad".into(),
                name: "bad".into(),
                input: json!(["not", "object"]),
            }],
        });
        assert!(matches!(
            encode_request(&bad_input, &cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 5. 仅含 system 与全空消息时报错
        let mut only_system = base.clone();
        only_system.system = Some("仅系统提示".into());
        only_system.messages = vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: String::new(),
            }],
        }];
        assert!(matches!(
            encode_request(&only_system, &cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 6. 角色错位块静默过滤
        let mut mismatched = base;
        mismatched.messages = vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Thinking {
                        text: "错位思考".into(),
                        opaque: None,
                    },
                    ContentBlock::ToolUse {
                        id: "u1".into(),
                        name: "bad".into(),
                        input: json!({}),
                    },
                    ContentBlock::Text {
                        text: "合法用户输入".into(),
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "x".into(),
                        content: vec![ToolResultContent::Text("错位结果".into())],
                        is_error: false,
                    },
                    ContentBlock::Text {
                        text: "合法助手回复".into(),
                    },
                ],
            },
        ];
        let encoded = encode_request(&mismatched, &cfg).expect("合法部分应正常编码");
        assert_eq!(
            encoded["messages"],
            json!([
                { "role": "user", "content": "合法用户输入" },
                { "role": "assistant", "content": "合法助手回复" }
            ])
        );

        // 7. 仅含单张图片的 User 消息不可被误弹出丢失，多段纯文本保留为 parts 数组
        let image_only_and_multi_text = ModelRequest {
            model: "gpt-4o".into(),
            system: None,
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Image {
                        source: ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "AAAA".into(),
                        },
                    }],
                },
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: "第一段".into(),
                        },
                        ContentBlock::Text {
                            text: "第二段".into(),
                        },
                    ],
                },
            ],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        let encoded_img =
            encode_request(&image_only_and_multi_text, &cfg).expect("纯图片与多段文本应编码成功");
        assert_eq!(
            encoded_img["messages"],
            json!([
                {
                    "role": "user",
                    "content": [
                        { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "第一段" },
                        { "type": "text", "text": "第二段" }
                    ]
                }
            ])
        );
    }

    #[test]
    fn encodes_all_seven_reasoning_efforts_and_omits_when_none() {
        let base = ModelRequest {
            model: "gpt-5".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "hi".into() }],
            }],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        let cfg = OpenAiChatConfig::default();

        let default_body = encode_request(&base, &cfg).expect("None 推理配置应编码成功");
        assert!(default_body.get("reasoning_effort").is_none());

        for (effort, wire) in [
            (ReasoningEffort::Off, "none"),
            (ReasoningEffort::Minimal, "minimal"),
            (ReasoningEffort::Low, "low"),
            (ReasoningEffort::Medium, "medium"),
            (ReasoningEffort::High, "high"),
            (ReasoningEffort::XHigh, "xhigh"),
            (ReasoningEffort::Max, "max"),
        ] {
            let mut req = base.clone();
            req.reasoning = Some(ReasoningConfig { effort });
            let body = encode_request(&req, &cfg).expect("七档均应原样编码成功");
            assert_eq!(body["reasoning_effort"], wire);
        }
    }
}
