//! 离线确定性 Token 估算器（纯整数饱和算术，零外部依赖与网络访问）。

use agent_core::{ContentBlock, Message, ReasoningOpaque, ToolDefinition, ToolResultContent};
use serde_json::Value;

pub const REQUEST_OVERHEAD_TOKENS: u64 = 8;
pub const SYSTEM_OVERHEAD_TOKENS: u64 = 4;
pub const MESSAGE_OVERHEAD_TOKENS: u64 = 4;
pub const BLOCK_OVERHEAD_TOKENS: u64 = 2;
pub const TOOL_DEF_OVERHEAD_TOKENS: u64 = 16;
pub const TOOL_USE_OVERHEAD_TOKENS: u64 = 12;
pub const TOOL_RESULT_OVERHEAD_TOKENS: u64 = 8;
pub const THINKING_OVERHEAD_TOKENS: u64 = 4;
pub const OPAQUE_OVERHEAD_TOKENS: u64 = 4;
pub const IMAGE_TOKEN_ESTIMATE: u64 = 1_600;

/// 估算纯文本的 Token 数（ASCII 每 4 字符向上取整计 1 token，非 ASCII 每字符计 2 tokens）。
#[must_use]
pub fn estimate_text_tokens(text: &str) -> u64 {
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars = ascii_chars.saturating_add(1);
        } else {
            non_ascii_chars = non_ascii_chars.saturating_add(1);
        }
    }
    ascii_chars
        .div_ceil(4)
        .saturating_add(non_ascii_chars.saturating_mul(2))
}

fn estimate_json_tokens(value: &Value) -> u64 {
    serde_json::to_string(value)
        .map(|serialized| estimate_text_tokens(&serialized))
        .unwrap_or(0)
}

fn estimate_opaque_tokens(opaque: &ReasoningOpaque) -> u64 {
    let payload_tokens = estimate_text_tokens(&opaque.payload);
    let item_id_tokens = opaque.item_id.as_deref().map_or(0, estimate_text_tokens);
    OPAQUE_OVERHEAD_TOKENS
        .saturating_add(payload_tokens)
        .saturating_add(item_id_tokens)
}

fn estimate_block_tokens(block: &ContentBlock) -> u64 {
    let body = match block {
        ContentBlock::Text { text } => estimate_text_tokens(text),
        // 图片按固定视觉 token 常量估算，绝不读取 Base64 或 URL 长度以免单图撑爆窗口。
        ContentBlock::Image { .. } => IMAGE_TOKEN_ESTIMATE,
        ContentBlock::ToolUse { id, name, input } => TOOL_USE_OVERHEAD_TOKENS
            .saturating_add(estimate_text_tokens(id))
            .saturating_add(estimate_text_tokens(name))
            .saturating_add(estimate_json_tokens(input)),
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error: _,
        } => {
            let mut total =
                TOOL_RESULT_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(tool_use_id));
            for item in content {
                let item_tokens = match item {
                    ToolResultContent::Text(text) => estimate_text_tokens(text),
                    ToolResultContent::Image(_) => IMAGE_TOKEN_ESTIMATE,
                };
                total = total.saturating_add(item_tokens);
            }
            total
        }
        ContentBlock::Thinking { text, opaque } => THINKING_OVERHEAD_TOKENS
            .saturating_add(estimate_text_tokens(text))
            .saturating_add(opaque.as_ref().map_or(0, estimate_opaque_tokens)),
        ContentBlock::RedactedThinking { opaque } => {
            THINKING_OVERHEAD_TOKENS.saturating_add(estimate_opaque_tokens(opaque))
        }
    };
    BLOCK_OVERHEAD_TOKENS.saturating_add(body)
}

pub(crate) fn estimate_system_tokens(system: Option<&str>) -> u64 {
    match system {
        Some(text) if !text.is_empty() => {
            SYSTEM_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(text))
        }
        _ => 0,
    }
}

pub(crate) fn estimate_tool_definition_tokens(tool: &ToolDefinition) -> u64 {
    TOOL_DEF_OVERHEAD_TOKENS
        .saturating_add(estimate_text_tokens(&tool.name))
        .saturating_add(estimate_text_tokens(&tool.description))
        .saturating_add(estimate_json_tokens(&tool.input_schema))
}

/// 估算单条消息的 Token 数。
#[must_use]
pub fn estimate_message_tokens(message: &Message) -> u64 {
    message
        .content
        .iter()
        .fold(MESSAGE_OVERHEAD_TOKENS, |acc, block| {
            acc.saturating_add(estimate_block_tokens(block))
        })
}

/// 估算整次模型输入请求（含 `system`、`tools` 与 `messages`）的 Token 数。
#[must_use]
pub fn estimate_request_tokens(
    system: Option<&str>,
    tools: &[ToolDefinition],
    messages: &[Message],
) -> u64 {
    let mut total = REQUEST_OVERHEAD_TOKENS.saturating_add(estimate_system_tokens(system));
    for tool in tools {
        total = total.saturating_add(estimate_tool_definition_tokens(tool));
    }
    for msg in messages {
        total = total.saturating_add(estimate_message_tokens(msg));
    }
    total
}

#[cfg(test)]
mod tests {
    use agent_core::{
        ContentBlock, ImageSource, ProtocolKind, ReasoningOpaque, Role, ToolResultContent,
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn text_estimator_distinguishes_ascii_and_cjk() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("a"), 1);
        assert_eq!(estimate_text_tokens("abcd"), 1);
        assert_eq!(estimate_text_tokens("abcde"), 2);
        assert_eq!(estimate_text_tokens("你好"), 4);
        assert_eq!(estimate_text_tokens("hello世界"), 6);
        assert!(estimate_text_tokens("中文测试内容") > estimate_text_tokens("abcdef"));
    }

    #[test]
    fn image_estimation_ignores_base64_and_url_length() {
        let short_img = Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AA==".into(),
                },
            }],
        };
        let huge_img = Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "A".repeat(120 * 1024),
                },
            }],
        };
        let url_img = Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Url {
                    url: format!("https://example.com/{}.png", "x".repeat(4096)),
                },
            }],
        };
        let expected = MESSAGE_OVERHEAD_TOKENS + BLOCK_OVERHEAD_TOKENS + IMAGE_TOKEN_ESTIMATE;
        assert_eq!(estimate_message_tokens(&short_img), expected);
        assert_eq!(estimate_message_tokens(&huge_img), expected);
        assert_eq!(estimate_message_tokens(&url_img), expected);

        let short_tool_img = Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AA==".into(),
                })],
                is_error: false,
            }],
        };
        let huge_tool_img = Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "B".repeat(120 * 1024),
                })],
                is_error: false,
            }],
        };
        let url_tool_img = Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![ToolResultContent::Image(ImageSource::Url {
                    url: format!("https://example.com/{}.png", "z".repeat(4096)),
                })],
                is_error: false,
            }],
        };
        let expected_tool_img = MESSAGE_OVERHEAD_TOKENS
            + BLOCK_OVERHEAD_TOKENS
            + TOOL_RESULT_OVERHEAD_TOKENS
            + estimate_text_tokens("call_1")
            + IMAGE_TOKEN_ESTIMATE;
        assert_eq!(estimate_message_tokens(&short_tool_img), expected_tool_img);
        assert_eq!(estimate_message_tokens(&huge_tool_img), expected_tool_img);
        assert_eq!(estimate_message_tokens(&url_tool_img), expected_tool_img);
    }

    #[test]
    fn request_estimator_covers_system_tools_and_all_six_content_blocks() {
        let tools = vec![ToolDefinition {
            name: "file_read".into(),
            description: "读取工作区文件".into(),
            input_schema: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }),
            strict: Some(true),
        }];
        let messages = vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "检查文件".into(),
                    },
                    ContentBlock::Image {
                        source: ImageSource::Url {
                            url: "https://example.com/a.png".into(),
                        },
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "先读文件".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_abcdef1234567890".into(),
                            item_id: Some("rs_1234".into()),
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_payload_0123456789abcdef".into(),
                            item_id: Some("rs_5678".into()),
                        },
                    },
                    ContentBlock::ToolUse {
                        id: "call_1".into(),
                        name: "file_read".into(),
                        input: json!({ "path": "README.md" }),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call_1".into(),
                    content: vec![ToolResultContent::Text("文件内容".into())],
                    is_error: false,
                }],
            },
        ];

        let with_sys_and_tools = estimate_request_tokens(Some("你是助手"), &tools, &messages);
        let without_sys = estimate_request_tokens(None, &tools, &messages);
        let without_tools = estimate_request_tokens(Some("你是助手"), &[], &messages);
        assert!(with_sys_and_tools > without_sys);
        assert!(with_sys_and_tools > without_tools);

        // 确认 Thinking.opaque 与 RedactedThinking.opaque 均参与估算。
        let msg_no_opaque = Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Thinking {
                text: "先读文件".into(),
                opaque: None,
            }],
        };
        let msg_with_opaque = Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Thinking {
                text: "先读文件".into(),
                opaque: Some(ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "x".repeat(400),
                    item_id: Some("id_1".into()),
                }),
            }],
        };
        assert!(
            estimate_message_tokens(&msg_with_opaque) > estimate_message_tokens(&msg_no_opaque)
        );

        // 单独校验 RedactedThinking 精确公式及随 opaque.payload 与 item_id 单调增长。
        let redacted_small = Message {
            role: Role::Assistant,
            content: vec![ContentBlock::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::OpenAiResponses,
                    payload: "abcd".into(),
                    item_id: None,
                },
            }],
        };
        let expected_redacted_small = MESSAGE_OVERHEAD_TOKENS
            + BLOCK_OVERHEAD_TOKENS
            + THINKING_OVERHEAD_TOKENS
            + OPAQUE_OVERHEAD_TOKENS
            + estimate_text_tokens("abcd");
        assert_eq!(
            estimate_message_tokens(&redacted_small),
            expected_redacted_small
        );

        let redacted_with_item_id = Message {
            role: Role::Assistant,
            content: vec![ContentBlock::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::OpenAiResponses,
                    payload: "abcd".into(),
                    item_id: Some("rs_item_12345678".into()),
                },
            }],
        };
        let redacted_large_payload = Message {
            role: Role::Assistant,
            content: vec![ContentBlock::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::OpenAiResponses,
                    payload: "x".repeat(400),
                    item_id: Some("rs_item_12345678".into()),
                },
            }],
        };
        assert!(
            estimate_message_tokens(&redacted_with_item_id)
                > estimate_message_tokens(&redacted_small)
        );
        assert!(
            estimate_message_tokens(&redacted_large_payload)
                > estimate_message_tokens(&redacted_with_item_id)
        );
    }
}
