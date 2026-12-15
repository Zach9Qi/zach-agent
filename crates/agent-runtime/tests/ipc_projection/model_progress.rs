use agent_core::{
    AgentEvent, BoxFuture, CoreError, Hook, ModelRequest, ModelStreamEvent, PartialUsage,
    ProtocolKind, ReasoningOpaque, StopReason, StreamBlockDelta, StreamBlockKind,
};
use agent_runtime::{
    ChatStreamEvent, LiveModelProgressTracker, PartialUsageDto, project_agent_event,
};

use super::support::{assert_no_empty_usage_object, assert_no_json_null};

struct RewriteModelHook(&'static str);

impl Hook for RewriteModelHook {
    fn before_model<'a>(
        &'a self,
        _step_index: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        request.model = self.0.to_owned();
        Box::pin(std::future::ready(Ok(())))
    }
}

fn empty_model_request(model: &str) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: None,
        messages: Vec::new(),
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

#[test]
fn model_progress_projection_filters_placeholder_outputs_folds_empty_usage_and_skips_empty_frames()
{
    // 1. Anthropic MessageStart 仅含输入侧与占位 output_tokens：必须保留输入/缓存字段、过滤占位 output/reasoning/total。
    let start_with_usage = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_internal_01".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(1500),
                output_tokens: Some(2),
                cache_read_tokens: Some(1000),
                cache_creation_tokens: Some(180),
                reasoning_tokens: Some(5),
                total_tokens: Some(1502),
            }),
        },
    };
    let projected =
        project_agent_event(&start_with_usage).expect("MessageStart 应投影为 ModelProgress");
    assert_eq!(
        projected,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                input_tokens: Some(1500),
                output_tokens: None,
                cache_read_tokens: Some(1000),
                cache_creation_tokens: Some(180),
                reasoning_tokens: None,
                total_tokens: None,
            }),
        }
    );
    let start_val = serde_json::to_value(&projected).unwrap();
    assert_no_json_null(&start_val, "start_with_usage");
    assert_no_empty_usage_object(&start_val, "start_with_usage");
    assert!(start_val.get("responseId").is_none());
    assert!(start_val.get("response_id").is_none());
    assert!(start_val["usage"].get("outputTokens").is_none());
    assert!(start_val["usage"].get("reasoningTokens").is_none());
    assert!(start_val["usage"].get("totalTokens").is_none());

    // 2. MessageStart 含非空白 model 但仅有占位 output_tokens：usage 必须折叠为 None，严禁输出 "usage": {}。
    let start_model_only = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_internal_02".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                output_tokens: Some(1),
                ..PartialUsage::default()
            }),
        },
    };
    let projected_model_only =
        project_agent_event(&start_model_only).expect("含非空白模型名时应产出 ModelProgress");
    assert_eq!(
        projected_model_only,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: None,
            usage: None,
        }
    );
    let model_only_val = serde_json::to_value(&projected_model_only).unwrap();
    assert_no_json_null(&model_only_val, "start_model_only");
    assert_no_empty_usage_object(&model_only_val, "start_model_only");
    assert!(model_only_val.get("usage").is_none());

    // 3. 空/空白 MessageStart（即使带占位 output_tokens）与全空 MessageDelta 必须返回 None。
    let empty_start = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_empty".into()),
            model: Some("   ".into()),
            usage: Some(PartialUsage {
                output_tokens: Some(1),
                ..PartialUsage::default()
            }),
        },
    };
    assert_eq!(project_agent_event(&empty_start), None);

    let empty_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage::default()),
        },
    };
    assert_eq!(project_agent_event(&empty_delta), None);

    // 4. 非空 MessageDelta 透传真实用量且零 null。
    let real_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                output_tokens: Some(88),
                reasoning_tokens: Some(20),
                ..PartialUsage::default()
            }),
        },
    };
    let projected_delta = project_agent_event(&real_delta).expect("非空 MessageDelta 应投影");
    assert_eq!(
        projected_delta,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                output_tokens: Some(88),
                reasoning_tokens: Some(20),
                ..PartialUsageDto::default()
            }),
        }
    );
    let delta_val = serde_json::to_value(&projected_delta).unwrap();
    assert_no_json_null(&delta_val, "real_delta");
    assert_no_empty_usage_object(&delta_val, "real_delta");
}

#[tokio::test]
async fn live_model_progress_tracker_propagates_rewritten_model_and_first_token_before_deltas() {
    // 场景 A：before_model 改模 + MessageStart { model: None, usage: None } + BlockStart(ToolUse) 触发首字。
    let tracker = LiveModelProgressTracker::new();
    let rewrite = RewriteModelHook("gpt-4o-mini");
    let tracker_hook = tracker.hook();

    let step0_started = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 0,
        model: Some("router-auto".into()),
    });
    assert_eq!(
        step0_started,
        vec![ChatStreamEvent::StepStarted {
            step_index: 0,
            model: Some("router-auto".into()),
        }]
    );

    let mut req = empty_model_request("router-auto");
    rewrite.before_model(0, &mut req).await.unwrap();
    tracker_hook.before_model(0, &mut req).await.unwrap();

    // 上游 MessageStart 未带 model 与 usage：必须透传改模后的 "gpt-4o-mini"。
    let after_start = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("resp_1".into()),
            model: None,
            usage: None,
        },
    });
    assert_eq!(
        after_start,
        vec![ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            usage: None,
        }]
    );

    // 非首字事件（空 BlockStart(Text)、空增量、ThinkingOpaque）不得触发首字。
    for non_trigger in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockStart {
            index: 1,
            kind: StreamBlockKind::Thinking,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(String::new()),
        },
        ModelStreamEvent::BlockDelta {
            index: 1,
            delta: StreamBlockDelta::Thinking(String::new()),
        },
        ModelStreamEvent::BlockDelta {
            index: 1,
            delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                protocol: ProtocolKind::AnthropicMessages,
                payload: "sig_hidden".into(),
                item_id: None,
            }),
        },
    ] {
        let emitted = tracker.project_event(&AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: non_trigger,
        });
        assert!(
            emitted.iter().all(|ev| !matches!(
                ev,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )),
            "非首字事件不得触发 first_token_ms：{emitted:?}"
        );
    }

    tokio::time::sleep(std::time::Duration::from_millis(15)).await;

    // BlockStart(ToolUse) 无对应前端正文事件，但必须立即发出带 first_token_ms 的 ModelProgress。
    let after_tool_start = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::ToolUse {
                id: "tu-1".into(),
                name: "read".into(),
            },
        },
    });
    assert_eq!(after_tool_start.len(), 1);
    assert!(matches!(
        &after_tool_start[0],
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: Some(ms),
            usage: None,
        } if *ms >= 10
    ));

    // 后续 ToolInputJson 与 TextDelta 不得重复触发首字。
    let after_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::ToolInputJson("{\"path\":\"README.md\"}".into()),
        },
    });
    assert!(after_tool_json.is_empty());
}

#[tokio::test]
async fn live_model_progress_tracker_emits_rewritten_model_and_first_token_before_first_text() {
    // 场景 B：第 1 步跳过 MessageStart，改模后直接收到首个 Text 增量：
    // ModelProgress(model + first_token_ms) 必须严格排在 TextDelta 之前。
    let tracker = LiveModelProgressTracker::new();
    let rewrite = RewriteModelHook("gpt-4o-mini");
    let tracker_hook = tracker.hook();
    let mut req = empty_model_request("router-auto");

    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 1,
        model: Some("router-auto".into()),
    });
    rewrite.before_model(1, &mut req).await.unwrap();
    tracker_hook.before_model(1, &mut req).await.unwrap();

    let after_first_text = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("你好".into()),
        },
    });
    assert_eq!(after_first_text.len(), 2);
    assert!(matches!(
        &after_first_text[0],
        ChatStreamEvent::ModelProgress {
            step_index: 1,
            model: Some(m),
            first_token_ms: Some(_),
            usage: None,
        } if m == "gpt-4o-mini"
    ));
    assert_eq!(
        after_first_text[1],
        ChatStreamEvent::TextDelta {
            step_index: 1,
            block_index: 0,
            delta: "你好".into(),
        }
    );

    // 同一第 1 步后续正文增量不再重复发射 ModelProgress。
    let after_second_text = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("世界".into()),
        },
    });
    assert_eq!(
        after_second_text,
        vec![ChatStreamEvent::TextDelta {
            step_index: 1,
            block_index: 0,
            delta: "世界".into(),
        }]
    );
}

#[tokio::test]
async fn live_model_progress_tracker_handles_tool_json_redacted_thinking_and_message_delta() {
    let tracker = LiveModelProgressTracker::new();
    let rewrite = RewriteModelHook("gpt-4o-mini");
    let tracker_hook = tracker.hook();

    // 场景 C：ToolInputJson("") 不触发首字，非空 ToolInputJson 首次触发；
    // RedactedThinking 作为首块时 ModelProgress 严格先于 RedactedThinking。
    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 2,
        model: Some("claude-sonnet-4-5".into()),
    });
    let empty_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 2,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(String::new()),
        },
    });
    assert!(empty_tool_json.is_empty(), "空 ToolInputJson 不得触发首字");
    let first_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 2,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson("{\"a\":1}".into()),
        },
    });
    assert!(matches!(
        first_tool_json.as_slice(),
        [ChatStreamEvent::ModelProgress {
            step_index: 2,
            model: None,
            first_token_ms: Some(_),
            usage: None,
        }]
    ));

    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 3,
        model: Some("claude-sonnet-4-5".into()),
    });
    let redacted_first = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 3,
        event: ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "opaque_secret".into(),
                    item_id: None,
                },
            },
        },
    });
    assert_eq!(redacted_first.len(), 2);
    assert!(matches!(
        &redacted_first[0],
        ChatStreamEvent::ModelProgress {
            step_index: 3,
            model: None,
            first_token_ms: Some(_),
            usage: None,
        }
    ));
    assert_eq!(
        redacted_first[1],
        ChatStreamEvent::RedactedThinking {
            step_index: 3,
            block_index: 0,
        }
    );

    // 场景 D：LiveModelProgressTracker 处理 MessageDelta：
    // 透传 output_tokens/reasoning_tokens/total_tokens、消费未下发的改模模型名、全空时返回空。
    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 4,
        model: Some("router-auto".into()),
    });
    let mut req = empty_model_request("router-auto");
    rewrite.before_model(4, &mut req).await.unwrap();
    tracker_hook.before_model(4, &mut req).await.unwrap();

    let delta_with_rewrite = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 4,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                output_tokens: Some(64),
                reasoning_tokens: Some(12),
                total_tokens: Some(164),
                ..PartialUsage::default()
            }),
        },
    });
    assert_eq!(
        delta_with_rewrite,
        vec![ChatStreamEvent::ModelProgress {
            step_index: 4,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                output_tokens: Some(64),
                reasoning_tokens: Some(12),
                total_tokens: Some(164),
                ..PartialUsageDto::default()
            }),
        }]
    );
    let empty_delta_after = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 4,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage::default()),
        },
    });
    assert!(empty_delta_after.is_empty());
}

#[test]
fn live_model_progress_first_token_variant_matrix_covers_all_stream_events() {
    let opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "sig".into(),
        item_id: None,
    };
    let matrix: Vec<(&str, ModelStreamEvent, bool)> = vec![
        (
            "message_start",
            ModelStreamEvent::MessageStart {
                response_id: None,
                model: None,
                usage: None,
            },
            false,
        ),
        (
            "block_start_text",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            },
            false,
        ),
        (
            "block_start_thinking",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            },
            false,
        ),
        (
            "block_start_redacted_thinking",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::RedactedThinking {
                    opaque: opaque.clone(),
                },
            },
            true,
        ),
        (
            "block_start_tool_use",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::ToolUse {
                    id: "tu".into(),
                    name: "demo".into(),
                },
            },
            true,
        ),
        (
            "delta_text_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text(String::new()),
            },
            false,
        ),
        (
            "delta_text_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("a".into()),
            },
            true,
        ),
        (
            "delta_thinking_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking(String::new()),
            },
            false,
        ),
        (
            "delta_thinking_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking("t".into()),
            },
            true,
        ),
        (
            "delta_thinking_opaque",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(opaque),
            },
            false,
        ),
        (
            "delta_tool_json_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ToolInputJson(String::new()),
            },
            false,
        ),
        (
            "delta_tool_json_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ToolInputJson("{}".into()),
            },
            true,
        ),
        (
            "block_stop",
            ModelStreamEvent::BlockStop { index: 0 },
            false,
        ),
        (
            "message_delta",
            ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            },
            false,
        ),
        ("message_stop", ModelStreamEvent::MessageStop, false),
    ];

    for (idx, (name, stream_event, expected_ft)) in matrix.into_iter().enumerate() {
        let tracker = LiveModelProgressTracker::new();
        let step_index = u32::try_from(idx).unwrap();
        let _ = tracker.project_event(&AgentEvent::StepStarted {
            session_id: "s-m".into(),
            step_index,
            model: Some("claude-sonnet-4-5".into()),
        });
        let emitted = tracker.project_event(&AgentEvent::ModelStream {
            session_id: "s-m".into(),
            step_index,
            event: stream_event,
        });
        let got_ft = emitted.iter().any(|ev| {
            matches!(
                ev,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        assert_eq!(got_ft, expected_ft, "变体 `{name}` 首字判定不符");
    }
}
