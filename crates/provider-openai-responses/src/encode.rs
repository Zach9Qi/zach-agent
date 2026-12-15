//! 将协议无关 `ModelRequest` 编码为 OpenAI Responses (`/v1/responses`) 请求 JSON。

use agent_core::{
    ContentBlock, CoreError, Message, ModelRequest, ProtocolKind, ReasoningEffort, ReasoningOpaque,
    Role, SystemPrompt, ToolResultContent,
};
use provider_common::{
    OpenAiWirePromptCacheOptions, encode_image_url, openai_retention_wire_fields,
    render_tool_result_text, resolve_openai_cache_retention, serialize_tool_use_arguments,
    unhydrated_image_ref_error, unhydrated_tool_image_ref_error, validate_request_basics,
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
    instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_retention: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_options: Option<OpenAiWirePromptCacheOptions>,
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
        output: WireFunctionCallOutput,
    },
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum WireFunctionCallOutput {
    Text(String),
    Parts(Vec<WireMessageContent>),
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

fn encode_user_message(msg: &Message) -> Result<Option<WireInputItem>, CoreError> {
    let mut parts = Vec::with_capacity(msg.content.len());
    for block in &msg.content {
        match block {
            ContentBlock::Text { text } | ContentBlock::RuntimeContext { text } => {
                if !text.is_empty() {
                    parts.push(WireMessageContent::InputText { text: text.clone() });
                }
            }
            ContentBlock::Image { source } => {
                parts.push(WireMessageContent::InputImage {
                    image_url: encode_image_url(source),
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

    Ok(Some(WireInputItem::Message {
        role: "user",
        content: parts,
    }))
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
                let arguments = serialize_tool_use_arguments(name, input)?;
                out.push(WireInputItem::FunctionCall {
                    call_id: id.clone(),
                    name: name.clone(),
                    arguments,
                });
            }
            ContentBlock::ImageRef { sha256, .. } => {
                return Err(unhydrated_image_ref_error(sha256));
            }
            // 助手消息中不应携带 Image、ToolResult 或 RuntimeContext，静默过滤。
            ContentBlock::Image { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::RuntimeContext { .. } => {}
        }
    }
    Ok(())
}

fn encode_tool_result_output(
    content: &[ToolResultContent],
    is_error: bool,
) -> Result<WireFunctionCallOutput, CoreError> {
    if let Some(unhydrated) = content.iter().find_map(|item| match item {
        ToolResultContent::ImageRef(img_ref) => Some(img_ref),
        _ => None,
    }) {
        return Err(unhydrated_tool_image_ref_error(unhydrated));
    }
    let has_image = content
        .iter()
        .any(|item| matches!(item, ToolResultContent::Image(_)));
    if !has_image {
        return Ok(WireFunctionCallOutput::Text(render_tool_result_text(
            content, is_error,
        )));
    }

    let mut parts = Vec::with_capacity(content.len() + usize::from(is_error));
    let mut pending_error_prefix = is_error;
    for item in content {
        match item {
            ToolResultContent::Text(text) => {
                if !text.is_empty() {
                    let rendered = if std::mem::take(&mut pending_error_prefix) {
                        format!("[tool_error]\n{text}")
                    } else {
                        text.clone()
                    };
                    parts.push(WireMessageContent::InputText { text: rendered });
                }
            }
            ToolResultContent::Image(source) => {
                if std::mem::take(&mut pending_error_prefix) {
                    parts.insert(
                        0,
                        WireMessageContent::InputText {
                            text: "[tool_error]".to_owned(),
                        },
                    );
                }
                parts.push(WireMessageContent::InputImage {
                    image_url: encode_image_url(source),
                });
            }
            ToolResultContent::ImageRef(img_ref) => {
                return Err(unhydrated_tool_image_ref_error(img_ref));
            }
        }
    }
    Ok(WireFunctionCallOutput::Parts(parts))
}

fn encode_tool_items(msg: &Message, out: &mut Vec<WireInputItem>) -> Result<(), CoreError> {
    for block in &msg.content {
        match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                out.push(WireInputItem::FunctionCallOutput {
                    call_id: tool_use_id.clone(),
                    output: encode_tool_result_output(content, *is_error)?,
                });
            }
            ContentBlock::ImageRef { sha256, .. } => {
                return Err(unhydrated_image_ref_error(sha256));
            }
            _ => {}
        }
    }
    Ok(())
}

/// 将协议无关 `ModelRequest` 编码为 OpenAI Responses 请求 JSON。
///
/// Responses API 不支持 `stop`/`stop_sequences` 参数，编码期忽略以避免上游返回 HTTP 400。
pub(crate) fn encode_request(
    request: &ModelRequest,
    config: &OpenAiResponsesConfig,
) -> Result<Value, CoreError> {
    validate_request_basics(request)?;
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
                if let Some(item) = encode_user_message(msg)? {
                    input.push(item);
                }
            }
            Role::Assistant => {
                encode_assistant_items(msg, stateful, &mut input)?;
            }
            Role::Tool => {
                encode_tool_items(msg, &mut input)?;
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

    let instructions = request
        .system
        .as_ref()
        .map(SystemPrompt::flatten_text)
        .filter(|s| !s.is_empty());
    let prompt_cache_key = request
        .cache_policy
        .enabled_ttl()
        .and(request.system.as_ref())
        .and_then(SystemPrompt::normalized_cache_key);
    let (prompt_cache_retention, prompt_cache_options) =
        openai_retention_wire_fields(resolve_openai_cache_retention(
            &request.model,
            request.cache_policy,
            config.supports_prompt_cache_retention,
        ));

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
        prompt_cache_key,
        prompt_cache_retention,
        prompt_cache_options,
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
#[path = "tests/encode.rs"]
mod tests;
