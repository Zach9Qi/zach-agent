//! 将协议无关 `ModelRequest` 编码为 OpenAI Responses (`/v1/responses`) 请求 JSON。

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningEffort,
    ReasoningOpaque, Role, ToolResultContent,
};
use serde::Serialize;
use serde_json::Value;

use crate::OpenAiResponsesConfig;

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_response_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<&'a str>,
    input: Vec<WireInputItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<WireReasoningConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    include: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct WireReasoningConfig {
    effort: ReasoningEffort,
    summary: &'static str,
}

#[derive(Debug, Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireInputItem {
    Message {
        role: &'static str,
        content: Vec<WireMessageContent>,
    },
    Reasoning {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        summary: Vec<WireSummaryPart>,
        #[serde(skip_serializing_if = "Option::is_none")]
        encrypted_content: Option<String>,
    },
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    FunctionCallOutput {
        call_id: String,
        output: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireMessageContent {
    InputText { text: String },
    InputImage { image_url: String },
    OutputText { text: String },
}

#[derive(Debug, Serialize)]
struct WireSummaryPart {
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
}

fn encode_image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => {
            format!("data:{media_type};base64,{data}")
        }
        ImageSource::Url { url } => url.clone(),
    }
}

fn encode_user_message(msg: &Message) -> Option<WireInputItem> {
    let mut parts = Vec::with_capacity(msg.content.len());
    for block in &msg.content {
        match block {
            ContentBlock::Text { text } => {
                if !text.is_empty() {
                    parts.push(WireMessageContent::InputText { text: text.clone() });
                }
            }
            ContentBlock::Image { source } => {
                parts.push(WireMessageContent::InputImage {
                    image_url: encode_image_url(source),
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

    Some(WireInputItem::Message {
        role: "user",
        content: parts,
    })
}

fn encode_reasoning_item(
    summary_text: Option<&str>,
    opaque: &ReasoningOpaque,
    stateful: bool,
) -> Option<WireInputItem> {
    // 按 ADR-0007 与 T-015 规范，仅透传同协议载荷；异协议一律丢弃。
    if opaque.protocol != ProtocolKind::OpenAiResponses {
        return None;
    }

    let encrypted_content = (!opaque.payload.is_empty()).then(|| opaque.payload.clone());
    let id = opaque
        .item_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    // 默认无状态模式必须具备 encrypted_content；仅显式 store == Some(true) 允许凭 item_id 回传。
    if stateful {
        if encrypted_content.is_none() && id.is_none() {
            return None;
        }
    } else if encrypted_content.is_none() {
        return None;
    }

    let summary = match summary_text.filter(|t| !t.is_empty()) {
        Some(text) => vec![WireSummaryPart {
            kind: "summary_text",
            text: text.to_owned(),
        }],
        None => Vec::new(),
    };

    Some(WireInputItem::Reasoning {
        id,
        summary,
        encrypted_content,
    })
}

fn encode_assistant_items(
    msg: &Message,
    stateful: bool,
    out: &mut Vec<WireInputItem>,
) -> Result<(), CoreError> {
    for block in &msg.content {
        match block {
            ContentBlock::Thinking { text, opaque } => {
                if let Some(op) = opaque
                    && let Some(item) = encode_reasoning_item(Some(text.as_str()), op, stateful)
                {
                    out.push(item);
                }
            }
            ContentBlock::RedactedThinking { opaque } => {
                if let Some(item) = encode_reasoning_item(None, opaque, stateful) {
                    out.push(item);
                }
            }
            ContentBlock::Text { text } => {
                if !text.is_empty() {
                    out.push(WireInputItem::Message {
                        role: "assistant",
                        content: vec![WireMessageContent::OutputText { text: text.clone() }],
                    });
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
                out.push(WireInputItem::FunctionCall {
                    call_id: id.clone(),
                    name: name.clone(),
                    arguments,
                });
            }
            // 助手消息中不应携带 Image 或 ToolResult，静默过滤。
            ContentBlock::Image { .. } | ContentBlock::ToolResult { .. } => {}
        }
    }
    Ok(())
}

fn encode_tool_items(msg: &Message, out: &mut Vec<WireInputItem>) {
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

        out.push(WireInputItem::FunctionCallOutput {
            call_id: tool_use_id.clone(),
            output: rendered,
        });
    }
}

/// 将协议无关 `ModelRequest` 编码为 OpenAI Responses 请求 JSON。
///
/// Responses API 不支持 `stop`/`stop_sequences` 参数，编码期忽略以避免上游返回 HTTP 400。
pub(crate) fn encode_request(
    request: &ModelRequest,
    config: &OpenAiResponsesConfig,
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
    let previous_response_id = match config.previous_response_id.as_deref() {
        Some(id) if id.trim().is_empty() => {
            return Err(CoreError::InvalidInput {
                message: "previous_response_id 不能为空白字符串".into(),
            });
        }
        other => other,
    };

    let store = config.store.unwrap_or(false);
    let stateful = config.store == Some(true);

    let mut input = Vec::with_capacity(request.messages.len());
    for msg in &request.messages {
        match msg.role {
            Role::User => {
                if let Some(item) = encode_user_message(msg) {
                    input.push(item);
                }
            }
            Role::Assistant => {
                encode_assistant_items(msg, stateful, &mut input)?;
            }
            Role::Tool => {
                encode_tool_items(msg, &mut input);
            }
        }
    }

    if input.is_empty() {
        return Err(CoreError::InvalidInput {
            message: "过滤空内容与推理块后没有可发送的有效输入项".into(),
        });
    }

    let tools = request
        .tools
        .iter()
        .map(|tool| WireTool {
            kind: "function",
            name: &tool.name,
            description: &tool.description,
            parameters: &tool.input_schema,
            strict: tool.strict,
        })
        .collect();

    let instructions = request.system.as_deref().filter(|s| !s.is_empty());

    let (reasoning, include) = match request.reasoning.as_ref().map(|r| r.effort) {
        Some(effort) => (
            Some(WireReasoningConfig {
                effort,
                summary: "auto",
            }),
            vec!["reasoning.encrypted_content"],
        ),
        None => (None, Vec::new()),
    };

    let wire = WireRequest {
        model: &request.model,
        stream: true,
        store,
        previous_response_id,
        instructions,
        input,
        tools,
        max_output_tokens: request.max_tokens,
        temperature: request.temperature,
        reasoning,
        include,
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 OpenAI Responses 请求 JSON 失败: {err}"),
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
    use crate::OpenAiResponsesConfig;

    #[test]
    fn encodes_stateless_request_with_reasoning_roundtrip_foreign_filtering_and_tool_degradation() {
        let request = ModelRequest {
            model: "o4-mini-2025-04-16".into(),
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
                // 仅含 Anthropic 推理块与空文本的 Assistant：过滤后变空，必须静默跳过不触发 InvalidInput。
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
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "redacted_ant_02".into(),
                                item_id: None,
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
                        // 本协议带 item_id 与 encrypted_content：保留
                        ContentBlock::Thinking {
                            text: "先定位关键文件".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_ok_01".into(),
                                item_id: Some("rs_ok_01".into()),
                            }),
                        },
                        // 本协议无 payload 仅带 item_id：默认无状态模式必须丢弃
                        ContentBlock::Thinking {
                            text: "仅含 item_id 无密文".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: String::new(),
                                item_id: Some("rs_only_id".into()),
                            }),
                        },
                        // 无 opaque 的 Thinking：必须丢弃
                        ContentBlock::Thinking {
                            text: "无签名推理".into(),
                            opaque: None,
                        },
                        // 本协议 text 为空但有 encrypted_content：保留且 summary: []
                        ContentBlock::Thinking {
                            text: String::new(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_empty_text".into(),
                                item_id: None,
                            }),
                        },
                        // 本协议 RedactedThinking 带 encrypted_content：保留且 summary: []
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_redacted_02".into(),
                                item_id: Some("rs_redacted_02".into()),
                            },
                        },
                        // 本协议 RedactedThinking 无 payload 仅带 item_id：默认无状态模式必须丢弃
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: String::new(),
                                item_id: Some("rs_redacted_no_enc".into()),
                            },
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
            temperature: Some(0.5),
            stop_sequences: vec!["END".into()],
            reasoning: Some(ReasoningConfig {
                effort: ReasoningEffort::High,
            }),
        };

        let body = encode_request(&request, &OpenAiResponsesConfig::default())
            .expect("默认无状态请求编码应成功");

        assert_eq!(body["model"], "o4-mini-2025-04-16");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["instructions"], "你是桌面开发助手");
        assert_eq!(body["max_output_tokens"], 2048);
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(
            body["reasoning"],
            json!({ "effort": "high", "summary": "auto" })
        );
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert!(body.get("previous_response_id").is_none());
        assert!(body.get("stop").is_none());
        assert!(body.get("stop_sequences").is_none());

        assert_eq!(
            body["tools"],
            json!([
                {
                    "type": "function",
                    "name": "read_file",
                    "description": "读取文件",
                    "parameters": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    },
                    "strict": true
                },
                {
                    "type": "function",
                    "name": "noop",
                    "description": "空操作",
                    "parameters": { "type": "object" }
                }
            ])
        );

        let input = body["input"].as_array().expect("input 必须为数组");
        // 1 user + 3 reasoning(ok_01, empty_text, redacted_02) + 1 assistant msg + 2 function_call + 2 function_call_output = 9
        assert_eq!(input.len(), 9, "input={input:#?}");

        assert_eq!(
            input[0],
            json!({
                "type": "message",
                "role": "user",
                "content": [
                    { "type": "input_text", "text": "请分析这两张图" },
                    { "type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo=" },
                    { "type": "input_image", "image_url": "https://example.invalid/a.png" }
                ]
            })
        );
        assert_eq!(
            input[1],
            json!({
                "type": "reasoning",
                "id": "rs_ok_01",
                "summary": [{ "type": "summary_text", "text": "先定位关键文件" }],
                "encrypted_content": "enc_ok_01"
            })
        );
        assert_eq!(
            input[2],
            json!({
                "type": "reasoning",
                "summary": [],
                "encrypted_content": "enc_empty_text"
            })
        );
        assert_eq!(
            input[3],
            json!({
                "type": "reasoning",
                "id": "rs_redacted_02",
                "summary": [],
                "encrypted_content": "enc_redacted_02"
            })
        );
        assert_eq!(
            input[4],
            json!({
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "我先调用两个工具。" }]
            })
        );
        assert_eq!(
            input[5],
            json!({
                "type": "function_call",
                "call_id": "call_01",
                "name": "read_file",
                "arguments": "{\"path\":\"Cargo.toml\"}"
            })
        );
        assert_eq!(
            input[6],
            json!({
                "type": "function_call",
                "call_id": "call_02",
                "name": "noop",
                "arguments": "{}"
            })
        );
        assert_eq!(
            input[7],
            json!({
                "type": "function_call_output",
                "call_id": "call_01",
                "output": "读取正常\n[image omitted: image/webp]\n[image omitted: url]"
            })
        );
        assert_eq!(
            input[8],
            json!({
                "type": "function_call_output",
                "call_id": "call_02",
                "output": "[tool_error]\n权限不足\n[image omitted: image/jpeg]\n[image omitted: url]"
            })
        );

        let serialized = serde_json::to_string(&body).expect("序列化失败");
        for forbidden in [
            "Anthropic 内部推理",
            "sig_ant_01",
            "redacted_ant_02",
            "rs_only_id",
            "无签名推理",
            "rs_redacted_no_enc",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "不应包含被过滤的推理内容 {forbidden}: {serialized}"
            );
        }
    }

    #[test]
    fn supports_stateful_mode_previous_response_id_and_item_id_only_reasoning() {
        let request = ModelRequest {
            model: "o4-mini".into(),
            system: Some(String::new()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "继续".into(),
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        // 仅带 item_id 无 payload：store == Some(true) 允许回传
                        ContentBlock::Thinking {
                            text: "有状态推理摘要".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: String::new(),
                                item_id: Some("rs_stateful_01".into()),
                            }),
                        },
                        // 仅带 item_id 无 payload 的 RedactedThinking：store == Some(true) 允许回传
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: String::new(),
                                item_id: Some("rs_stateful_02".into()),
                            },
                        },
                        // payload 与 item_id 均空：即使 store == Some(true) 也必须丢弃
                        ContentBlock::Thinking {
                            text: "双空不可回传".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: String::new(),
                                item_id: Some(String::new()),
                            }),
                        },
                        // 异协议：即使 store == Some(true) 也必须丢弃
                        ContentBlock::Thinking {
                            text: "异协议不可回传".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_ant".into(),
                                item_id: Some("rs_fake".into()),
                            }),
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentBlock::ToolResult {
                        tool_use_id: "call_empty".into(),
                        content: vec![ToolResultContent::Text(String::new())],
                        is_error: false,
                    }],
                },
            ],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };

        let stateful_cfg = OpenAiResponsesConfig {
            store: Some(true),
            previous_response_id: Some("resp_prev_99".into()),
            ..OpenAiResponsesConfig::default()
        };

        let body = encode_request(&request, &stateful_cfg).expect("有状态编码应成功");
        let obj = body.as_object().expect("顶层应为对象");
        assert_eq!(body["store"], true);
        assert_eq!(body["previous_response_id"], "resp_prev_99");
        assert!(!obj.contains_key("instructions"));
        assert!(!obj.contains_key("tools"));
        assert!(!obj.contains_key("max_output_tokens"));
        assert!(!obj.contains_key("temperature"));
        assert!(!obj.contains_key("reasoning"));
        assert!(!obj.contains_key("include"));

        let input = body["input"].as_array().expect("input 应为数组");
        assert_eq!(input.len(), 4);
        assert_eq!(
            input[1],
            json!({
                "type": "reasoning",
                "id": "rs_stateful_01",
                "summary": [{ "type": "summary_text", "text": "有状态推理摘要" }]
            })
        );
        assert_eq!(
            input[2],
            json!({
                "type": "reasoning",
                "id": "rs_stateful_02",
                "summary": []
            })
        );
        assert_eq!(
            input[3],
            json!({
                "type": "function_call_output",
                "call_id": "call_empty",
                "output": ""
            })
        );

        // 显式 store: Some(false) 同样走无状态规则，丢弃仅带 item_id 的推理块
        let explicit_stateless = OpenAiResponsesConfig {
            store: Some(false),
            ..OpenAiResponsesConfig::default()
        };
        let body_stateless =
            encode_request(&request, &explicit_stateless).expect("显式无状态编码应成功");
        assert_eq!(body_stateless["store"], false);
        assert_eq!(
            body_stateless["input"]
                .as_array()
                .expect("input 应为数组")
                .len(),
            2
        );
    }

    #[test]
    fn validates_preconditions_and_filters_role_mismatched_blocks() {
        let base = ModelRequest {
            model: "o4-mini".into(),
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
        let cfg = OpenAiResponsesConfig::default();

        // 1. 空白模型名
        let mut blank = base.clone();
        blank.model = "   ".into();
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

        // 4. 空白 previous_response_id
        let bad_prev_cfg = OpenAiResponsesConfig {
            previous_response_id: Some("   ".into()),
            ..OpenAiResponsesConfig::default()
        };
        assert!(matches!(
            encode_request(&base, &bad_prev_cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 5. 非对象 ToolUse.input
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

        // 6. 仅含 system 与过滤后全空消息时返回 InvalidInput
        let mut all_empty = base.clone();
        all_empty.system = Some("仅系统提示".into());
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
                    text: "异协议推理".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig".into(),
                        item_id: None,
                    }),
                }],
            },
        ];
        assert!(matches!(
            encode_request(&all_empty, &cfg),
            Err(CoreError::InvalidInput { .. })
        ));

        // 7. 角色错位块静默过滤
        let mut mismatched = base;
        mismatched.messages = vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Thinking {
                        text: "错位".into(),
                        opaque: None,
                    },
                    ContentBlock::ToolUse {
                        id: "c1".into(),
                        name: "f".into(),
                        input: json!({}),
                    },
                    ContentBlock::Text {
                        text: "有效用户文本".into(),
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Image {
                        source: ImageSource::Url {
                            url: "https://example.invalid/ignored.png".into(),
                        },
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "c1".into(),
                        content: vec![ToolResultContent::Text("ignored".into())],
                        is_error: false,
                    },
                    ContentBlock::Text {
                        text: "有效助手回复".into(),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::Text {
                    text: "错位文本".into(),
                }],
            },
        ];
        let body = encode_request(&mismatched, &cfg).expect("错位块应静默过滤");
        let input = body["input"].as_array().expect("input 应为数组");
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[1]["role"], "assistant");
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
        let cfg = OpenAiResponsesConfig::default();

        let default_body = encode_request(&base, &cfg).expect("None 推理配置应编码成功");
        assert!(default_body.get("reasoning").is_none());
        assert!(default_body.get("include").is_none());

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
            assert_eq!(
                body["reasoning"],
                json!({ "effort": wire, "summary": "auto" })
            );
            assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        }
    }
}
