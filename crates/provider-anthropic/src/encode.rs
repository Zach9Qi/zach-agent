//! 将协议无关 `ModelRequest` 编码为 Anthropic Messages (`/v1/messages`) JSON 请求体。

use agent_core::{
    ContentBlock, CoreError, ImageSource, ModelRequest, ProtocolKind, ReasoningEffort, Role,
    ToolResultContent,
};
use provider_common::{
    normalize_tool_use_input_value, unhydrated_tool_image_ref_error, validate_request_basics,
};
use serde::Serialize;
use serde_json::Value;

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
        ContentBlock::ImageRef {
            attachment_id,
            seq_no,
            ..
        } => Err(CoreError::Internal {
            message: format!(
                "未水化的 ImageRef 不允许直接发送至模型: attachment_id={attachment_id}, seq_no={seq_no}"
            ),
        }),
        ContentBlock::ToolUse { id, name, input } => {
            if role != Role::Assistant {
                return Ok(None);
            }
            let normalized_input = normalize_tool_use_input_value(name, input)?;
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
                    ToolResultContent::ImageRef(img_ref) => {
                        return Err(unhydrated_tool_image_ref_error(img_ref));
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
    validate_request_basics(request)?;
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
#[path = "tests/encode.rs"]
mod tests;
