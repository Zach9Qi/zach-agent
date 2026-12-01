//! 将协议无关 `ModelRequest` 编码为 OpenAI Responses (`/v1/responses`) JSON 请求体。

use agent_core::{
    ContentBlock, CoreError, ImageSource, ModelRequest, ProtocolKind, ReasoningEffort,
    ReasoningOpaque, Role, ToolResultContent,
};
use serde::Serialize;
use serde_json::Value;

/// 开启推理时请求上游回传加密推理载荷，供无状态模式下一轮原样回传。
const INCLUDE_ENCRYPTED_REASONING: &str = "reasoning.encrypted_content";

/// 来自适配器配置、影响线格式的有状态调用选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct EncodeOptions<'a> {
    pub(crate) store: Option<bool>,
    pub(crate) previous_response_id: Option<&'a str>,
}

impl EncodeOptions<'_> {
    fn is_stateful(&self) -> bool {
        self.store == Some(true)
    }
}

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_response_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<&'a str>,
    input: Vec<WireItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<WireReasoning>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    include: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct WireReasoning {
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'static str>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum WireRole {
    User,
    Assistant,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WirePart {
    InputText { text: String },
    InputImage { image_url: String },
    OutputText { text: String },
}

#[derive(Debug, Serialize)]
struct WireSummary {
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireItem {
    Message {
        role: WireRole,
        content: Vec<WirePart>,
    },
    Reasoning {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        summary: Vec<WireSummary>,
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

fn image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => format!("data:{media_type};base64,{data}"),
        ImageSource::Url { url } => url.clone(),
    }
}

fn image_placeholder(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, .. } => format!("[image omitted: {media_type}]"),
        ImageSource::Url { .. } => "[image omitted: url]".to_owned(),
    }
}

fn effort_str(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
    }
}

/// 按 ADR-0007 切换模型规则编码推理 item：仅透传本协议载荷；
/// 无状态模式必须带 `encrypted_content`，有状态模式允许仅凭 `id` 让服务端查回。
fn encode_reasoning(
    text: &str,
    opaque: &ReasoningOpaque,
    options: &EncodeOptions<'_>,
) -> Option<WireItem> {
    if opaque.protocol != ProtocolKind::OpenAiResponses {
        return None;
    }
    let encrypted = (!opaque.payload.is_empty()).then(|| opaque.payload.clone());
    let id = opaque.item_id.clone().filter(|id| !id.is_empty());
    let usable = if options.is_stateful() {
        encrypted.is_some() || id.is_some()
    } else {
        encrypted.is_some()
    };
    if !usable {
        return None;
    }
    let summary = if text.is_empty() {
        Vec::new()
    } else {
        vec![WireSummary {
            kind: "summary_text",
            text: text.to_owned(),
        }]
    };
    Some(WireItem::Reasoning {
        id,
        summary,
        encrypted_content: encrypted,
    })
}

fn encode_tool_output(content: &[ToolResultContent], is_error: bool) -> String {
    let mut pieces: Vec<String> = Vec::with_capacity(content.len());
    for item in content {
        match item {
            ToolResultContent::Text(text) => {
                if !text.is_empty() {
                    pieces.push(text.clone());
                }
            }
            ToolResultContent::Image(source) => pieces.push(image_placeholder(source)),
        }
    }
    let joined = pieces.join("\n");
    if is_error {
        format!("[tool_error]\n{joined}")
    } else {
        joined
    }
}

/// 把一条 IR 消息按块序展平为 Responses input item，追加到 `items`。
fn flatten_message(
    role: Role,
    blocks: &[ContentBlock],
    options: &EncodeOptions<'_>,
    items: &mut Vec<WireItem>,
) {
    // 非 Assistant 的连续文本/图片合并为同一条 user message，遇到工具结果时切断，保持原始顺序。
    let mut pending_user_parts: Vec<WirePart> = Vec::new();
    let flush_user = |parts: &mut Vec<WirePart>, items: &mut Vec<WireItem>| {
        if !parts.is_empty() {
            items.push(WireItem::Message {
                role: WireRole::User,
                content: std::mem::take(parts),
            });
        }
    };

    for block in blocks {
        match (role, block) {
            (Role::Assistant, ContentBlock::Text { text }) => {
                if !text.is_empty() {
                    items.push(WireItem::Message {
                        role: WireRole::Assistant,
                        content: vec![WirePart::OutputText { text: text.clone() }],
                    });
                }
            }
            (Role::Assistant, ContentBlock::Image { source }) => {
                // 助手输出 message 只接受 output_text，图片降级为占位文本而非整条丢弃。
                items.push(WireItem::Message {
                    role: WireRole::Assistant,
                    content: vec![WirePart::OutputText {
                        text: image_placeholder(source),
                    }],
                });
            }
            (Role::Assistant, ContentBlock::ToolUse { id, name, input }) => {
                let arguments = match input {
                    Value::Null => "{}".to_owned(),
                    other => other.to_string(),
                };
                items.push(WireItem::FunctionCall {
                    call_id: id.clone(),
                    name: name.clone(),
                    arguments,
                });
            }
            (Role::Assistant, ContentBlock::Thinking { text, opaque }) => {
                if let Some(item) = opaque
                    .as_ref()
                    .and_then(|op| encode_reasoning(text, op, options))
                {
                    items.push(item);
                }
            }
            (Role::Assistant, ContentBlock::RedactedThinking { opaque }) => {
                if let Some(item) = encode_reasoning("", opaque, options) {
                    items.push(item);
                }
            }
            // 工具结果只能出现在用户侧；推理块只在助手侧回传。
            (Role::Assistant, ContentBlock::ToolResult { .. })
            | (
                Role::User | Role::Tool,
                ContentBlock::ToolUse { .. }
                | ContentBlock::Thinking { .. }
                | ContentBlock::RedactedThinking { .. },
            ) => {}
            (Role::User | Role::Tool, ContentBlock::Text { text }) => {
                if !text.is_empty() {
                    pending_user_parts.push(WirePart::InputText { text: text.clone() });
                }
            }
            (Role::User | Role::Tool, ContentBlock::Image { source }) => {
                pending_user_parts.push(WirePart::InputImage {
                    image_url: image_url(source),
                });
            }
            (
                Role::User | Role::Tool,
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                },
            ) => {
                flush_user(&mut pending_user_parts, items);
                items.push(WireItem::FunctionCallOutput {
                    call_id: tool_use_id.clone(),
                    output: encode_tool_output(content, *is_error),
                });
            }
        }
    }
    flush_user(&mut pending_user_parts, items);
}

/// 将协议无关 `ModelRequest` 编码为 Responses `/v1/responses` 请求 JSON。
///
/// Responses 协议没有停止序列参数，`stop_sequences` 不发送；
/// `reasoning.budget_tokens` 也无对应字段，仅以“开启推理”语义生效。
pub(crate) fn encode_request(
    request: &ModelRequest,
    options: &EncodeOptions<'_>,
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

    let mut input = Vec::with_capacity(request.messages.len());
    for msg in &request.messages {
        flatten_message(msg.role, &msg.content, options, &mut input);
    }
    if input.is_empty() {
        return Err(CoreError::InvalidInput {
            message: "过滤空内容与不可回传推理块后没有可发送的 input item".into(),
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

    let reasoning = request.reasoning.as_ref().map(|cfg| WireReasoning {
        effort: cfg.effort.map(effort_str),
        summary: "auto",
    });
    let include = if reasoning.is_some() {
        vec![INCLUDE_ENCRYPTED_REASONING]
    } else {
        Vec::new()
    };

    let wire = WireRequest {
        model: &request.model,
        stream: true,
        store: options.is_stateful(),
        previous_response_id: options.previous_response_id.filter(|id| !id.is_empty()),
        instructions: request.system.as_deref().filter(|s| !s.is_empty()),
        input,
        tools,
        max_output_tokens: request.max_tokens,
        temperature: request.temperature,
        reasoning,
        include,
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 Responses 请求 JSON 失败: {err}"),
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

    fn opaque(payload: &str, item_id: Option<&str>) -> ReasoningOpaque {
        ReasoningOpaque {
            protocol: ProtocolKind::OpenAiResponses,
            payload: payload.into(),
            item_id: item_id.map(str::to_owned),
        }
    }

    fn base_request(messages: Vec<Message>) -> ModelRequest {
        ModelRequest {
            model: "gpt-5-2025-08-07".into(),
            system: None,
            messages,
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        }
    }

    fn user_text(text: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    /// 覆盖行为规格第 1 条的完整混合请求。
    fn mixed_request() -> ModelRequest {
        ModelRequest {
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: "看看这张截图".into(),
                        },
                        ContentBlock::Text {
                            text: String::new(),
                        },
                        ContentBlock::Image {
                            source: ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            },
                        },
                        ContentBlock::Image {
                            source: ImageSource::Url {
                                url: "https://example.com/a.jpg".into(),
                            },
                        },
                    ],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "先看截图".into(),
                            opaque: Some(opaque("enc_full", Some("rs_full"))),
                        },
                        ContentBlock::Thinking {
                            text: "仅有 id 的推理".into(),
                            opaque: Some(opaque("", Some("rs_id_only"))),
                        },
                        ContentBlock::RedactedThinking {
                            opaque: opaque("enc_redacted", None),
                        },
                        ContentBlock::Text {
                            text: "我来读取文件".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "call_1".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "a.txt" }),
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentBlock::ToolResult {
                        tool_use_id: "call_1".into(),
                        content: vec![
                            ToolResultContent::Text("读取失败".into()),
                            ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/jpeg".into(),
                                data: "/9j/4AAQ".into(),
                            }),
                            ToolResultContent::Image(ImageSource::Url {
                                url: "https://example.com/b.png".into(),
                            }),
                        ],
                        is_error: true,
                    }],
                },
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
                        ContentBlock::Thinking {
                            text: "无载荷推理".into(),
                            opaque: None,
                        },
                    ],
                },
                user_text("继续"),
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
                    name: "pwd".into(),
                    description: "当前目录".into(),
                    input_schema: json!({ "type": "object" }),
                    strict: None,
                },
            ],
            max_tokens: Some(1024),
            temperature: Some(0.5),
            stop_sequences: vec![],
            reasoning: Some(ReasoningConfig {
                effort: Some(ReasoningEffort::High),
                budget_tokens: None,
            }),
            ..base_request(vec![])
        }
    }

    #[test]
    fn encodes_stateless_request_items_and_filters_foreign_or_unpayloaded_reasoning() {
        let encoded =
            encode_request(&mixed_request(), &EncodeOptions::default()).expect("编码应成功");
        let expected = json!({
            "model": "gpt-5-2025-08-07",
            "stream": true,
            "store": false,
            "instructions": "你是桌面开发助手",
            "input": [
                {
                    "type": "message",
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "看看这张截图" },
                        { "type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo=" },
                        { "type": "input_image", "image_url": "https://example.com/a.jpg" }
                    ]
                },
                {
                    "type": "reasoning",
                    "id": "rs_full",
                    "summary": [{ "type": "summary_text", "text": "先看截图" }],
                    "encrypted_content": "enc_full"
                },
                {
                    "type": "reasoning",
                    "summary": [],
                    "encrypted_content": "enc_redacted"
                },
                {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "我来读取文件" }]
                },
                {
                    "type": "function_call",
                    "call_id": "call_1",
                    "name": "read_file",
                    "arguments": "{\"path\":\"a.txt\"}"
                },
                {
                    "type": "function_call_output",
                    "call_id": "call_1",
                    "output": "[tool_error]\n读取失败\n[image omitted: image/jpeg]\n[image omitted: url]"
                },
                {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "继续" }]
                }
            ],
            "tools": [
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
                    "name": "pwd",
                    "description": "当前目录",
                    "parameters": { "type": "object" }
                }
            ],
            "max_output_tokens": 1024,
            "temperature": 0.5,
            "reasoning": { "effort": "high", "summary": "auto" },
            "include": ["reasoning.encrypted_content"]
        });
        assert_eq!(encoded, expected);
    }

    #[test]
    fn stateful_store_true_keeps_item_id_only_reasoning_and_passes_previous_response_id() {
        let options = EncodeOptions {
            store: Some(true),
            previous_response_id: Some("resp_prev_01"),
        };
        let encoded = encode_request(&mixed_request(), &options).expect("编码应成功");
        assert_eq!(encoded["store"], true);
        assert_eq!(encoded["previous_response_id"], "resp_prev_01");
        let reasoning: Vec<&Value> = encoded["input"]
            .as_array()
            .expect("input 应为数组")
            .iter()
            .filter(|item| item["type"] == "reasoning")
            .collect();
        assert_eq!(
            reasoning,
            vec![
                &json!({
                    "type": "reasoning",
                    "id": "rs_full",
                    "summary": [{ "type": "summary_text", "text": "先看截图" }],
                    "encrypted_content": "enc_full"
                }),
                &json!({
                    "type": "reasoning",
                    "id": "rs_id_only",
                    "summary": [{ "type": "summary_text", "text": "仅有 id 的推理" }]
                }),
                &json!({
                    "type": "reasoning",
                    "summary": [],
                    "encrypted_content": "enc_redacted"
                }),
            ]
        );

        // 有状态模式下也不允许无 id 且无载荷的推理块。
        let empty_both = base_request(vec![
            user_text("你好"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::RedactedThinking {
                    opaque: opaque("", None),
                }],
            },
        ]);
        let encoded = encode_request(&empty_both, &options).expect("编码应成功");
        assert_eq!(encoded["input"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn omits_optional_fields_and_rejects_fully_filtered_or_invalid_requests() {
        // 无 system/工具/推理/上限时不发送对应字段；空 system 视同 None。
        let mut minimal = base_request(vec![user_text("你好")]);
        minimal.system = Some(String::new());
        minimal.stop_sequences = vec!["END".into()];
        minimal.reasoning = Some(ReasoningConfig {
            effort: None,
            budget_tokens: Some(2048),
        });
        let encoded = encode_request(&minimal, &EncodeOptions::default()).expect("编码应成功");
        let obj = encoded.as_object().expect("请求应为对象");
        for absent in [
            "instructions",
            "tools",
            "max_output_tokens",
            "temperature",
            "previous_response_id",
            "stop",
            "stop_sequences",
        ] {
            assert!(!obj.contains_key(absent), "不应发送 `{absent}`：{encoded}");
        }
        // 仅有预算无档位时仍开启推理摘要与加密载荷回传，不发送 effort。
        assert_eq!(encoded["reasoning"], json!({ "summary": "auto" }));
        assert_eq!(encoded["include"], json!(["reasoning.encrypted_content"]));

        // 无推理配置时不附带 reasoning/include。
        let plain = encode_request(
            &base_request(vec![user_text("你好")]),
            &EncodeOptions::default(),
        )
        .expect("编码应成功");
        assert!(plain.get("reasoning").is_none());
        assert!(plain.get("include").is_none());

        // 全部消息过滤后 input 为空才报 InvalidInput。
        let only_foreign = base_request(vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: String::new(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Thinking {
                    text: "仅有 id".into(),
                    opaque: Some(opaque("", Some("rs_x"))),
                }],
            },
        ]);
        assert!(matches!(
            encode_request(&only_foreign, &EncodeOptions::default()),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut empty_model = base_request(vec![user_text("你好")]);
        empty_model.model = "  ".into();
        assert!(matches!(
            encode_request(&empty_model, &EncodeOptions::default()),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut zero_max = base_request(vec![user_text("你好")]);
        zero_max.max_tokens = Some(0);
        assert!(matches!(
            encode_request(&zero_max, &EncodeOptions::default()),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut nan_temp = base_request(vec![user_text("你好")]);
        nan_temp.temperature = Some(f32::NAN);
        assert!(matches!(
            encode_request(&nan_temp, &EncodeOptions::default()),
            Err(CoreError::InvalidInput { .. })
        ));
    }

    #[test]
    fn normalizes_null_tool_input_and_handles_empty_tool_output() {
        let request = base_request(vec![
            user_text("执行"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call_null".into(),
                    name: "pwd".into(),
                    input: Value::Null,
                }],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call_null".into(),
                    content: vec![],
                    is_error: false,
                }],
            },
        ]);
        let encoded = encode_request(&request, &EncodeOptions::default()).expect("编码应成功");
        assert_eq!(
            encoded["input"][1],
            json!({ "type": "function_call", "call_id": "call_null", "name": "pwd", "arguments": "{}" })
        );
        assert_eq!(
            encoded["input"][2],
            json!({ "type": "function_call_output", "call_id": "call_null", "output": "" })
        );
    }
}
