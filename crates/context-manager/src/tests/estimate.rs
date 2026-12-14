#![cfg(test)]

use agent_core::{
    ContentBlock, ImageSource, ProtocolKind, ReasoningOpaque, Role, SystemPrompt, ToolImageRef,
    ToolResultContent,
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

    let sys = SystemPrompt::from_plain("你是助手");
    let with_sys_and_tools = estimate_request_tokens(Some(&sys), &tools, &messages);
    let without_sys = estimate_request_tokens(None, &tools, &messages);
    let without_tools = estimate_request_tokens(Some(&sys), &[], &messages);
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
            sha256: "a".repeat(64),
            media_type: "image/png".into(),
            byte_size: 0,
            width: 0,
            height: 0,
        }],
    };
    let long_ref = Message {
        role: Role::User,
        content: vec![ContentBlock::ImageRef {
            sha256: "b".repeat(64),
            media_type: "image/webp".into(),
            byte_size: 10_000_000,
            width: 0,
            height: 0,
        }],
    };
    let expected = MESSAGE_OVERHEAD_TOKENS + BLOCK_OVERHEAD_TOKENS + IMAGE_TOKEN_ESTIMATE;
    assert_eq!(estimate_message_tokens(&short_ref), expected);
    assert_eq!(estimate_message_tokens(&long_ref), expected);
}

#[test]
fn estimated_breakdown_classifies_all_six_modules_and_preserves_request_total() {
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
            content: vec![ContentBlock::Text {
                text: "<conversation_summary>前序摘要</conversation_summary>".into(),
            }],
        },
        Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "请看这张截图".into(),
                },
                ContentBlock::ImageRef {
                    sha256: "c".repeat(64),
                    media_type: "image/png".into(),
                    byte_size: 0,
                    width: 0,
                    height: 0,
                },
            ],
        },
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "先读取文件".into(),
                    opaque: None,
                },
                ContentBlock::ToolUse {
                    id: "call_1".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "src/main.rs" }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![
                    ToolResultContent::Text("fn main() {}".into()),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AA==".into(),
                    }),
                ],
                is_error: false,
            }],
        },
    ];

    let arch_sys = SystemPrompt::from_plain("你是架构助手");
    let breakdown = compute_estimated_breakdown(Some(&arch_sys), &tools, &messages, true, None);
    let expected_total = estimate_request_tokens(Some(&arch_sys), &tools, &messages);
    assert_eq!(breakdown.total(), expected_total);
    assert_eq!(
        breakdown.system_tokens,
        estimate_system_tokens(Some(&arch_sys))
    );
    assert_eq!(breakdown.tools_tokens, estimate_tools_tokens(&tools));
    assert_eq!(
        breakdown.summary_tokens,
        estimate_message_tokens(&messages[0])
    );
    assert!(breakdown.conversation_tokens > 0);
    assert!(breakdown.tool_io_tokens > 0);
    // 用户 ImageRef 含块头 + ToolResult 内图片（不含 ToolResult 块头）
    assert_eq!(
        breakdown.media_tokens,
        (BLOCK_OVERHEAD_TOKENS + IMAGE_TOKEN_ESTIMATE) + IMAGE_TOKEN_ESTIMATE
    );

    // has_leading_summary == false 时，即便首条消息形似摘要文本也归入 conversation_tokens。
    let without_summary = compute_estimated_breakdown(None, &[], &messages[..1], false, None);
    assert_eq!(without_summary.system_tokens, 0);
    assert_eq!(without_summary.tools_tokens, 0);
    assert_eq!(without_summary.summary_tokens, 0);
    assert_eq!(without_summary.tool_io_tokens, 0);
    assert_eq!(without_summary.media_tokens, 0);
    assert_eq!(
        without_summary.conversation_tokens,
        estimate_request_tokens(None, &[], &messages[..1])
    );
}

#[test]
fn estimated_breakdown_overhead_does_not_pollute_zero_modules() {
    // 1. 纯图片消息：MESSAGE_OVERHEAD 与 REQUEST_OVERHEAD 必须全归 media_tokens，不污染 conversation_tokens。
    let image_only = vec![Message {
        role: Role::User,
        content: vec![ContentBlock::Image {
            source: ImageSource::Url {
                url: "https://example.com/only.png".into(),
            },
        }],
    }];
    let img_bd = compute_estimated_breakdown(None, &[], &image_only, false, None);
    assert_eq!(img_bd.system_tokens, 0);
    assert_eq!(img_bd.tools_tokens, 0);
    assert_eq!(img_bd.summary_tokens, 0);
    assert_eq!(img_bd.conversation_tokens, 0);
    assert_eq!(img_bd.tool_io_tokens, 0);
    assert_eq!(
        img_bd.media_tokens,
        estimate_request_tokens(None, &[], &image_only)
    );

    // 2. 纯摘要锚点：REQUEST_OVERHEAD 归入 summary_tokens，其余 5 项全为 0。
    let summary_only = vec![Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: "<conversation_summary>仅摘要</conversation_summary>".into(),
        }],
    }];
    let sum_bd = compute_estimated_breakdown(None, &[], &summary_only, true, None);
    assert_eq!(sum_bd.conversation_tokens, 0);
    assert_eq!(sum_bd.tool_io_tokens, 0);
    assert_eq!(sum_bd.media_tokens, 0);
    assert_eq!(
        sum_bd.summary_tokens,
        estimate_request_tokens(None, &[], &summary_only)
    );

    // 3. 无消息时：仅统计 system + tools，不额外追加 REQUEST_OVERHEAD。
    let short_sys = SystemPrompt::from_plain("sys");
    let empty_bd = compute_estimated_breakdown(Some(&short_sys), &[], &[], false, None);
    assert_eq!(
        empty_bd.system_tokens,
        estimate_system_tokens(Some(&short_sys))
    );
    assert_eq!(empty_bd.total(), empty_bd.system_tokens);
}

#[test]
fn normalize_breakdown_largest_remainder_invariants() {
    use agent_core::ContextTokenBreakdown;

    let cases = [
        // 放大与最大余额分配
        (
            ContextTokenBreakdown {
                system_tokens: 0,
                tools_tokens: 1,
                summary_tokens: 1,
                conversation_tokens: 1,
                tool_io_tokens: 0,
                media_tokens: 0,
            },
            10,
        ),
        // 缩小且保持 0 项恒为 0
        (
            ContextTokenBreakdown {
                system_tokens: 1_200,
                tools_tokens: 3_400,
                summary_tokens: 0,
                conversation_tokens: 8_900,
                tool_io_tokens: 21_500,
                media_tokens: 3_200,
            },
            25_000,
        ),
        // 目标远大于原始估算
        (
            ContextTokenBreakdown {
                system_tokens: 0,
                tools_tokens: 500,
                summary_tokens: 2_000,
                conversation_tokens: 3_000,
                tool_io_tokens: 12_000,
                media_tokens: 1_600,
            },
            180_000,
        ),
        // 极端小目标（小于非零模块数）
        (
            ContextTokenBreakdown {
                system_tokens: 100,
                tools_tokens: 200,
                summary_tokens: 300,
                conversation_tokens: 400,
                tool_io_tokens: 500,
                media_tokens: 600,
            },
            3,
        ),
        // 相等直接保留
        (
            ContextTokenBreakdown {
                system_tokens: 10,
                tools_tokens: 20,
                summary_tokens: 30,
                conversation_tokens: 40,
                tool_io_tokens: 50,
                media_tokens: 60,
            },
            210,
        ),
        // 大整数 u64 边界无溢出
        (
            ContextTokenBreakdown {
                system_tokens: u64::MAX / 16,
                tools_tokens: u64::MAX / 8,
                summary_tokens: 0,
                conversation_tokens: u64::MAX / 4,
                tool_io_tokens: u64::MAX / 8,
                media_tokens: 0,
            },
            u64::MAX - 7,
        ),
    ];

    for (raw, target) in cases {
        let out = normalize_breakdown_to_total(raw, target);
        assert_eq!(out.total(), target, "归一化总和必须严格等于目标总量");

        let raw_arr = [
            raw.system_tokens,
            raw.tools_tokens,
            raw.summary_tokens,
            raw.conversation_tokens,
            raw.tool_io_tokens,
            raw.media_tokens,
        ];
        let out_arr = [
            out.system_tokens,
            out.tools_tokens,
            out.summary_tokens,
            out.conversation_tokens,
            out.tool_io_tokens,
            out.media_tokens,
        ];
        let raw_total = u128::from(raw.total());

        for i in 0..6 {
            if raw_arr[i] == 0 {
                assert_eq!(out_arr[i], 0, "0 值模块绝不允许归一化为非零");
            }
            // 最大余额法保证每项误差严格 < 1 token：|out_i * raw_total - raw_i * target| < raw_total
            let lhs = u128::from(out_arr[i]) * raw_total;
            let rhs = u128::from(raw_arr[i]) * u128::from(target);
            assert!(
                lhs.abs_diff(rhs) < raw_total,
                "第 {i} 项归一化误差达到或超过 1 token"
            );
            for j in 0..6 {
                if raw_arr[i] > raw_arr[j] {
                    assert!(
                        out_arr[i] >= out_arr[j],
                        "归一化必须保持单调保序: raw[{i}]={} > raw[{j}]={} => out[{i}]={} >= out[{j}]={}",
                        raw_arr[i],
                        raw_arr[j],
                        out_arr[i],
                        out_arr[j]
                    );
                } else if raw_arr[i] == raw_arr[j] {
                    assert!(
                        out_arr[i].abs_diff(out_arr[j]) <= 1,
                        "等权模块归一化差值不得超过 1 token: raw[{i}]==raw[{j}]={} => out[{i}]={}, out[{j}]={}",
                        raw_arr[i],
                        out_arr[i],
                        out_arr[j]
                    );
                }
            }
        }
    }

    // 边界：target == 0 => 全 0；raw 全 0 且 target > 0 => 兜底归入 conversation_tokens。
    assert_eq!(
        normalize_breakdown_to_total(cases[1].0, 0),
        ContextTokenBreakdown::default()
    );
    let fallback = normalize_breakdown_to_total(ContextTokenBreakdown::default(), 42);
    assert_eq!(fallback.conversation_tokens, 42);
    assert_eq!(fallback.total(), 42);
}

#[test]
fn tool_image_ref_estimation_matches_hydrated_image_tokens() {
    let hydrated = Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "tu_1".into(),
            content: vec![
                ToolResultContent::Text("[image a.png 2x3 64B]".into()),
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                }),
            ],
            is_error: false,
        }],
    };
    let image_ref_msg = Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "tu_1".into(),
            content: vec![
                ToolResultContent::Text("[image a.png 2x3 64B]".into()),
                ToolResultContent::ImageRef(ToolImageRef {
                    sha256: "a".repeat(64),
                    media_type: "image/png".into(),
                    width: 2,
                    height: 3,
                    byte_size: 64,
                }),
            ],
            is_error: false,
        }],
    };
    assert_eq!(
        estimate_message_tokens(&image_ref_msg),
        estimate_message_tokens(&hydrated)
    );
}

#[test]
fn dimension_and_protocol_aware_image_token_estimation_matches_provider_formulas() {
    use agent_core::ProtocolKind;

    use crate::{
        IMAGE_TOKEN_ESTIMATE, ImageTokenContext, estimate_image_tokens, estimate_message_tokens_for,
    };

    // 1) Anthropic 标准档（Claude 3.x / 4.5 / 4.6）：长边 1568、上限 1568 tokens
    assert_eq!(
        estimate_image_tokens(
            640,
            480,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        ),
        414
    );
    assert_eq!(
        estimate_image_tokens(
            1092,
            1092,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5-20250929"
        ),
        1521
    );
    assert_eq!(
        estimate_image_tokens(
            2048,
            2048,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-6"
        ),
        1568
    );

    // 2) Anthropic 高分档（Claude 4.7+ / 5.x，含 OpenRouter/Bedrock 前缀）：上限 4784 tokens
    assert_eq!(
        estimate_image_tokens(
            1920,
            1080,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        2691
    );
    assert_eq!(
        estimate_image_tokens(
            2048,
            2048,
            ProtocolKind::AnthropicMessages,
            "anthropic/claude-opus-4-7"
        ),
        4784
    );
    assert_eq!(
        estimate_image_tokens(
            2048,
            2048,
            ProtocolKind::AnthropicMessages,
            "us.anthropic.claude-sonnet-5-20270101-v1:0"
        ),
        4784
    );

    // 3) OpenAI 瓦片公式（gpt-4o / gpt-4.1 / o3）：对齐官方文档精确值
    assert_eq!(
        estimate_image_tokens(1024, 1024, ProtocolKind::OpenAiResponses, "gpt-4o"),
        765
    );
    assert_eq!(
        estimate_image_tokens(2048, 4096, ProtocolKind::OpenAiChatCompletions, "gpt-4.1"),
        1105
    );
    assert_eq!(
        estimate_image_tokens(400, 300, ProtocolKind::OpenAiResponses, "gpt-4o"),
        255
    );

    // 4) OpenAI Patch 模型（gpt-5 / gpt-4.1-mini / gpt-4.1-nano）
    assert_eq!(
        estimate_image_tokens(1024, 1024, ProtocolKind::OpenAiResponses, "gpt-5"),
        1229
    );
    assert_eq!(
        estimate_image_tokens(1024, 1024, ProtocolKind::OpenAiResponses, "gpt-4.1-mini"),
        1659
    );
    assert_eq!(
        estimate_image_tokens(
            1024,
            1024,
            ProtocolKind::OpenAiChatCompletions,
            "openai/gpt-4.1-nano"
        ),
        2520
    );
    assert_eq!(
        estimate_image_tokens(2048, 2048, ProtocolKind::OpenAiResponses, "gpt-5-mini"),
        1844
    );

    // 5) 超大图统一按 agent_core::compute_outbound_image_dimensions 直缩放至各已知模型目标长边（无 2000px 独立二次缩放偏差）
    assert_eq!(
        estimate_image_tokens(
            4000,
            3000,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        ),
        estimate_image_tokens(
            1568,
            1176,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        )
    );
    // Claude 4.7+ 直接按 2576px 计费，不再被 2000px 预先截断（3000x2000 => 2576x1717 => 92*62=5704 -> clamp 4784；2400x1600 => 2400x1600 => 86*58=4988 -> 4784；对比 2400x1200 => 86*43=3698，若错截为 2000x1000 则得 72*36=2592）
    assert_eq!(
        estimate_image_tokens(
            2400,
            1200,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        3698
    );
    assert_eq!(
        estimate_image_tokens(
            4000,
            2000,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        estimate_image_tokens(
            2576,
            1288,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        )
    );
    assert_eq!(
        estimate_image_tokens(4000, 3000, ProtocolKind::OpenAiResponses, "gpt-4o"),
        estimate_image_tokens(2048, 1536, ProtocolKind::OpenAiResponses, "gpt-4o")
    );
    // 2048x1024 在 gpt-5 下直接按 2048px 计费（ceil(2048/32)*ceil(1024/32)=64*32=2048 -> clamp 1536 -> 1844），与 2000x1000 相比保留完整尺寸语义
    assert_eq!(
        estimate_image_tokens(4000, 1000, ProtocolKind::OpenAiResponses, "gpt-5"),
        estimate_image_tokens(2048, 512, ProtocolKind::OpenAiResponses, "gpt-5")
    );

    // 6) 缺失尺寸（0x0 或裸 Image）以及未知模型/未知协议规则统一回退 IMAGE_TOKEN_ESTIMATE (1600)
    assert_eq!(
        estimate_image_tokens(0, 600, ProtocolKind::AnthropicMessages, "claude-sonnet-4-5"),
        IMAGE_TOKEN_ESTIMATE
    );
    assert_eq!(
        estimate_image_tokens(800, 0, ProtocolKind::OpenAiResponses, "gpt-5"),
        IMAGE_TOKEN_ESTIMATE
    );
    for (proto, model) in [
        (ProtocolKind::AnthropicMessages, "glm-5.4"),
        (ProtocolKind::AnthropicMessages, "custom-vision"),
        (ProtocolKind::AnthropicMessages, "gpt-4o"),
        (ProtocolKind::OpenAiChatCompletions, "deepseek-chat"),
        (ProtocolKind::OpenAiChatCompletions, "qwen3-vl-plus"),
        (ProtocolKind::OpenAiChatCompletions, "vision-model"),
        (ProtocolKind::OpenAiResponses, "claude-opus-4-7"),
        (ProtocolKind::OpenAiResponses, "unknown-model"),
    ] {
        assert_eq!(
            estimate_image_tokens(640, 480, proto, model),
            IMAGE_TOKEN_ESTIMATE,
            "未知模型或未匹配规则必须回退 1600：{proto:?}/{model}"
        );
    }

    let small_user_img = Message {
        role: Role::User,
        content: vec![ContentBlock::ImageRef {
            sha256: "d".repeat(64),
            media_type: "image/png".into(),
            byte_size: 256,
            width: 112,
            height: 112,
        }],
    };
    let small_tokens = estimate_message_tokens_for(
        &small_user_img,
        Some(ImageTokenContext {
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5",
        }),
    );
    // 112/28 = 4 => 16 tokens + BLOCK_OVERHEAD (2) + MESSAGE_OVERHEAD (4) = 22
    assert_eq!(small_tokens, 22);
}

#[test]
fn three_segment_system_prompt_estimation_ignores_cache_key_and_blank_blocks() {
    assert_eq!(estimate_system_tokens(None), 0);
    assert_eq!(estimate_system_tokens(Some(&SystemPrompt::default())), 0);
    let blank_with_key = SystemPrompt {
        static_blocks: vec!["".into(), "   \t ".into()],
        session_blocks: vec!["\n".into()],
        dynamic_tail: vec!["  ".into()],
        cache_key: Some("very-long-cache-key-must-not-count".repeat(50)),
    };
    assert_eq!(estimate_system_tokens(Some(&blank_with_key)), 0);

    let segmented = SystemPrompt {
        static_blocks: vec!["L0 kernel".into(), " ".into()],
        session_blocks: vec!["L1 预设".into(), "".into(), "L2 规则".into()],
        dynamic_tail: vec!["2026-12-14".into()],
        cache_key: None,
    };
    let with_huge_key = SystemPrompt {
        cache_key: Some("k".repeat(10_000)),
        ..segmented.clone()
    };
    let expected = SYSTEM_OVERHEAD_TOKENS + estimate_text_tokens(&segmented.flatten_text());
    assert_eq!(estimate_system_tokens(Some(&segmented)), expected);
    assert_eq!(
        estimate_system_tokens(Some(&with_huge_key)),
        expected,
        "cache_key 不得计入正文 token 估算"
    );
}
