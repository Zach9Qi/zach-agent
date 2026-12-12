#![cfg(test)]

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
    assert!(estimate_message_tokens(&msg_with_opaque) > estimate_message_tokens(&msg_no_opaque));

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
        estimate_message_tokens(&redacted_with_item_id) > estimate_message_tokens(&redacted_small)
    );
    assert!(
        estimate_message_tokens(&redacted_large_payload)
            > estimate_message_tokens(&redacted_with_item_id)
    );
}

#[test]
fn take_utf8_prefix_and_suffix_within_tokens_match_estimate_formula() {
    assert_eq!(take_utf8_prefix_within_tokens("", 10), "");
    assert_eq!(take_utf8_prefix_within_tokens("abcdef", 0), "");
    assert_eq!(take_utf8_prefix_within_tokens("abcdefgh", 1), "abcd");
    assert_eq!(take_utf8_prefix_within_tokens("abcdefgh", 2), "abcdefgh");
    assert_eq!(take_utf8_prefix_within_tokens("你好", 1), "");
    assert_eq!(take_utf8_prefix_within_tokens("你abcdef", 3), "你abcd");
    assert_eq!(
        take_utf8_prefix_within_tokens("\u{1F680}ab", 2),
        "\u{1F680}"
    );
    let sample = "中文\u{1F680}abcdefgh测试";
    for budget in 0..=estimate_text_tokens(sample) {
        let prefix = take_utf8_prefix_within_tokens(sample, budget);
        assert!(estimate_text_tokens(prefix) <= budget);
        let suffix = take_utf8_suffix_within_tokens(sample, budget);
        assert!(estimate_text_tokens(suffix) <= budget);
        assert!(sample.ends_with(suffix));
    }
}

#[test]
fn image_ref_estimation_uses_fixed_image_token_constant() {
    let short_ref = Message {
        role: Role::User,
        content: vec![ContentBlock::ImageRef {
            attachment_id: "att-1".into(),
            seq_no: 1,
            filename: "a.png".into(),
            media_type: "image/png".into(),
            reattached: false,
        }],
    };
    let long_ref = Message {
        role: Role::User,
        content: vec![ContentBlock::ImageRef {
            attachment_id: "att-".repeat(256),
            seq_no: 99,
            filename: format!("{}.png", "long".repeat(256)),
            media_type: "image/webp".into(),
            reattached: true,
        }],
    };
    let expected = MESSAGE_OVERHEAD_TOKENS + BLOCK_OVERHEAD_TOKENS + IMAGE_TOKEN_ESTIMATE;
    assert_eq!(estimate_message_tokens(&short_ref), expected);
    assert_eq!(estimate_message_tokens(&long_ref), expected);
}
