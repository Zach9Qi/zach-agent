#![cfg(test)]
#![allow(clippy::too_many_lines)]

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ProtocolKind, ReasoningConfig,
    ReasoningEffort, ReasoningOpaque, Role, SystemPrompt, ToolDefinition, ToolImageRef,
    ToolResultContent,
};
use serde_json::{Value, json};

use super::encode_request;
use crate::{MaxTokensParam, OpenAiChatConfig, SystemRole};

#[test]
fn encodes_full_request_drops_all_thinking_skips_empty_assistant_and_splits_tool_results() {
    let request = ModelRequest {
        model: "gpt-4o-2024-11-20".into(),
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
            // 仅含外源/本协议推理块与空文本的 Assistant：过滤后变空，整条必须被跳过。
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
                    ContentBlock::Thinking {
                        text: "兼容网关 reasoning_content".into(),
                        opaque: None,
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_resp_02".into(),
                            item_id: Some("rs_02".into()),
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
                    ContentBlock::Thinking {
                        text: "绝不可伪装成普通文本的推理".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiChatCompletions,
                            payload: "ignored".into(),
                            item_id: None,
                        }),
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
        temperature: Some(0.25),
        stop_sequences: vec!["</done>".into(), "END".into()],
        reasoning: Some(ReasoningConfig {
            effort: ReasoningEffort::High,
        }),
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    let body = encode_request(&request, &OpenAiChatConfig::default()).expect("编码合法请求应成功");
    assert_eq!(body["model"], "gpt-4o-2024-11-20");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"], json!({ "include_usage": true }));
    assert_eq!(body["max_completion_tokens"], 2048);
    assert!(body.get("max_tokens").is_none());
    assert_eq!(body["temperature"], 0.25);
    assert_eq!(body["stop"], json!(["</done>", "END"]));
    assert_eq!(body["reasoning_effort"], "high");

    assert_eq!(
        body["tools"],
        json!([
            {
                "type": "function",
                "function": {
                    "name": "read_file",
                    "description": "读取文件",
                    "parameters": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    },
                    "strict": true
                }
            },
            {
                "type": "function",
                "function": {
                    "name": "noop",
                    "description": "空操作",
                    "parameters": { "type": "object" }
                }
            }
        ])
    );

    let messages = body["messages"].as_array().expect("messages 必须为数组");
    // system(developer) + user + assistant + 2 条 tool + 1 条聚合 tool-image user = 6 条
    assert_eq!(messages.len(), 6);

    assert_eq!(
        messages[0],
        json!({ "role": "developer", "content": "你是桌面开发助手" })
    );
    assert_eq!(
        messages[1],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "请分析这两张图" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0KGgo=" } },
                { "type": "image_url", "image_url": { "url": "https://example.invalid/a.png" } }
            ]
        })
    );
    assert_eq!(
        messages[2],
        json!({
            "role": "assistant",
            "content": "我先调用两个工具。",
            "tool_calls": [
                {
                    "id": "call_01",
                    "type": "function",
                    "function": {
                        "name": "read_file",
                        "arguments": "{\"path\":\"Cargo.toml\"}"
                    }
                },
                {
                    "id": "call_02",
                    "type": "function",
                    "function": {
                        "name": "noop",
                        "arguments": "{}"
                    }
                }
            ]
        })
    );
    assert_eq!(
        messages[3],
        json!({
            "role": "tool",
            "tool_call_id": "call_01",
            "content": "读取正常\n[tool image attached in following user message]\n[tool image attached in following user message]"
        })
    );
    assert_eq!(
        messages[4],
        json!({
            "role": "tool",
            "tool_call_id": "call_02",
            "content": "[tool_error]\n权限不足\n[tool image attached in following user message]"
        })
    );
    assert_eq!(
        messages[5],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "[tool image for tool_call_id: call_01]" },
                { "type": "image_url", "image_url": { "url": "data:image/webp;base64,UklGRg==" } },
                { "type": "text", "text": "[tool image for tool_call_id: call_01]" },
                { "type": "image_url", "image_url": { "url": "https://example.invalid/tool.png" } },
                { "type": "text", "text": "[tool image for tool_call_id: call_02]" },
                { "type": "image_url", "image_url": { "url": "data:image/jpeg;base64,/9j/4AAQ" } }
            ]
        })
    );

    let serialized = serde_json::to_string(&body).expect("序列化失败");
    assert!(
        !serialized.contains("绝不可伪装成普通文本的推理"),
        "不得把 Thinking 文本混入出站请求：{serialized}"
    );
    assert!(!serialized.contains("Anthropic 内部推理"));
}

#[test]
fn supports_compat_options_and_omits_optional_fields() {
    let req = ModelRequest {
        model: "deepseek-chat".into(),
        system: Some(SystemPrompt::from_plain("系统提示")),
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "你好".into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call_only".into(),
                    name: "ping".into(),
                    input: json!({}),
                }],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call_only".into(),
                    content: vec![ToolResultContent::Text(String::new())],
                    is_error: false,
                }],
            },
        ],
        tools: vec![],
        max_tokens: Some(512),
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    let compat_cfg = OpenAiChatConfig {
        system_role: SystemRole::System,
        max_tokens_param: MaxTokensParam::MaxTokens,
        include_usage: false,
        ..OpenAiChatConfig::default()
    };

    let body = encode_request(&req, &compat_cfg).expect("兼容模式编码应成功");
    let obj = body.as_object().expect("应为对象");
    assert!(!obj.contains_key("stream_options"));
    assert!(!obj.contains_key("max_completion_tokens"));
    assert_eq!(body["max_tokens"], 512);
    assert!(!obj.contains_key("tools"));
    assert!(!obj.contains_key("temperature"));
    assert!(!obj.contains_key("stop"));
    assert!(!obj.contains_key("reasoning_effort"));
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(
        body["messages"][1],
        json!({ "role": "user", "content": "你好" })
    );
    // 纯 tool_calls 的 assistant 不带冗余空 content
    assert!(body["messages"][2].get("content").is_none());
    // 空输出 ToolResult 仍必须保留对应 tool 消息以维持 tool_call_id 配对
    assert_eq!(
        body["messages"][3],
        json!({ "role": "tool", "tool_call_id": "call_only", "content": "" })
    );

    // system 为空串时不得生成空 developer/system 消息
    let mut empty_sys_req = req;
    empty_sys_req.system = Some(SystemPrompt::from_plain(""));
    let empty_sys_body = encode_request(&empty_sys_req, &compat_cfg).expect("空 system 应正常编码");
    assert_eq!(empty_sys_body["messages"][0]["role"], "user");
    assert_eq!(
        empty_sys_body["messages"]
            .as_array()
            .expect("messages 必须为数组")
            .len(),
        3
    );
}

#[test]
fn validates_preconditions_and_filters_role_mismatched_blocks() {
    let base = ModelRequest {
        model: "gpt-4o".into(),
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
    let cfg = OpenAiChatConfig::default();

    // 1. 空白模型名
    let mut blank = base.clone();
    blank.model = "  ".into();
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

    // 4. 非对象 ToolUse.input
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

    // 5. 仅含 system 与全空消息时报错
    let mut only_system = base.clone();
    only_system.system = Some(SystemPrompt::from_plain("仅系统提示"));
    only_system.messages = vec![Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: String::new(),
        }],
    }];
    assert!(matches!(
        encode_request(&only_system, &cfg),
        Err(CoreError::InvalidInput { .. })
    ));

    // 6. 角色错位块静默过滤
    let mut mismatched = base;
    mismatched.messages = vec![
        Message {
            role: Role::User,
            content: vec![
                ContentBlock::Thinking {
                    text: "错位思考".into(),
                    opaque: None,
                },
                ContentBlock::ToolUse {
                    id: "u1".into(),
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
                    tool_use_id: "x".into(),
                    content: vec![ToolResultContent::Text("错位结果".into())],
                    is_error: false,
                },
                ContentBlock::Text {
                    text: "合法助手回复".into(),
                },
            ],
        },
    ];
    let encoded = encode_request(&mismatched, &cfg).expect("合法部分应正常编码");
    assert_eq!(
        encoded["messages"],
        json!([
            { "role": "user", "content": "合法用户输入" },
            { "role": "assistant", "content": "合法助手回复" }
        ])
    );

    // 7. 仅含单张图片的 User 消息不可被误弹出丢失，多段纯文本保留为 parts 数组
    let image_only_and_multi_text = ModelRequest {
        model: "gpt-4o".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    },
                }],
            },
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "第一段".into(),
                    },
                    ContentBlock::Text {
                        text: "第二段".into(),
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
    let encoded_img =
        encode_request(&image_only_and_multi_text, &cfg).expect("纯图片与多段文本应编码成功");
    assert_eq!(
        encoded_img["messages"],
        json!([
            {
                "role": "user",
                "content": [
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
                ]
            },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": "第一段" },
                    { "type": "text", "text": "第二段" }
                ]
            }
        ])
    );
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
    let cfg = OpenAiChatConfig::default();

    let default_body = encode_request(&base, &cfg).expect("None 推理配置应编码成功");
    assert!(default_body.get("reasoning_effort").is_none());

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
        assert_eq!(body["reasoning_effort"], wire);
    }
}

#[test]
fn fails_closed_on_unhydrated_image_ref() {
    let cfg = OpenAiChatConfig::default();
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
            model: "gpt-4o".into(),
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
fn pure_text_tool_results_do_not_emit_extra_user_message() {
    let cfg = OpenAiChatConfig::default();
    let req = ModelRequest {
        model: "gpt-4o".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "c_txt".into(),
                    name: "read".into(),
                    input: json!({ "path": "Cargo.toml" }),
                }],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c_txt".into(),
                    content: vec![ToolResultContent::Text("ok".into())],
                    is_error: false,
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "继续".into(),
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
    let body = encode_request(&req, &cfg).expect("编码成功");
    let messages = body["messages"].as_array().expect("messages 数组");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["role"], "tool");
    assert_eq!(messages[2], json!({ "role": "user", "content": "继续" }));
}

#[test]
fn flushes_tool_images_before_mid_conversation_roles_keeps_adjacent_tool_groups_and_image_only_error()
 {
    let cfg = OpenAiChatConfig::default();
    let req = ModelRequest {
        model: "gpt-4o".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolUse {
                        id: "c_img_err".into(),
                        name: "shot".into(),
                        input: json!({}),
                    },
                    ContentBlock::ToolUse {
                        id: "c_txt_next".into(),
                        name: "stat".into(),
                        input: json!({}),
                    },
                ],
            },
            // 相邻两条 Role::Tool 消息：第 1 条仅含图片且 is_error=true，第 2 条纯文本
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c_img_err".into(),
                    content: vec![ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    })],
                    is_error: true,
                }],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c_txt_next".into(),
                    content: vec![ToolResultContent::Text("ok".into())],
                    is_error: false,
                }],
            },
            // 后接中段 Assistant 与后续含图 ToolResult + User，验证两个 flush 边界均紧跟在对应工具群之后
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Text {
                        text: "继续看第二张".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "c_mid".into(),
                        name: "read".into(),
                        input: json!({ "path": "b.png" }),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c_mid".into(),
                    content: vec![ToolResultContent::Image(ImageSource::Url {
                        url: "https://example.invalid/mid.png".into(),
                    })],
                    is_error: false,
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "总结".into(),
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

    let body = encode_request(&req, &cfg).expect("编码成功");
    let messages = body["messages"].as_array().expect("messages 数组");
    assert_eq!(messages.len(), 8);
    // 相邻两条 Role::Tool 必须连续输出，不得被 user 图片消息拆开
    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(
        messages[1],
        json!({
            "role": "tool",
            "tool_call_id": "c_img_err",
            "content": "[tool_error]\n[tool image attached in following user message]"
        })
    );
    assert_eq!(
        messages[2],
        json!({
            "role": "tool",
            "tool_call_id": "c_txt_next",
            "content": "ok"
        })
    );
    // 紧跟一条聚合 user 图片消息，随后才是中段 assistant
    assert_eq!(
        messages[3],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "[tool image for tool_call_id: c_img_err]" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
            ]
        })
    );
    assert_eq!(messages[4]["role"], "assistant");
    assert_eq!(
        messages[5],
        json!({
            "role": "tool",
            "tool_call_id": "c_mid",
            "content": "[tool image attached in following user message]"
        })
    );
    // 紧跟在中段 role:"tool" 之后、Role::User 之前的图片 user 消息
    assert_eq!(
        messages[6],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "[tool image for tool_call_id: c_mid]" },
                { "type": "image_url", "image_url": { "url": "https://example.invalid/mid.png" } }
            ]
        })
    );
    assert_eq!(messages[7], json!({ "role": "user", "content": "总结" }));
}

#[test]
fn aggregates_parallel_multi_tool_images_into_single_trailing_user_message() {
    let cfg = OpenAiChatConfig::default();
    let png = |data: &str| {
        ToolResultContent::Image(ImageSource::Base64 {
            media_type: "image/png".into(),
            data: data.into(),
        })
    };
    let req = ModelRequest {
        model: "gpt-4o".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::Assistant,
                content: ["c_a", "c_b"]
                    .into_iter()
                    .map(|id| ContentBlock::ToolUse {
                        id: id.into(),
                        name: "read".into(),
                        input: json!({}),
                    })
                    .collect(),
            },
            // 同一 Role::Tool 消息内并行两个工具结果，共 3 张图
            Message {
                role: Role::Tool,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "c_a".into(),
                        content: vec![png("AAAA"), png("BBBB")],
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "c_b".into(),
                        content: vec![ToolResultContent::Text("b.png".into()), png("CCCC")],
                        is_error: false,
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
    let messages = body["messages"].as_array().expect("messages 数组");
    assert_eq!(
        messages.len(),
        4,
        "两条 tool 后只允许一条聚合 user：{messages:#?}"
    );
    assert_eq!(
        (
            messages[1]["role"].as_str(),
            messages[1]["tool_call_id"].as_str()
        ),
        (Some("tool"), Some("c_a"))
    );
    assert_eq!(
        (
            messages[2]["role"].as_str(),
            messages[2]["tool_call_id"].as_str()
        ),
        (Some("tool"), Some("c_b"))
    );
    let url = |data: &str| json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{data}") } });
    assert_eq!(
        messages[3],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "[tool image for tool_call_id: c_a]" },
                url("AAAA"),
                { "type": "text", "text": "[tool image for tool_call_id: c_a]" },
                url("BBBB"),
                { "type": "text", "text": "[tool image for tool_call_id: c_b]" },
                url("CCCC")
            ]
        })
    );
}

#[test]
fn fails_closed_on_unhydrated_tool_image_ref() {
    let cfg = OpenAiChatConfig::default();
    let img_ref = ToolImageRef {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        width: 1,
        height: 1,
        byte_size: 16,
    };
    let req = ModelRequest {
        model: "gpt-4o".into(),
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
fn encodes_two_segment_system_prompt_official_cache_params_and_runtime_context() {
    let req = ModelRequest {
        model: "gpt-5.1".into(),
        system: Some(SystemPrompt {
            static_blocks: vec!["L0".into(), "  ".into()],
            session_blocks: vec!["L1".into(), "".into(), "L2".into()],
            cache_key: Some("pk-official-chat".into()),
        }),
        messages: vec![Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text { text: "hi".into() },
                ContentBlock::RuntimeContext {
                    text: "<runtime_context>\nDate: 2026-12-15\n</runtime_context>".into(),
                },
            ],
        }],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    // 1. 默认配置（第三方兼容网关安全模式）：不发 prompt_cache_key / retention / options
    let compat_body =
        encode_request(&req, &OpenAiChatConfig::default()).expect("默认配置编码应成功");
    assert!(compat_body.get("prompt_cache_key").is_none());
    assert!(compat_body.get("prompt_cache_retention").is_none());
    assert!(compat_body.get("prompt_cache_options").is_none());
    assert_eq!(
        compat_body["messages"][0],
        json!({ "role": "developer", "content": "L0\n\nL1\n\nL2" })
    );
    assert_eq!(
        compat_body["messages"][1],
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "hi" },
                { "type": "text", "text": "<runtime_context>\nDate: 2026-12-15\n</runtime_context>" }
            ]
        })
    );

    // 2. 官方 OpenAI 端点（supports_prompt_cache_params = true）：透传 prompt_cache_key 与模型分流保留参数
    let official_cfg = OpenAiChatConfig {
        supports_prompt_cache_params: true,
        ..OpenAiChatConfig::default()
    };
    let official_body = encode_request(&req, &official_cfg).expect("官方端点编码应成功");
    assert_eq!(official_body["prompt_cache_key"], "pk-official-chat");
    assert_eq!(official_body["prompt_cache_retention"], "24h");
    assert!(official_body.get("prompt_cache_options").is_none());

    // 3. 官方端点 + Disabled：省略全部缓存字段
    let mut disabled = req.clone();
    disabled.cache_policy = agent_core::PromptCachePolicy::Disabled;
    let dis_body = encode_request(&disabled, &official_cfg).expect("禁用缓存编码应成功");
    assert!(dis_body.get("prompt_cache_key").is_none());
    assert!(dis_body.get("prompt_cache_retention").is_none());

    // 4. system 角色与全空白系统提示词
    let sys_cfg = OpenAiChatConfig {
        system_role: SystemRole::System,
        ..OpenAiChatConfig::default()
    };
    let sys_body = encode_request(&req, &sys_cfg).expect("system 角色编码应成功");
    assert!(sys_body.get("prompt_cache_key").is_none());
    assert_eq!(
        sys_body["messages"][0],
        json!({ "role": "system", "content": "L0\n\nL1\n\nL2" })
    );

    let mut blank_req = req;
    blank_req.system = Some(SystemPrompt {
        static_blocks: vec!["   ".into()],
        session_blocks: Vec::new(),
        cache_key: Some("ignored".into()),
    });
    let blank_body = encode_request(&blank_req, &sys_cfg).expect("空白 system 编码应成功");
    assert!(blank_body.get("prompt_cache_key").is_none());
    assert_eq!(blank_body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(blank_body["messages"][0]["role"], "user");
}
