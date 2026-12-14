use agent_core::{
    ContentBlock, ContextInput, CoreError, ImageSource, Message, ProtocolKind, ReasoningOpaque,
    Role, SystemPrompt, ToolDefinition, ToolResultContent,
};
use serde_json::json;

use crate::estimate::estimate_request_tokens;
use crate::{ContextBudgetConfig, ContextManagerConfig, ContextManagerPlugin};

use super::{COMPACT_TRUNCATION_NOTICE, TRUNCATION_NOTICE};

fn layer3_only_plugin() -> ContextManagerPlugin {
    ContextManagerPlugin::new(ContextManagerConfig {
        micro_prune_enabled: false,
        ..ContextManagerConfig::default()
    })
}

fn user_msg(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn asst_msg(text: &str) -> Message {
    Message {
        role: Role::Assistant,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn asst_tool_use(ids: &[&str]) -> Message {
    Message {
        role: Role::Assistant,
        content: ids
            .iter()
            .map(|id| ContentBlock::ToolUse {
                id: (*id).to_owned(),
                name: "file_read".into(),
                input: json!({ "path": format!("{id}.txt") }),
            })
            .collect(),
    }
}

fn tool_result(id: &str, text: &str) -> Message {
    Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: id.to_owned(),
            content: vec![ToolResultContent::Text(text.to_owned())],
            is_error: false,
        }],
    }
}

fn stored_history(history: Vec<Message>) -> Vec<agent_core::StoredMessage> {
    history
        .into_iter()
        .enumerate()
        .map(|(seq, message)| agent_core::StoredMessage {
            id: format!("s1:msg:{seq}"),
            session_id: "s1".into(),
            seq: seq as u64,
            message,
            created_at_ms: seq as i64,
        })
        .collect()
}

fn make_input(history: Vec<Message>, max_context_tokens: Option<u64>) -> ContextInput {
    ContextInput {
        session_id: "s1".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        system: Some(SystemPrompt::from_plain("保持简洁")),
        history: stored_history(history),
        tools: Vec::new(),
        latest_compaction: None,
        last_usage: None,
        max_context_tokens,
        window_tokens_known: None,
        max_output_tokens: None,
        auto_compact_enabled: None,
        auto_compact_threshold_percent: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: Default::default(),
    }
}

#[test]
fn zero_budget_or_zero_default_config_returns_invalid_input() {
    let plugin = layer3_only_plugin();
    let err = plugin
        .prepare_sync(make_input(vec![], Some(0)))
        .expect_err("Some(0) 必须返回 InvalidInput");
    assert!(matches!(err, CoreError::InvalidInput { .. }));

    let zero_cfg_plugin = ContextManagerPlugin::with_budget(ContextBudgetConfig {
        default_context_window: 0,
        ..ContextBudgetConfig::default()
    });
    let err = zero_cfg_plugin
        .prepare_sync(make_input(vec![user_msg("hi")], None))
        .expect_err("default_context_window == 0 必须返回 InvalidInput");
    assert!(matches!(err, CoreError::InvalidInput { .. }));
}

#[test]
fn empty_or_no_valid_user_history_returns_empty_messages() {
    let plugin = layer3_only_plugin();
    let empty = plugin
        .prepare_sync(make_input(vec![], Some(2000)))
        .expect("空历史合法");
    assert!(empty.messages.is_empty());
    assert_eq!(empty.system, Some(SystemPrompt::from_plain("保持简洁")));

    let no_user = plugin
        .prepare_sync(make_input(
            vec![asst_msg("孤立回复"), tool_result("orphan", "结果")],
            Some(2000),
        ))
        .expect("无有效 User 返回空消息");
    assert!(no_user.messages.is_empty());
}

#[test]
fn sanitizes_leading_fragments_orphan_results_and_unmatched_tool_uses() {
    let plugin = layer3_only_plugin();
    let history = vec![
        asst_msg("前导助手碎片"),
        tool_result("lead_orphan", "前导孤立工具结果"),
        user_msg("有效问题"),
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Text {
                    text: "保留合法文本".into(),
                },
                ContentBlock::ToolUse {
                    id: "missing_res".into(),
                    name: "file_read".into(),
                    input: json!({}),
                },
            ],
        },
        tool_result("stray_id", "无前序匹配的孤立结果"),
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::ToolUse {
                    id: "ok_1".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "a" }),
                },
                ContentBlock::ToolUse {
                    id: "missing_2".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "b" }),
                },
            ],
        },
        tool_result("ok_1", "成功配对结果"),
    ];

    let prepared = plugin
        .prepare_sync(make_input(history, Some(20_000)))
        .expect("清洗成功");

    assert_eq!(prepared.messages[0], user_msg("有效问题"));
    assert_eq!(prepared.messages[1], asst_msg("保留合法文本"));
    assert_eq!(prepared.messages.len(), 4);
    assert_eq!(prepared.messages[2].content.len(), 1);
    assert!(matches!(
        &prepared.messages[2].content[0],
        ContentBlock::ToolUse { id, .. } if id == "ok_1"
    ));
    assert_eq!(prepared.messages[3], tool_result("ok_1", "成功配对结果"));
}

#[test]
fn level1_drops_oldest_complete_user_turns_preserving_order() {
    let plugin = layer3_only_plugin();
    let history = vec![
        user_msg(&"第一轮问题".repeat(30)),
        asst_msg(&"第一轮回复".repeat(30)),
        user_msg(&"第二轮问题".repeat(30)),
        asst_msg(&"第二轮回复".repeat(30)),
        user_msg("第三轮最新问题"),
    ];

    let concise = SystemPrompt::from_plain("保持简洁");
    let t23_tokens = estimate_request_tokens(Some(&concise), &[], &history[2..]);
    let all_tokens = estimate_request_tokens(Some(&concise), &[], &history);
    assert!(all_tokens > t23_tokens);
    let target_window = (t23_tokens.saturating_mul(4) / 3).saturating_add(16);
    assert!(target_window * 3 / 4 < all_tokens);

    let prepared = plugin
        .prepare_sync(make_input(history.clone(), Some(target_window)))
        .expect("多轮裁剪成功");

    assert_eq!(prepared.system, Some(concise));
    assert_eq!(prepared.messages, history[2..].to_vec());
    assert!(prepared.telemetry.applied_hard_truncate);
}

#[test]
fn level2_pins_anchor_user_and_drops_oldest_atomic_parallel_tool_groups() {
    let plugin = layer3_only_plugin();
    let anchor = user_msg("请帮我分析仓库结构");
    let g1_asst = asst_tool_use(&["g1_a", "g1_b"]);
    let g1_res_a = tool_result("g1_a", &"旧结果甲".repeat(40));
    let g1_res_b = tool_result("g1_b", &"旧结果乙".repeat(40));

    let g2_asst = asst_tool_use(&["g2_a", "g2_b"]);
    let g2_res_a = Message {
        role: Role::User,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "g2_a".into(),
            content: vec![ToolResultContent::Text("最新结果甲".into())],
            is_error: false,
        }],
    };
    let g2_res_b = tool_result("g2_b", "最新结果乙");

    let history = vec![
        anchor.clone(),
        g1_asst,
        g1_res_a,
        g1_res_b,
        g2_asst.clone(),
        g2_res_a.clone(),
        g2_res_b.clone(),
    ];

    let expected_kept = vec![anchor.clone(), g2_asst, g2_res_a, g2_res_b];
    let concise = SystemPrompt::from_plain("保持简洁");
    let kept_tokens = estimate_request_tokens(Some(&concise), &[], &expected_kept);
    let all_tokens = estimate_request_tokens(Some(&concise), &[], &history);
    let window = (kept_tokens.saturating_mul(4) / 3).saturating_add(20);
    assert!(window * 3 / 4 < all_tokens);

    let prepared = plugin
        .prepare_sync(make_input(history, Some(window)))
        .expect("末轮原子组裁剪成功");

    assert_eq!(prepared.messages, expected_kept);
}

#[test]
fn stage4_truncates_oversized_tool_result_utf8_safely_with_cjk_and_emoji() {
    let plugin = layer3_only_plugin();
    let anchor = user_msg("读这个大文件");
    let asst = asst_tool_use(&["big_call"]);
    let big_text = "你好世界\u{1F680}\u{2728}代码片段".repeat(200);
    let res = tool_result("big_call", &big_text);
    let history = vec![anchor.clone(), asst.clone(), res];

    let prepared = plugin
        .prepare_sync(make_input(history, Some(400)))
        .expect("UTF-8 截断成功");

    assert_eq!(prepared.messages.len(), 3);
    assert_eq!(prepared.messages[0], anchor);
    assert_eq!(prepared.messages[1], asst);
    let ContentBlock::ToolResult { content, .. } = &prepared.messages[2].content[0] else {
        panic!("应保留 ToolResult");
    };
    let ToolResultContent::Text(truncated) = &content[0] else {
        panic!("应保留 ToolResult Text");
    };
    assert!(truncated.len() < big_text.len());
    assert!(
        truncated.ends_with(TRUNCATION_NOTICE) || truncated.ends_with(COMPACT_TRUNCATION_NOTICE)
    );
    let concise = SystemPrompt::from_plain("保持简洁");
    let final_tokens = estimate_request_tokens(Some(&concise), &[], &prepared.messages);
    assert!(
        final_tokens <= 300,
        "400 窗口 25% 预留后输入预算为 300，实际={final_tokens}"
    );
}

#[test]
fn stage4_drops_latest_tool_group_if_still_over_and_never_empties_anchor_user() {
    let plugin = layer3_only_plugin();
    let anchor = user_msg(&"超长中文用户提问\u{1F680}".repeat(80));
    let asst = asst_tool_use(&["img_call"]);
    let res = Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "img_call".into(),
            content: vec![ToolResultContent::Image(ImageSource::Url {
                url: "https://example.com/huge.png".into(),
            })],
            is_error: false,
        }],
    };

    let prepared = plugin
        .prepare_sync(make_input(vec![anchor, asst, res], Some(200)))
        .expect("退回并截断 anchor_user");

    assert_eq!(prepared.messages.len(), 1);
    assert_eq!(prepared.messages[0].role, Role::User);
    let ContentBlock::Text { text } = &prepared.messages[0].content[0] else {
        panic!("应保留 User 文本");
    };
    assert!(!text.is_empty(), "严禁将唯一 User.Text 截成空串");

    let floor = plugin
        .prepare_sync(make_input(vec![user_msg("你好世界")], Some(1)))
        .expect("极小预算保底返回最小合法单元");
    assert_eq!(floor.messages.len(), 1);
    let ContentBlock::Text { text } = &floor.messages[0].content[0] else {
        panic!("应保留 User 文本");
    };
    assert!(!text.is_empty(), "极小窗口下也绝不可为空串");
}

#[test]
fn preserves_thinking_opaque_when_within_budget() {
    let plugin = layer3_only_plugin();
    let opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "sig_abc".into(),
        item_id: None,
    };
    let history = vec![
        user_msg("你好"),
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "思考".into(),
                    opaque: Some(opaque.clone()),
                },
                ContentBlock::Text {
                    text: "回复".into(),
                },
            ],
        },
    ];
    let prepared = plugin
        .prepare_sync(make_input(history.clone(), Some(20_000)))
        .expect("预算充足原样保留");
    assert_eq!(prepared.messages, history);
}

#[test]
fn max_context_tokens_overrides_default_and_none_uses_config_default() {
    let small_default = ContextManagerPlugin::new(ContextManagerConfig {
        budget: ContextBudgetConfig {
            default_context_window: 300,
            ..ContextBudgetConfig::default()
        },
        micro_prune_enabled: false,
        ..ContextManagerConfig::default()
    });
    let history = vec![
        user_msg(&"旧轮问题".repeat(40)),
        asst_msg(&"旧轮回复".repeat(40)),
        user_msg("最新短问题"),
    ];

    let by_default = small_default
        .prepare_sync(make_input(history.clone(), None))
        .expect("使用默认窗口裁剪成功");
    assert_eq!(by_default.messages, vec![user_msg("最新短问题")]);

    let by_override = small_default
        .prepare_sync(make_input(history.clone(), Some(20_000)))
        .expect("显式窗口覆盖默认成功");
    assert_eq!(by_override.messages, history);
}

#[test]
fn strips_non_adjacent_duplicate_and_empty_id_tool_blocks() {
    let plugin = layer3_only_plugin();
    let history = vec![
        user_msg("开始"),
        asst_tool_use(&["split_id"]),
        user_msg("插话"),
        tool_result("split_id", "迟到的孤立结果"),
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::ToolUse {
                    id: String::new(),
                    name: "file_read".into(),
                    input: json!({}),
                },
                ContentBlock::ToolUse {
                    id: "dup_id".into(),
                    name: "file_read".into(),
                    input: json!({ "a": 1 }),
                },
                ContentBlock::ToolUse {
                    id: "dup_id".into(),
                    name: "file_read".into(),
                    input: json!({ "a": 2 }),
                },
            ],
        },
        tool_result("dup_id", "首次结果"),
        tool_result("dup_id", "重复结果"),
    ];

    let prepared = plugin
        .prepare_sync(make_input(history, Some(20_000)))
        .expect("清洗成功");

    assert_eq!(prepared.messages.len(), 4);
    assert_eq!(prepared.messages[0], user_msg("开始"));
    assert_eq!(prepared.messages[1], user_msg("插话"));
    assert_eq!(prepared.messages[2].content.len(), 1);
    assert!(matches!(
        &prepared.messages[2].content[0],
        ContentBlock::ToolUse { id, input, .. } if id == "dup_id" && input == &json!({ "a": 1 })
    ));
    assert_eq!(prepared.messages[3], tool_result("dup_id", "首次结果"));
}

#[test]
fn water_filling_keeps_short_tool_result_intact_and_truncates_only_large_one() {
    let plugin = layer3_only_plugin();
    let anchor = user_msg("并行读取两个文件");
    let asst = asst_tool_use(&["short_call", "long_call"]);
    let short_res = tool_result("short_call", "ok");
    let long_res = tool_result("long_call", &"长输出内容\u{1F525}".repeat(200));

    let prepared = plugin
        .prepare_sync(make_input(
            vec![anchor, asst, short_res.clone(), long_res],
            Some(500),
        ))
        .expect("并行水平衡截断成功");

    assert_eq!(prepared.messages.len(), 4);
    assert_eq!(prepared.messages[2], short_res);
    let ContentBlock::ToolResult { content, .. } = &prepared.messages[3].content[0] else {
        panic!("应保留长结果 ToolResult");
    };
    let ToolResultContent::Text(truncated) = &content[0] else {
        panic!("应保留长结果 Text");
    };
    assert!(
        truncated.ends_with(TRUNCATION_NOTICE) || truncated.ends_with(COMPACT_TRUNCATION_NOTICE)
    );
    let concise = SystemPrompt::from_plain("保持简洁");
    assert!(estimate_request_tokens(Some(&concise), &[], &prepared.messages) <= 375);
}

#[test]
fn tool_definitions_overhead_counts_against_budget() {
    let plugin = layer3_only_plugin();
    let heavy_tools = vec![ToolDefinition {
        name: "heavy_tool".into(),
        description: "复杂工具说明".repeat(40),
        input_schema: json!({
            "type": "object",
            "properties": {
                "payload": { "type": "string", "description": "参数说明".repeat(40) }
            }
        }),
        strict: Some(true),
    }];
    let history = vec![
        user_msg("第一轮问题"),
        asst_msg("第一轮回复"),
        user_msg("第二轮问题"),
    ];

    let with_tools_all = estimate_request_tokens(None, &heavy_tools, &history);
    let with_tools_last = estimate_request_tokens(None, &heavy_tools, &history[2..]);
    assert!(with_tools_all > with_tools_last);

    let window = (with_tools_last.saturating_mul(4) / 3).saturating_add(4);
    assert!(window * 3 / 4 < with_tools_all);

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: stored_history(history),
            tools: heavy_tools,
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(window),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("计入 tools 开销后裁剪成功");

    assert_eq!(prepared.messages, vec![user_msg("第二轮问题")]);
}

#[test]
fn strips_empty_user_text_and_recognizes_image_only_user_anchor() {
    let plugin = layer3_only_plugin();
    let leading_empty = plugin
        .prepare_sync(make_input(
            vec![user_msg(""), asst_msg("前导助手碎片"), user_msg("有效问题")],
            Some(20_000),
        ))
        .expect("清理前导空 User 成功");
    assert_eq!(leading_empty.messages, vec![user_msg("有效问题")]);

    let only_empty = plugin
        .prepare_sync(make_input(
            vec![user_msg(""), asst_msg("无主回复")],
            Some(20_000),
        ))
        .expect("全空 User 返回空列表");
    assert!(only_empty.messages.is_empty());

    let image_user = Message {
        role: Role::User,
        content: vec![ContentBlock::Image {
            source: ImageSource::Url {
                url: "https://example.com/only-image.png".into(),
            },
        }],
    };
    let image_anchored = plugin
        .prepare_sync(make_input(
            vec![asst_msg("前导碎片"), image_user.clone()],
            Some(200),
        ))
        .expect("纯图片 User 锚点保底保留");
    assert_eq!(image_anchored.messages, vec![image_user]);
}

#[test]
fn short_anchor_with_tool_result_image_drops_tool_group_leaving_anchor_untouched() {
    let plugin = layer3_only_plugin();
    let short_anchor = user_msg("看图");
    let asst = asst_tool_use(&["img_only"]);
    let res = Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "img_only".into(),
            content: vec![ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "AA==".into(),
            })],
            is_error: false,
        }],
    };

    let prepared = plugin
        .prepare_sync(make_input(vec![short_anchor.clone(), asst, res], Some(200)))
        .expect("超限图片工具组应整组丢弃");
    assert_eq!(prepared.messages, vec![short_anchor]);
}

#[test]
fn tight_budget_uses_compact_truncation_notice_with_utf8_prefix() {
    let plugin = layer3_only_plugin();
    let anchor = user_msg("读");
    let asst = asst_tool_use(&["tight_call"]);
    let skeleton_res = tool_result("tight_call", "");
    let base = estimate_request_tokens(None, &[], &[anchor.clone(), asst.clone(), skeleton_res]);
    let no_reserve_plugin = ContextManagerPlugin::new(ContextManagerConfig {
        budget: ContextBudgetConfig {
            default_context_window: 32_768,
            output_reserve_tokens: 0,
            safety_margin_tokens: 0,
            max_reserve_percent: 0,
        },
        micro_prune_enabled: false,
        ..ContextManagerConfig::default()
    });
    let target_budget = base + 15;
    let prepared = no_reserve_plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: stored_history(vec![
                anchor,
                asst,
                tool_result("tight_call", &"中文测试内容abcdefgh".repeat(20)),
            ]),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(target_budget),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("紧凑截断分支成功");

    assert_eq!(prepared.messages.len(), 3);
    let ContentBlock::ToolResult { content, .. } = &prepared.messages[2].content[0] else {
        panic!("应保留 ToolResult");
    };
    let ToolResultContent::Text(truncated) = &content[0] else {
        panic!("应保留 ToolResult Text");
    };
    assert!(truncated.ends_with(COMPACT_TRUNCATION_NOTICE));
    assert!(!truncated.ends_with(TRUNCATION_NOTICE));
    assert!(truncated.len() > COMPACT_TRUNCATION_NOTICE.len());
    assert!(estimate_request_tokens(None, &[], &prepared.messages) <= target_budget);

    let full = plugin
        .prepare_sync(make_input(
            vec![
                user_msg("读"),
                asst_tool_use(&["tight_call"]),
                tool_result("tight_call", "短"),
            ],
            Some(20_000),
        ))
        .expect("大窗口正常通过");
    assert_eq!(full.messages.len(), 3);
}

#[test]
fn max_output_tokens_overrides_default_reserve_and_none_uses_config_reserve() {
    let plugin = layer3_only_plugin();
    let chunk = "a".repeat(40_000);
    let mut history = Vec::new();
    for idx in 0..8 {
        history.push(user_msg(&format!("U{idx}:{chunk}")));
        history.push(asst_msg(&format!("A{idx}:{chunk}")));
    }
    history.push(user_msg("最新问题"));

    let total_tokens = estimate_request_tokens(None, &[], &history);
    assert!(total_tokens > 150_000 && total_tokens <= 194_880);

    let kept_default = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: stored_history(history.clone()),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("默认预留应成功");
    assert_eq!(kept_default.messages.len(), history.len());

    let trimmed = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: stored_history(history),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: Some(48_976),
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("显式输出预留裁剪应成功");
    assert!(trimmed.messages.len() < 17);
    let final_tokens = estimate_request_tokens(None, &[], &trimmed.messages);
    assert!(final_tokens <= 200_000 - 48_976 - 1_024);
}

#[test]
fn recognizes_image_ref_user_anchor_and_strips_non_user_image_ref() {
    let plugin = layer3_only_plugin();
    let img_ref = ContentBlock::ImageRef {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        byte_size: 0,
        width: 0,
        height: 0,
    };
    let image_ref_user = Message {
        role: Role::User,
        content: vec![img_ref.clone()],
    };
    let assistant_with_image_ref = Message {
        role: Role::Assistant,
        content: vec![
            img_ref.clone(),
            ContentBlock::Text {
                text: "已看到截图".into(),
            },
        ],
    };
    let prepared = plugin
        .prepare_sync(make_input(
            vec![
                asst_msg("前导孤立助手消息"),
                image_ref_user.clone(),
                assistant_with_image_ref,
                asst_tool_use(&["call_ref"]),
                tool_result("call_ref", "ok"),
                Message {
                    role: Role::Tool,
                    content: vec![img_ref],
                },
            ],
            Some(20_000),
        ))
        .expect("含 ImageRef 的历史清理应成功");

    assert_eq!(
        prepared.messages[0], image_ref_user,
        "纯 ImageRef 用户消息必须识别为非空锚点保留"
    );
    assert_eq!(prepared.messages[1], asst_msg("已看到截图"));
    assert_eq!(prepared.messages.len(), 4);
}
