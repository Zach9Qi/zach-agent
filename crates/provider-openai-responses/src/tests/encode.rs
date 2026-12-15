#![cfg(test)]
#![allow(clippy::too_many_lines)]

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningConfig,
    ReasoningEffort, ReasoningOpaque, Role, SystemPrompt, ToolDefinition, ToolImageRef,
    ToolResultContent,
};
use serde_json::{Value, json};

use super::encode_request;
use crate::OpenAiResponsesConfig;

#[test]
fn encodes_stateless_request_with_reasoning_roundtrip_foreign_filtering_and_tool_degradation() {
    let request = ModelRequest {
        model: "o4-mini-2025-04-16".into(),
        system: Some(SystemPrompt::from_plain("你是桌面开发助手")),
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
            "output": [
                { "type": "input_text", "text": "读取正常" },
                { "type": "input_image", "image_url": "data:image/webp;base64,UklGRg==" },
                { "type": "input_image", "image_url": "https://example.invalid/tool.png" }
            ]
        })
    );
    assert_eq!(
        input[8],
        json!({
            "type": "function_call_output",
            "call_id": "call_02",
            "output": [
                { "type": "input_text", "text": "[tool_error]\n权限不足" },
                { "type": "input_image", "image_url": "data:image/jpeg;base64,/9j/4AAQ" },
                { "type": "input_image", "image_url": "https://example.invalid/err.png" }
            ]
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
        system: Some(SystemPrompt::from_plain("")),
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
    all_empty.system = Some(SystemPrompt::from_plain("仅系统提示"));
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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

#[test]
fn fails_closed_on_unhydrated_image_ref() {
    let cfg = OpenAiResponsesConfig::default();
    let image_ref = ContentBlock::ImageRef {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        byte_size: 0,
        width: 0,
        height: 0,
    };
    for (role, block) in [
        (Role::User, image_ref.clone()),
        (Role::Assistant, image_ref.clone()),
        (Role::Tool, image_ref),
    ] {
        let req = ModelRequest {
            model: "gpt-5".into(),
            system: None,
            messages: vec![Message {
                role,
                content: vec![block],
            }],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        };
        assert!(
            matches!(encode_request(&req, &cfg), Err(CoreError::Internal { .. })),
            "未水化 ImageRef ({role:?}) 必须 fail-closed 返回 CoreError::Internal"
        );
    }
}

#[test]
fn pure_text_tool_output_stays_string_while_image_only_error_keeps_marker() {
    let cfg = OpenAiResponsesConfig::default();
    let req = ModelRequest {
        model: "gpt-5".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolUse {
                        id: "c_txt".into(),
                        name: "read".into(),
                        input: json!({ "path": "a.txt" }),
                    },
                    ContentBlock::ToolUse {
                        id: "c_img".into(),
                        name: "read".into(),
                        input: json!({ "path": "b.png" }),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "c_txt".into(),
                        content: vec![ToolResultContent::Text("hello".into())],
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "c_img".into(),
                        content: vec![ToolResultContent::Image(ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "AAAA".into(),
                        })],
                        is_error: true,
                    },
                ],
            },
        ],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };
    let body = encode_request(&req, &cfg).expect("编码成功");
    let input = body["input"].as_array().expect("input 数组");
    assert_eq!(
        input[2],
        json!({
            "type": "function_call_output",
            "call_id": "c_txt",
            "output": "hello"
        })
    );
    assert_eq!(
        input[3],
        json!({
            "type": "function_call_output",
            "call_id": "c_img",
            "output": [
                { "type": "input_text", "text": "[tool_error]" },
                { "type": "input_image", "image_url": "data:image/png;base64,AAAA" }
            ]
        })
    );
}

#[test]
fn fails_closed_on_unhydrated_tool_image_ref() {
    let cfg = OpenAiResponsesConfig::default();
    let img_ref = ToolImageRef {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        width: 1,
        height: 1,
        byte_size: 16,
    };
    let req = ModelRequest {
        model: "gpt-5".into(),
        system: None,
        messages: vec![Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".into(),
                content: vec![ToolResultContent::ImageRef(img_ref)],
                is_error: false,
            }],
        }],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };
    assert!(
        matches!(encode_request(&req, &cfg), Err(CoreError::Internal { .. })),
        "未水化 ToolResultContent::ImageRef 必须 fail-closed 返回 CoreError::Internal"
    );
}

#[test]
fn encodes_two_segment_system_prompt_cache_policies_retention_and_runtime_context() {
    let cfg = OpenAiResponsesConfig::default();
    let base_msg = vec![Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text { text: "hi".into() },
            ContentBlock::RuntimeContext {
                text: "<runtime_context>\nDate: 2026-12-15\n</runtime_context>".into(),
            },
        ],
    }];

    // 1. 双段确定性拼接为 instructions，免费 24h 模型自动发 prompt_cache_retention="24h" 与 prompt_cache_key
    let req = ModelRequest {
        model: "gpt-5.4".into(),
        system: Some(SystemPrompt {
            static_blocks: vec!["L0".into(), "  ".into()],
            session_blocks: vec!["".into(), "L1".into(), "L2".into()],
            cache_key: Some("  preset-code-ws-abc  ".into()),
        }),
        messages: base_msg.clone(),
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };
    let body = encode_request(&req, &cfg).expect("双段请求编码应成功");
    assert_eq!(body["instructions"], "L0\n\nL1\n\nL2");
    assert_eq!(body["prompt_cache_key"], "preset-code-ws-abc");
    assert_eq!(body["prompt_cache_retention"], "24h");
    assert!(body.get("prompt_cache_options").is_none());
    assert_eq!(
        body["input"][0]["content"],
        json!([
            { "type": "input_text", "text": "hi" },
            { "type": "input_text", "text": "<runtime_context>\nDate: 2026-12-15\n</runtime_context>" }
        ])
    );

    // 2. Disabled：同时省略 prompt_cache_key、prompt_cache_retention 与 prompt_cache_options
    let mut disabled = req.clone();
    disabled.cache_policy = agent_core::PromptCachePolicy::Disabled;
    let dis_body = encode_request(&disabled, &cfg).expect("禁用缓存编码应成功");
    assert!(dis_body.get("prompt_cache_key").is_none());
    assert!(dis_body.get("prompt_cache_retention").is_none());
    assert!(dis_body.get("prompt_cache_options").is_none());

    // 3. 新代付费长缓存模型（gpt-6-astra）：Default 省略，Extended 发 prompt_cache_options.ttl="12h"
    let mut gpt6 = req.clone();
    gpt6.model = "gpt-6-astra".into();
    let gpt6_def = encode_request(&gpt6, &cfg).expect("gpt-6 默认编码应成功");
    assert!(gpt6_def.get("prompt_cache_retention").is_none());
    assert!(gpt6_def.get("prompt_cache_options").is_none());
    gpt6.cache_policy = agent_core::PromptCachePolicy::enabled_extended();
    let gpt6_ext = encode_request(&gpt6, &cfg).expect("gpt-6 扩展编码应成功");
    assert!(gpt6_ext.get("prompt_cache_retention").is_none());
    assert_eq!(gpt6_ext["prompt_cache_options"], json!({ "ttl": "12h" }));

    // 4. 不支持模型（gpt-4o / o4-mini）与关闭 retention 开关的自定义端点绝不发保留字段
    let mut gpt4o = req.clone();
    gpt4o.model = "gpt-4o".into();
    gpt4o.cache_policy = agent_core::PromptCachePolicy::enabled_extended();
    let gpt4o_body = encode_request(&gpt4o, &cfg).expect("gpt-4o 编码应成功");
    assert!(gpt4o_body.get("prompt_cache_retention").is_none());
    assert!(gpt4o_body.get("prompt_cache_options").is_none());

    let custom_cfg = OpenAiResponsesConfig {
        supports_prompt_cache_retention: false,
        ..OpenAiResponsesConfig::default()
    };
    let custom_body = encode_request(&req, &custom_cfg).expect("关闭 retention 编码应成功");
    assert_eq!(custom_body["prompt_cache_key"], "preset-code-ws-abc");
    assert!(custom_body.get("prompt_cache_retention").is_none());

    // 5. cache_key 为空或纯空白时省略 prompt_cache_key
    for blank_key in [None, Some(String::new()), Some("   \t ".into())] {
        let req_blank_key = ModelRequest {
            model: "gpt-5".into(),
            system: Some(SystemPrompt {
                static_blocks: vec!["L0".into()],
                session_blocks: Vec::new(),
                cache_key: blank_key,
            }),
            messages: base_msg.clone(),
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        };
        let body = encode_request(&req_blank_key, &cfg).expect("空白 cache_key 应正常编码");
        assert_eq!(body["instructions"], "L0");
        assert!(body.get("prompt_cache_key").is_none());
    }

    // 6. 两段全空白时省略 instructions，若带非空 cache_key 仍保留顶层 prompt_cache_key
    let req_key_only = ModelRequest {
        model: "gpt-5".into(),
        system: Some(SystemPrompt {
            static_blocks: vec![" ".into()],
            session_blocks: Vec::new(),
            cache_key: Some("route-only".into()),
        }),
        messages: base_msg,
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };
    let body = encode_request(&req_key_only, &cfg).expect("仅 cache_key 编码应成功");
    assert!(body.get("instructions").is_none());
    assert_eq!(body["prompt_cache_key"], "route-only");
}
