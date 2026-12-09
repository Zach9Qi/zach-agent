//! 将协议无关 `ModelRequest` 编码为 Anthropic Messages (`/v1/messages`) JSON 请求体。

use agent_core::{
    ContentBlock, CoreError, ImageSource, ModelRequest, ProtocolKind, ReasoningEffort, Role,
    ToolResultContent,
};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum WireRole {
    User,
    Assistant,
}

/// 提示缓存断点，固定使用官方默认 5 分钟 TTL。
#[derive(Debug, Clone, Copy, Serialize)]
struct WireCacheControl {
    #[serde(rename = "type")]
    kind: &'static str,
}

const EPHEMERAL: WireCacheControl = WireCacheControl { kind: "ephemeral" };

#[derive(Debug, Serialize)]
struct WireSystemBlock<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
    cache_control: WireCacheControl,
}

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    stream: bool,
    /// 顶层自动缓存：服务端把断点放在最后一个可缓存块并随对话前移。
    cache_control: WireCacheControl,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<[WireSystemBlock<'a>; 1]>,
    messages: Vec<WireMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stop_sequences: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<WireThinkingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<WireOutputConfig>,
}

#[derive(Debug, Serialize)]
struct WireThinkingConfig {
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Debug, Serialize)]
struct WireOutputConfig {
    effort: ReasoningEffort,
}

#[derive(Debug, Serialize)]
struct WireTool<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<WireCacheControl>,
}

#[derive(Debug, Serialize)]
struct WireMessage {
    role: WireRole,
    content: Vec<WireContentBlock>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireImageSource {
    Base64 { media_type: String, data: String },
    Url { url: String },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireToolResultPart {
    Text { text: String },
    Image { source: WireImageSource },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireContentBlock {
    Text {
        text: String,
    },
    Image {
        source: WireImageSource,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        is_error: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        content: Vec<WireToolResultPart>,
    },
    Thinking {
        thinking: String,
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
}

fn encode_image_source(source: &ImageSource) -> WireImageSource {
    match source {
        ImageSource::Base64 { media_type, data } => WireImageSource::Base64 {
            media_type: media_type.clone(),
            data: data.clone(),
        },
        ImageSource::Url { url } => WireImageSource::Url { url: url.clone() },
    }
}

fn encode_block(role: Role, block: &ContentBlock) -> Result<Option<WireContentBlock>, CoreError> {
    match block {
        ContentBlock::Text { text } => {
            if text.is_empty() {
                Ok(None)
            } else {
                Ok(Some(WireContentBlock::Text { text: text.clone() }))
            }
        }
        ContentBlock::Image { source } => Ok(Some(WireContentBlock::Image {
            source: encode_image_source(source),
        })),
        ContentBlock::ToolUse { id, name, input } => {
            if role != Role::Assistant {
                return Ok(None);
            }
            let normalized_input = match input {
                Value::Object(_) => input.clone(),
                Value::Null => Value::Object(Map::new()),
                _ => {
                    return Err(CoreError::InvalidInput {
                        message: format!("工具调用 `{name}` 的 input 必须为 JSON 对象"),
                    });
                }
            };
            Ok(Some(WireContentBlock::ToolUse {
                id: id.clone(),
                name: name.clone(),
                input: normalized_input,
            }))
        }
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            if role == Role::Assistant {
                return Ok(None);
            }
            let mut parts = Vec::with_capacity(content.len());
            for item in content {
                match item {
                    ToolResultContent::Text(text) => {
                        // Anthropic 拒绝非空数组里的空文本块；空工具输出通过省略 content 表达。
                        if !text.is_empty() {
                            parts.push(WireToolResultPart::Text { text: text.clone() });
                        }
                    }
                    ToolResultContent::Image(source) => {
                        parts.push(WireToolResultPart::Image {
                            source: encode_image_source(source),
                        });
                    }
                }
            }
            Ok(Some(WireContentBlock::ToolResult {
                tool_use_id: tool_use_id.clone(),
                is_error: *is_error,
                content: parts,
            }))
        }
        ContentBlock::Thinking { text, opaque } => {
            if role != Role::Assistant {
                return Ok(None);
            }
            let Some(op) = opaque else {
                return Ok(None);
            };
            if op.protocol != ProtocolKind::AnthropicMessages || op.payload.is_empty() {
                return Ok(None);
            }
            Ok(Some(WireContentBlock::Thinking {
                thinking: text.clone(),
                signature: op.payload.clone(),
            }))
        }
        ContentBlock::RedactedThinking { opaque } => {
            if role != Role::Assistant
                || opaque.protocol != ProtocolKind::AnthropicMessages
                || opaque.payload.is_empty()
            {
                return Ok(None);
            }
            Ok(Some(WireContentBlock::RedactedThinking {
                data: opaque.payload.clone(),
            }))
        }
    }
}

/// 将协议无关 `ModelRequest` 编码为 Anthropic `/v1/messages` 请求 JSON。
pub(crate) fn encode_request(request: &ModelRequest) -> Result<Value, CoreError> {
    if request.model.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "模型名称不能为空".into(),
        });
    }
    let effort = request.reasoning.as_ref().map(|r| r.effort);
    if let Some(level) = effort {
        if !ProtocolKind::AnthropicMessages
            .supported_reasoning_efforts()
            .contains(&level)
        {
            return Err(CoreError::InvalidInput {
                message: format!("Anthropic Messages 协议不支持推理强度档位 `{level:?}`"),
            });
        }
        if request.temperature.is_some() {
            return Err(CoreError::InvalidInput {
                message: "Anthropic Messages 启用推理强度时不能同时设置 temperature".into(),
            });
        }
    }
    let max_tokens = request
        .max_tokens
        .unwrap_or_else(|| crate::default_max_tokens(effort));
    if max_tokens == 0 {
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

    let mut messages: Vec<WireMessage> = Vec::with_capacity(request.messages.len());
    for msg in &request.messages {
        let wire_role = match msg.role {
            Role::User | Role::Tool => WireRole::User,
            Role::Assistant => WireRole::Assistant,
        };
        let mut blocks = Vec::with_capacity(msg.content.len());
        for block in &msg.content {
            if let Some(encoded) = encode_block(msg.role, block)? {
                blocks.push(encoded);
            }
        }
        // 过滤异协议/无签名推理块与空文本后若变空，整条跳过，绝不发出 `content: []`。
        if blocks.is_empty() {
            continue;
        }
        if let Some(last) = messages.last_mut()
            && last.role == wire_role
        {
            last.content.extend(blocks);
        } else {
            messages.push(WireMessage {
                role: wire_role,
                content: blocks,
            });
        }
    }

    // Anthropic 要求同一条 user 消息里的 tool_result 块位于普通文本/图片之前。
    for msg in &mut messages {
        if msg.role == WireRole::User
            && msg
                .content
                .iter()
                .any(|b| matches!(b, WireContentBlock::ToolResult { .. }))
        {
            let mut tool_results = Vec::new();
            let mut others = Vec::new();
            for block in msg.content.drain(..) {
                if matches!(block, WireContentBlock::ToolResult { .. }) {
                    tool_results.push(block);
                } else {
                    others.push(block);
                }
            }
            tool_results.extend(others);
            msg.content = tool_results;
        }
    }

    if messages.is_empty() {
        return Err(CoreError::InvalidInput {
            message: "过滤空内容与异协议推理块后没有可发送的有效消息".into(),
        });
    }
    if messages[0].role != WireRole::User {
        return Err(CoreError::InvalidInput {
            message: "Anthropic Messages 首条有效消息角色必须为 user".into(),
        });
    }

    // 稳定断点覆盖不随上下文裁剪变化的前缀（tools -> system）：有 system 时打在 system 块上，
    // 否则打在最后一个工具定义上；消息侧断点交给顶层自动缓存，显式断点至多 1 个。
    let system = request
        .system
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|text| {
            [WireSystemBlock {
                kind: "text",
                text,
                cache_control: EPHEMERAL,
            }]
        });
    let last_tool = request.tools.len().checked_sub(1);
    let tools = request
        .tools
        .iter()
        .enumerate()
        .map(|(index, tool)| WireTool {
            name: &tool.name,
            description: &tool.description,
            input_schema: &tool.input_schema,
            cache_control: (system.is_none() && Some(index) == last_tool).then_some(EPHEMERAL),
        })
        .collect();
    let stop_sequences = request.stop_sequences.iter().map(String::as_str).collect();
    let (thinking, output_config) = match effort {
        Some(effort) => (
            Some(WireThinkingConfig { kind: "adaptive" }),
            Some(WireOutputConfig { effort }),
        ),
        None => (None, None),
    };

    let wire = WireRequest {
        model: &request.model,
        max_tokens,
        stream: true,
        cache_control: EPHEMERAL,
        system,
        messages,
        tools,
        temperature: request.temperature,
        stop_sequences,
        thinking,
        output_config,
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 Anthropic 请求 JSON 失败: {err}"),
    })
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use agent_core::{
        ContentBlock, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningConfig,
        ReasoningEffort, ReasoningOpaque, Role, ToolDefinition, ToolResultContent,
    };
    use serde_json::{Value, json};

    use super::encode_request;
    use crate::default_max_tokens;

    /// 递归统计 JSON 中 `cache_control` 键的出现次数（含顶层自动断点）。
    fn count_cache_controls(value: &Value) -> usize {
        match value {
            Value::Object(map) => map
                .iter()
                .map(|(key, child)| {
                    usize::from(key == "cache_control") + count_cache_controls(child)
                })
                .sum(),
            Value::Array(items) => items.iter().map(count_cache_controls).sum(),
            _ => 0,
        }
    }

    fn tool(name: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.into(),
            description: format!("{name} 工具"),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn multi_step_request(system: Option<&str>, tools: Vec<ToolDefinition>) -> ModelRequest {
        ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: system.map(Into::into),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "读取配置".into(),
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "先读文件".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_cache".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::Text {
                            text: "我来读取".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "toolu_c1".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "a.toml" }),
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentBlock::ToolResult {
                        tool_use_id: "toolu_c1".into(),
                        content: vec![
                            ToolResultContent::Text("key = 1".into()),
                            ToolResultContent::Image(ImageSource::Url {
                                url: "https://example.invalid/b.png".into(),
                            }),
                        ],
                        is_error: false,
                    }],
                },
            ],
            tools,
            max_tokens: Some(256),
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        }
    }

    #[test]
    fn enables_automatic_caching_with_one_stable_breakpoint() {
        // 1. 有 system 有工具：稳定断点落在 system 数组块上，工具定义不带断点。
        let body = encode_request(&multi_step_request(
            Some("系统提示"),
            vec![tool("read_file"), tool("list_dir")],
        ))
        .expect("编码应成功");
        assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(
            body["system"],
            json!([{
                "type": "text",
                "text": "系统提示",
                "cache_control": { "type": "ephemeral" }
            }])
        );
        for tool in body["tools"].as_array().expect("tools 应为数组") {
            assert!(
                tool.get("cache_control").is_none(),
                "有 system 时工具不带断点"
            );
        }
        assert_eq!(count_cache_controls(&body), 2);
        assert_eq!(count_cache_controls(&body["messages"]), 0, "消息块不带断点");

        // 2. system 为空串或 None 且有工具：仅最后一个工具带稳定断点。
        for system in [Some(""), None] {
            let body = encode_request(&multi_step_request(
                system,
                vec![tool("read_file"), tool("list_dir"), tool("grep")],
            ))
            .expect("编码应成功");
            let obj = body.as_object().expect("请求体必须为 JSON 对象");
            assert!(!obj.contains_key("system"));
            assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
            let tools = body["tools"].as_array().expect("tools 应为数组");
            assert_eq!(tools.len(), 3);
            assert!(tools[0].get("cache_control").is_none());
            assert!(tools[1].get("cache_control").is_none());
            assert_eq!(tools[2]["cache_control"], json!({ "type": "ephemeral" }));
            assert_eq!(tools[2]["name"], "grep");
            assert_eq!(count_cache_controls(&body), 2);
            assert_eq!(count_cache_controls(&body["messages"]), 0);
        }

        // 3. 无 system 无工具：只有顶层自动断点。
        let body = encode_request(&multi_step_request(None, vec![])).expect("编码应成功");
        let obj = body.as_object().expect("请求体必须为 JSON 对象");
        assert!(!obj.contains_key("system"));
        assert!(!obj.contains_key("tools"));
        assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(count_cache_controls(&body), 1);
    }

    #[test]
    fn encodes_full_request_filters_foreign_thinking_and_merges_adjacent_users() {
        let request = ModelRequest {
            model: "claude-sonnet-4-5-20250929".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: String::new(),
                        },
                        ContentBlock::Text {
                            text: "第一段用户问题".into(),
                        },
                    ],
                },
                // 仅含外源推理块与空文本的 Assistant 消息：过滤后变空，必须被整条跳过，
                // 并让两侧的 User 消息重新合并为一条 user 消息。
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "OpenAI Responses 内部推理".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_responses_01".into(),
                                item_id: Some("rs_01".into()),
                            }),
                        },
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::OpenAiResponses,
                                payload: "enc_redacted_02".into(),
                                item_id: None,
                            },
                        },
                        ContentBlock::Thinking {
                            text: "无签名思考".into(),
                            opaque: None,
                        },
                        ContentBlock::Text {
                            text: String::new(),
                        },
                    ],
                },
                Message {
                    role: Role::User,
                    content: vec![
                        ContentBlock::Text {
                            text: "补充第二段问题".into(),
                        },
                        ContentBlock::Image {
                            source: ImageSource::Url {
                                url: "https://example.invalid/a.png".into(),
                            },
                        },
                    ],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Thinking {
                            text: "保留的本协议思考".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_valid_001".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::Thinking {
                            text: "空签名应被丢弃".into(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: String::new(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::RedactedThinking {
                            opaque: ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "redacted_valid_002".into(),
                                item_id: None,
                            },
                        },
                        ContentBlock::ToolUse {
                            id: "toolu_01".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "Cargo.toml" }),
                        },
                    ],
                },
                Message {
                    role: Role::Tool,
                    content: vec![
                        ContentBlock::ToolResult {
                            tool_use_id: "toolu_01".into(),
                            content: vec![
                                ToolResultContent::Text("内容正常".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/png".into(),
                                    data: "iVBORw0KGgo=".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "toolu_02".into(),
                            content: vec![ToolResultContent::Text("失败".into())],
                            is_error: true,
                        },
                    ],
                },
            ],
            tools: vec![ToolDefinition {
                name: "read_file".into(),
                description: "读取文件".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "path": { "type": "string" } }
                }),
                strict: Some(true),
            }],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec!["</done>".into()],
            reasoning: Some(ReasoningConfig {
                effort: ReasoningEffort::High,
            }),
        };

        let body = encode_request(&request).expect("编码合法请求应成功");
        assert_eq!(body["model"], "claude-sonnet-4-5-20250929");
        assert_eq!(
            body["max_tokens"],
            default_max_tokens(Some(ReasoningEffort::High))
        );
        assert_eq!(body["max_tokens"], 32_000);
        assert_eq!(body["stream"], true);
        assert_eq!(
            body["system"],
            json!([{
                "type": "text",
                "text": "你是桌面开发助手",
                "cache_control": { "type": "ephemeral" }
            }])
        );
        assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(body["stop_sequences"], json!(["</done>"]));
        assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
        assert_eq!(body["output_config"], json!({ "effort": "high" }));
        // Anthropic 忽略 strict 字段
        assert_eq!(
            body["tools"],
            json!([{
                "name": "read_file",
                "description": "读取文件",
                "input_schema": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } }
                }
            }])
        );

        let messages = body["messages"].as_array().expect("messages 必须为数组");
        // 原本 5 条消息，中间变空的 Assistant 被跳过、两侧 User 自动合并 -> 剩余 3 条（user / assistant / user）
        assert_eq!(messages.len(), 3);
        for msg in messages {
            let content = msg["content"].as_array().expect("content 必须为数组");
            assert!(!content.is_empty(), "绝不发出 content: []");
        }

        // 第 0 条：合并后的 user 消息（不含冗余空 Text("")）
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(
            messages[0]["content"],
            json!([
                { "type": "text", "text": "第一段用户问题" },
                { "type": "text", "text": "补充第二段问题" },
                {
                    "type": "image",
                    "source": { "type": "url", "url": "https://example.invalid/a.png" }
                }
            ])
        );

        // 第 1 条：assistant 仅保留本协议有签名 thinking、本协议 redacted_thinking 与 tool_use
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(
            messages[1]["content"],
            json!([
                {
                    "type": "thinking",
                    "thinking": "保留的本协议思考",
                    "signature": "sig_valid_001"
                },
                {
                    "type": "redacted_thinking",
                    "data": "redacted_valid_002"
                },
                {
                    "type": "tool_use",
                    "id": "toolu_01",
                    "name": "read_file",
                    "input": { "path": "Cargo.toml" }
                }
            ])
        );

        // 第 2 条：Role::Tool 转为 user 轮的 tool_result 数组
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(
            messages[2]["content"],
            json!([
                {
                    "type": "tool_result",
                    "tool_use_id": "toolu_01",
                    "is_error": false,
                    "content": [
                        { "type": "text", "text": "内容正常" },
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": "iVBORw0KGgo="
                            }
                        }
                    ]
                },
                {
                    "type": "tool_result",
                    "tool_use_id": "toolu_02",
                    "is_error": true,
                    "content": [
                        { "type": "text", "text": "失败" }
                    ]
                }
            ])
        );
    }

    #[test]
    fn omits_empty_optional_fields_and_rejects_all_empty_messages() {
        let minimal = ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: Some(String::new()),
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "你好".into(),
                }],
            }],
            tools: vec![],
            max_tokens: Some(1024),
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        let encoded = encode_request(&minimal).expect("最小请求应编码成功");
        let obj = encoded.as_object().expect("请求体必须为 JSON 对象");
        // 无 system 无工具时只保留顶层自动缓存断点。
        assert_eq!(encoded["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(count_cache_controls(&encoded), 1);
        assert!(!obj.contains_key("system"));
        assert!(!obj.contains_key("tools"));
        assert!(!obj.contains_key("temperature"));
        assert!(!obj.contains_key("stop_sequences"));
        assert!(!obj.contains_key("thinking"));
        assert!(!obj.contains_key("output_config"));
        assert_eq!(encoded["max_tokens"], Value::from(1024));

        let empty_after_filter = ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: String::new(),
                }],
            }],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        assert!(encode_request(&empty_after_filter).is_err());
    }

    #[test]
    fn handles_empty_tool_result_null_tool_input_and_user_tool_ordering() {
        let req = ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: None,
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "执行空输出工具".into(),
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        // 空思考文本但携带合法本协议签名时必须保留。
                        ContentBlock::Thinking {
                            text: String::new(),
                            opaque: Some(ReasoningOpaque {
                                protocol: ProtocolKind::AnthropicMessages,
                                payload: "sig_empty_text".into(),
                                item_id: None,
                            }),
                        },
                        ContentBlock::ToolUse {
                            id: "toolu_null".into(),
                            name: "noop".into(),
                            input: Value::Null,
                        },
                    ],
                },
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "附加说明".into(),
                    }],
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentBlock::ToolResult {
                        tool_use_id: "toolu_null".into(),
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
        let body = encode_request(&req).expect("编码应成功");
        assert_eq!(
            body["messages"][1]["content"],
            json!([
                { "type": "thinking", "thinking": "", "signature": "sig_empty_text" },
                { "type": "tool_use", "id": "toolu_null", "name": "noop", "input": {} }
            ])
        );
        // 合并后的 user 轮中 tool_result 必须排在 text 之前，且空输出不发 content: []
        assert_eq!(
            body["messages"][2]["content"],
            json!([
                { "type": "tool_result", "tool_use_id": "toolu_null", "is_error": false },
                { "type": "text", "text": "附加说明" }
            ])
        );
    }

    #[test]
    fn validates_preconditions_and_drops_role_mismatched_or_empty_redacted_blocks() {
        let base = ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text { text: "hi".into() }],
            }],
            tools: vec![],
            max_tokens: Some(128),
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };

        // 1. 空白模型名
        let mut blank_model = base.clone();
        blank_model.model = "   ".into();
        assert!(matches!(
            encode_request(&blank_model),
            Err(agent_core::CoreError::InvalidInput { .. })
        ));

        // 2. max_tokens == 0
        let mut zero_max = base.clone();
        zero_max.max_tokens = Some(0);
        assert!(matches!(
            encode_request(&zero_max),
            Err(agent_core::CoreError::InvalidInput { .. })
        ));

        // 3. 非有限温度（NaN / Infinity）
        for bad_temp in [f32::NAN, f32::INFINITY] {
            let mut bad = base.clone();
            bad.temperature = Some(bad_temp);
            assert!(matches!(
                encode_request(&bad),
                Err(agent_core::CoreError::InvalidInput { .. })
            ));
        }

        // 4. 非对象 ToolUse.input
        let mut bad_tool_input = base.clone();
        bad_tool_input.messages.push(Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: "toolu_bad".into(),
                name: "bad_tool".into(),
                input: json!(["not", "an", "object"]),
            }],
        });
        assert!(matches!(
            encode_request(&bad_tool_input),
            Err(agent_core::CoreError::InvalidInput { .. })
        ));

        // 5. 过滤空消息后首条有效消息为 Assistant
        let mut leading_assistant = base.clone();
        leading_assistant.messages = vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: String::new(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "先说话".into(),
                }],
            },
        ];
        assert!(matches!(
            encode_request(&leading_assistant),
            Err(agent_core::CoreError::InvalidInput { .. })
        ));

        // 6. 角色错位内容块与空 payload RedactedThinking 被静默过滤
        let mut mismatched = base;
        mismatched.messages = vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Thinking {
                        text: "user 不得携带 thinking".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_user".into(),
                            item_id: None,
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "redacted_user".into(),
                            item_id: None,
                        },
                    },
                    ContentBlock::ToolUse {
                        id: "toolu_user".into(),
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
                        tool_use_id: "toolu_wrong".into(),
                        content: vec![ToolResultContent::Text("不应出现在 assistant".into())],
                        is_error: false,
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: String::new(),
                            item_id: None,
                        },
                    },
                    ContentBlock::Text {
                        text: "合法助手回复".into(),
                    },
                ],
            },
        ];
        let body = encode_request(&mismatched).expect("错位块过滤后应成功");
        assert_eq!(
            body["messages"],
            json!([
                { "role": "user", "content": [{ "type": "text", "text": "合法用户输入" }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "合法助手回复" }] }
            ])
        );
    }

    #[test]
    fn encodes_all_five_efforts_default_max_tokens_and_rejects_unsupported_or_temp_conflict() {
        let base = ModelRequest {
            model: "claude-opus-4-7".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "分析方案".into(),
                }],
            }],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };

        // 1. reasoning = None：不发 thinking 与 output_config，默认 max_tokens = 32_000，且允许 temperature。
        let mut with_temp = base.clone();
        with_temp.temperature = Some(0.25);
        let default_body = encode_request(&with_temp).expect("无推理配置带温度应编码成功");
        let default_obj = default_body.as_object().expect("应为对象");
        assert!(!default_obj.contains_key("thinking"));
        assert!(!default_obj.contains_key("output_config"));
        assert_eq!(default_body["max_tokens"], 32_000);
        assert_eq!(default_body["temperature"], 0.25);
        assert_eq!(default_max_tokens(None), 32_000);

        // 2. 五个支持档位逐项断言 adaptive thinking、output_config.effort 与默认 max_tokens。
        for (effort, wire, expected_max) in [
            (ReasoningEffort::Low, "low", 32_000u32),
            (ReasoningEffort::Medium, "medium", 32_000),
            (ReasoningEffort::High, "high", 32_000),
            (ReasoningEffort::XHigh, "xhigh", 64_000),
            (ReasoningEffort::Max, "max", 64_000),
        ] {
            let mut req = base.clone();
            req.reasoning = Some(ReasoningConfig { effort });
            let body = encode_request(&req).expect("合法档位应编码成功");
            assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
            assert_eq!(body["output_config"], json!({ "effort": wire }));
            assert_eq!(body["max_tokens"], expected_max);
            assert_eq!(default_max_tokens(Some(effort)), expected_max);

            // 显式 max_tokens 优先于档位默认值。
            req.max_tokens = Some(1024);
            let explicit = encode_request(&req).expect("显式 max_tokens 应编码成功");
            assert_eq!(explicit["max_tokens"], 1024);
            assert_eq!(explicit["output_config"], json!({ "effort": wire }));
        }

        // 3. Anthropic 不支持的 none / minimal 必须返回 InvalidInput。
        for unsupported in [ReasoningEffort::Off, ReasoningEffort::Minimal] {
            let mut req = base.clone();
            req.reasoning = Some(ReasoningConfig {
                effort: unsupported,
            });
            assert!(matches!(
                encode_request(&req),
                Err(agent_core::CoreError::InvalidInput { .. })
            ));
        }

        // 4. reasoning 与 temperature 同时设置必须返回 InvalidInput。
        let mut temp_conflict = base;
        temp_conflict.reasoning = Some(ReasoningConfig {
            effort: ReasoningEffort::High,
        });
        temp_conflict.temperature = Some(0.25);
        assert!(matches!(
            encode_request(&temp_conflict),
            Err(agent_core::CoreError::InvalidInput { .. })
        ));
    }
}
