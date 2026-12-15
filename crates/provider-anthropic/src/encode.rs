//! 将协议无关 `ModelRequest` 编码为 Anthropic Messages (`/v1/messages`) JSON 请求体。

use agent_core::{
    ContentBlock, CoreError, ImageSource, ModelRequest, PromptCachePolicy, PromptCacheTtl,
    ProtocolKind, ReasoningEffort, Role, ToolResultContent,
};
use provider_common::{
    normalize_tool_use_input_value, unhydrated_image_ref_error, unhydrated_tool_image_ref_error,
    validate_request_basics,
};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum WireRole {
    User,
    Assistant,
}

/// 提示缓存断点：默认 5 分钟 TTL（省略 `ttl` 字段）或扩展 `1h` TTL（ADR-0033 第 2 节）。
#[derive(Debug, Clone, Copy, Serialize)]
struct WireCacheControl {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<&'static str>,
}

const EPHEMERAL_5M: WireCacheControl = WireCacheControl {
    kind: "ephemeral",
    ttl: None,
};

const EPHEMERAL_1H: WireCacheControl = WireCacheControl {
    kind: "ephemeral",
    ttl: Some("1h"),
};

const fn wire_cache_control_for(policy: PromptCachePolicy) -> Option<WireCacheControl> {
    match policy {
        PromptCachePolicy::Enabled {
            ttl: PromptCacheTtl::Default,
        } => Some(EPHEMERAL_5M),
        PromptCachePolicy::Enabled {
            ttl: PromptCacheTtl::Extended,
        } => Some(EPHEMERAL_1H),
        PromptCachePolicy::Disabled => None,
    }
}

#[derive(Debug, Serialize)]
struct WireSystemBlock {
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<WireCacheControl>,
}

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    stream: bool,
    /// 顶层自动缓存：`Disabled` 时省略，避免一次性冷启动摘要等调用多付 1.25x 写缓存溢价。
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<WireCacheControl>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    system: Vec<WireSystemBlock>,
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
        ContentBlock::RuntimeContext { text } => {
            if role != Role::User || text.is_empty() {
                Ok(None)
            } else {
                Ok(Some(WireContentBlock::Text { text: text.clone() }))
            }
        }
        ContentBlock::Image { source } => Ok(Some(WireContentBlock::Image {
            source: encode_image_source(source),
        })),
        ContentBlock::ImageRef { sha256, .. } => Err(unhydrated_image_ref_error(sha256)),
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

    // 双段不可变前缀缓存断点映射（ADR-0033 第 1、2 节）：
    // - `Disabled` 时顶层与所有 `system`/`tools` 块均不打 `cache_control`；
    // - `Enabled` 时 `static_blocks` 与 `session_blocks` 各自打同级 TTL 断点（结合顶层自动缓存总断点数恒 <= 3，
    //   严守 4 断点上限与长 TTL 不晚于短 TTL 规则）；仅当无系统缓存断点时回退在 `tools[last]` 打断点。
    let active_cache_control = wire_cache_control_for(request.cache_policy);
    let mut system = Vec::new();
    let mut has_system_cache_breakpoint = false;
    if let Some(prompt) = request.system.as_ref() {
        if let Some(text) = prompt.static_text() {
            system.push(WireSystemBlock {
                kind: "text",
                text,
                cache_control: active_cache_control,
            });
            has_system_cache_breakpoint = active_cache_control.is_some();
        }
        if let Some(text) = prompt.session_text() {
            system.push(WireSystemBlock {
                kind: "text",
                text,
                cache_control: active_cache_control,
            });
            has_system_cache_breakpoint = active_cache_control.is_some();
        }
    }
    let last_tool = request.tools.len().checked_sub(1);
    let tools = request
        .tools
        .iter()
        .enumerate()
        .map(|(index, tool)| WireTool {
            name: &tool.name,
            description: &tool.description,
            input_schema: &tool.input_schema,
            cache_control: (active_cache_control.is_some()
                && !has_system_cache_breakpoint
                && Some(index) == last_tool)
                .then_some(active_cache_control)
                .flatten(),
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
        cache_control: active_cache_control,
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
