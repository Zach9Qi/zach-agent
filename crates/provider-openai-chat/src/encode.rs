//! 将协议无关 `ModelRequest` 编码为 OpenAI Chat Completions (`/v1/chat/completions`) 请求 JSON。

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ReasoningEffort, Role,
    SystemPrompt, ToolResultContent,
};
use provider_common::{
    OpenAiWirePromptCacheOptions, encode_image_url, openai_retention_wire_fields,
    render_tool_result_text, resolve_openai_cache_retention, serialize_tool_use_arguments,
    unhydrated_image_ref_error, unhydrated_tool_image_ref_error, validate_request_basics,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_retention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_options: Option<OpenAiWirePromptCacheOptions>,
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

fn encode_user_message(msg: &Message) -> Result<Option<WireMessage>, CoreError> {
    let mut parts = Vec::with_capacity(msg.content.len());
    for block in &msg.content {
        match block {
            ContentBlock::Text { text } | ContentBlock::RuntimeContext { text } => {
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
            ContentBlock::ImageRef { sha256, .. } => {
                return Err(unhydrated_image_ref_error(sha256));
            }
            // 用户消息中不应携带推理或工具块，静默过滤。
            ContentBlock::ToolUse { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. } => {}
        }
    }

    if parts.is_empty() {
        return Ok(None);
    }

    let content = if parts.len() == 1 {
        match parts.pop() {
            Some(WireUserPart::Text { text }) => WireUserContent::Text(text),
            Some(other) => WireUserContent::Parts(vec![other]),
            None => return Ok(None),
        }
    } else {
        WireUserContent::Parts(parts)
    };

    Ok(Some(WireMessage::User {
        role: "user",
        content,
    }))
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
                let arguments = serialize_tool_use_arguments(name, input)?;
                tool_calls.push(WireToolCall {
                    id: id.clone(),
                    kind: "function",
                    function: WireFunctionCall {
                        name: name.clone(),
                        arguments,
                    },
                });
            }
            ContentBlock::ImageRef { sha256, .. } => {
                return Err(unhydrated_image_ref_error(sha256));
            }
            // 按 ADR-0007 规则，Chat Completions 出站严格丢弃全部 Thinking 与 RedactedThinking，
            // 绝不降级伪装为普通 assistant 文本；其余角色错位块同样静默过滤。
            ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. }
            | ContentBlock::Image { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::RuntimeContext { .. } => {}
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

fn render_chat_tool_result(
    content: &[ToolResultContent],
    is_error: bool,
) -> Result<(String, Vec<ImageSource>), CoreError> {
    let mut images = Vec::new();
    for item in content {
        match item {
            ToolResultContent::Image(source) => images.push(source.clone()),
            ToolResultContent::ImageRef(img_ref) => {
                return Err(unhydrated_tool_image_ref_error(img_ref));
            }
            ToolResultContent::Text(_) => {}
        }
    }
    if images.is_empty() {
        return Ok((render_tool_result_text(content, is_error), images));
    }

    let mut segments = Vec::with_capacity(content.len());
    for item in content {
        match item {
            ToolResultContent::Text(text) => {
                if !text.is_empty() {
                    segments.push(text.clone());
                }
            }
            ToolResultContent::Image(_) => {
                segments.push("[tool image attached in following user message]".to_owned());
            }
            ToolResultContent::ImageRef(img_ref) => {
                return Err(unhydrated_tool_image_ref_error(img_ref));
            }
        }
    }
    let joined = segments.join("\n");
    let rendered = if is_error {
        format!("[tool_error]\n{joined}")
    } else {
        joined
    };
    Ok((rendered, images))
}

fn flush_pending_tool_images(
    pending_tool_images: &mut Vec<(String, ImageSource)>,
    out: &mut Vec<WireMessage>,
    conversation_count: &mut usize,
) {
    if pending_tool_images.is_empty() {
        return;
    }
    let mut parts = Vec::with_capacity(pending_tool_images.len() * 2);
    for (tool_call_id, source) in pending_tool_images.drain(..) {
        parts.push(WireUserPart::Text {
            text: format!("[tool image for tool_call_id: {tool_call_id}]"),
        });
        parts.push(WireUserPart::ImageUrl {
            image_url: WireImageUrl {
                url: encode_image_url(&source),
            },
        });
    }
    out.push(WireMessage::User {
        role: "user",
        content: WireUserContent::Parts(parts),
    });
    *conversation_count += 1;
}

fn encode_tool_messages(
    msg: &Message,
    out: &mut Vec<WireMessage>,
    pending_tool_images: &mut Vec<(String, ImageSource)>,
) -> Result<(), CoreError> {
    for block in &msg.content {
        match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let (rendered, images) = render_chat_tool_result(content, *is_error)?;
                out.push(WireMessage::Tool {
                    role: "tool",
                    tool_call_id: tool_use_id.clone(),
                    content: rendered,
                });
                for source in images {
                    pending_tool_images.push((tool_use_id.clone(), source));
                }
            }
            ContentBlock::ImageRef { sha256, .. } => {
                return Err(unhydrated_image_ref_error(sha256));
            }
            _ => {}
        }
    }
    Ok(())
}

/// 将协议无关 `ModelRequest` 编码为 OpenAI Chat Completions 请求 JSON。
pub(crate) fn encode_request(
    request: &ModelRequest,
    config: &OpenAiChatConfig,
) -> Result<Value, CoreError> {
    validate_request_basics(request)?;

    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    if let Some(system) = request
        .system
        .as_ref()
        .map(SystemPrompt::flatten_text)
        .filter(|s| !s.is_empty())
    {
        let role = match config.system_role {
            SystemRole::Developer => "developer",
            SystemRole::System => "system",
        };
        messages.push(WireMessage::System {
            role,
            content: system,
        });
    }

    let mut conversation_count = 0usize;
    let mut pending_tool_images = Vec::new();
    for msg in &request.messages {
        match msg.role {
            Role::User => {
                flush_pending_tool_images(
                    &mut pending_tool_images,
                    &mut messages,
                    &mut conversation_count,
                );
                if let Some(encoded) = encode_user_message(msg)? {
                    messages.push(encoded);
                    conversation_count += 1;
                }
            }
            Role::Assistant => {
                flush_pending_tool_images(
                    &mut pending_tool_images,
                    &mut messages,
                    &mut conversation_count,
                );
                if let Some(encoded) = encode_assistant_message(msg)? {
                    messages.push(encoded);
                    conversation_count += 1;
                }
            }
            Role::Tool => {
                let before = messages.len();
                encode_tool_messages(msg, &mut messages, &mut pending_tool_images)?;
                conversation_count += messages.len() - before;
            }
        }
    }
    flush_pending_tool_images(
        &mut pending_tool_images,
        &mut messages,
        &mut conversation_count,
    );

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

    let prompt_cache_key =
        if config.supports_prompt_cache_params && request.cache_policy.enabled_ttl().is_some() {
            request
                .system
                .as_ref()
                .and_then(SystemPrompt::normalized_cache_key)
        } else {
            None
        };
    let (prompt_cache_retention, prompt_cache_options) =
        openai_retention_wire_fields(resolve_openai_cache_retention(
            &request.model,
            request.cache_policy,
            config.supports_prompt_cache_params,
        ));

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
        prompt_cache_key,
        prompt_cache_retention,
        prompt_cache_options,
    };

    serde_json::to_value(wire).map_err(|err| CoreError::Internal {
        message: format!("序列化 OpenAI Chat Completions 请求 JSON 失败: {err}"),
    })
}

#[cfg(test)]
#[path = "tests/encode.rs"]
mod tests;
