//! T-008 能力清单与原语契约测试：
//! 1. 逐行验证 ADR-0007 三协议对照表涵盖的全部 IR 概念与 serde_json 往返；
//! 2. 验证 `SecretString` 脱敏与显式读取契约；
//! 3. 验证 `CancelSource` / `CancelToken` 并发唤醒、幂等、重入安全与槽位无泄漏；
//! 4. 验证六个 SPI trait 与 `ApprovalHandler` 的对象安全（`Arc<dyn Trait>`）与默认语义。

use std::collections::HashMap;
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::Duration;

use agent_core::{
    AgentEvent, ApprovalDecision, ApprovalHandler, ApprovalMode, ApprovalPrompt, ApprovalRequest,
    BeforeToolCall, BoxFuture, CancelSource, CancelToken, CapturedFileChange, ContentBlock,
    Context as ContextPlugin, ContextInput, CoreError, CredentialStore, FileSnapshotPreState,
    FileSnapshotRecord, Hook, ImageSource, Message, ModelProvider, ModelRequest, ModelResponse,
    ModelStreamEvent, PartialUsage, PathAccessKind, PreparedContext, ProtocolKind,
    ProviderRecoveryAction, ReasoningConfig, ReasoningEffort, ReasoningOpaque, RememberOption,
    RememberPayload, RememberScope, Role, RunOutcome, RunResult, SecretString, SessionRecord,
    ShellKind, StopReason, Storage, StoredMessage, StreamBlockDelta, StreamBlockKind, SystemPrompt,
    TokenUsage, Tool, ToolCallContext, ToolCapability, ToolDefinition, ToolHookDecision,
    ToolImageRef, ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord,
    TraceToolStatus, TurnOutcomeRecord, decode_base64_strict, encode_base64, is_valid_sha256_hex,
    message_contains_inline_base64, tool_output_contains_inline_base64,
    validate_no_inline_base64_messages, validate_no_inline_base64_traces,
    validate_optional_preset_id,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::common::async_driver::{CountingWake, block_on_with_timeout};
use super::common::mocks::{
    MockTool, ProviderStep, RecordingContext, RecordingStorage, ScriptedProvider, StreamAction,
};

fn assert_json_roundtrip<T>(value: &T) -> T
where
    T: Serialize + DeserializeOwned + PartialEq + fmt::Debug,
{
    let raw = serde_json::to_string(value).expect("IR 序列化为 JSON 失败");
    let decoded: T = serde_json::from_str(&raw).expect("IR 从 JSON 反序列化失败");
    assert_eq!(&decoded, value);
    decoded
}

fn sample_full_usage() -> TokenUsage {
    TokenUsage {
        input_tokens: 1500,
        output_tokens: 420,
        cache_read_tokens: Some(800),
        cache_creation_tokens: Some(200),
        reasoning_tokens: Some(180),
        total_tokens: Some(1920),
    }
}

fn sample_multimodal_request() -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: Some(SystemPrompt::from_plain("你是桌面开发助手")),
        messages: vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "检查截图并读取文件".into(),
                    },
                    ContentBlock::Image {
                        source: ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "iVBORw0KGgo=".into(),
                        },
                    },
                    ContentBlock::Image {
                        source: ImageSource::Url {
                            url: "https://example.invalid/screenshot.png".into(),
                        },
                    },
                    ContentBlock::RuntimeContext {
                        text: "<runtime_context>\nDate: 2026-12-15\n</runtime_context>".into(),
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "先用 Anthropic 签名思考".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_anthropic_001".into(),
                            item_id: None,
                        }),
                    },
                    ContentBlock::Thinking {
                        text: "Responses 摘要思考".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_responses_002".into(),
                            item_id: Some("rs_item_002".into()),
                        }),
                    },
                    ContentBlock::Thinking {
                        text: "兼容网关无签名思考".into(),
                        opaque: None,
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "redacted_blob_003".into(),
                            item_id: None,
                        },
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_only_004".into(),
                            item_id: Some("rs_item_004".into()),
                        },
                    },
                    ContentBlock::ToolUse {
                        id: "call_01".into(),
                        name: "read_file".into(),
                        input: json!({ "path": "Cargo.toml", "lines": [1, 20] }),
                    },
                    ContentBlock::ToolUse {
                        id: "call_02".into(),
                        name: "list_cwd".into(),
                        input: json!({}),
                    },
                ],
            },
            Message {
                role: Role::Tool,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "call_01".into(),
                        content: vec![
                            ToolResultContent::Text("[workspace]".into()),
                            ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/jpeg".into(),
                                data: "/9j/4AAQ".into(),
                            }),
                        ],
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call_02".into(),
                        content: vec![ToolResultContent::Text("permission denied".into())],
                        is_error: true,
                    },
                ],
            },
        ],
        tools: vec![
            ToolDefinition {
                name: "read_file".into(),
                description: "读取工作区内文件".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }),
                strict: Some(true),
            },
            ToolDefinition {
                name: "list_cwd".into(),
                description: "列出当前目录".into(),
                input_schema: json!({ "type": "object", "properties": {} }),
                strict: None,
            },
        ],
        max_tokens: Some(4096),
        temperature: Some(0.25),
        stop_sequences: vec!["</tool>".into()],
        reasoning: Some(ReasoningConfig {
            effort: ReasoningEffort::High,
        }),
        cache_policy: agent_core::PromptCachePolicy::enabled_extended(),
    }
}

#[test]
fn ir_roundtrip_covers_model_request_protocols_and_reasoning_efforts() {
    // 顶层 system（有值与 None）、三种 Role、Text、Base64/URL Image、ToolDefinition、ToolUse、
    // 多模态 ToolResult（含 is_error）、三协议 Thinking + ReasoningOpaque（含 item_id）、RedactedThinking
    let request_with_system = sample_multimodal_request();
    let decoded_req = assert_json_roundtrip(&request_with_system);
    // 确认跨协议标记与 item_id 无损保留
    match &decoded_req.messages[1].content[1] {
        ContentBlock::Thinking {
            opaque: Some(opaque),
            ..
        } => {
            assert_eq!(opaque.protocol, ProtocolKind::OpenAiResponses);
            assert_eq!(opaque.item_id.as_deref(), Some("rs_item_002"));
        }
        other => panic!("预期 Responses Thinking 块，实际：{other:?}"),
    }

    let minimal_request = ModelRequest {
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
    assert_json_roundtrip(&minimal_request);

    // 覆盖三协议全部 ProtocolKind 与全部 ReasoningEffort 档位往返
    assert_json_roundtrip(&vec![
        ProtocolKind::AnthropicMessages,
        ProtocolKind::OpenAiChatCompletions,
        ProtocolKind::OpenAiResponses,
    ]);
    assert_json_roundtrip(&ReasoningOpaque {
        protocol: ProtocolKind::OpenAiChatCompletions,
        payload: "compat_payload".into(),
        item_id: None,
    });
    assert_json_roundtrip(&vec![
        ReasoningEffort::Off,
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::XHigh,
        ReasoningEffort::Max,
    ]);
    for (effort, wire) in [
        (ReasoningEffort::Off, "none"),
        (ReasoningEffort::Minimal, "minimal"),
        (ReasoningEffort::Low, "low"),
        (ReasoningEffort::Medium, "medium"),
        (ReasoningEffort::High, "high"),
        (ReasoningEffort::XHigh, "xhigh"),
        (ReasoningEffort::Max, "max"),
    ] {
        assert_eq!(serde_json::to_value(effort).unwrap(), json!(wire));
        assert_eq!(
            serde_json::from_value::<ReasoningEffort>(json!(wire)).unwrap(),
            effort
        );
    }
    assert_eq!(
        agent_core::UNIVERSAL_REASONING_EFFORTS,
        &[
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ]
    );
    for protocol in [
        ProtocolKind::AnthropicMessages,
        ProtocolKind::OpenAiChatCompletions,
        ProtocolKind::OpenAiResponses,
    ] {
        let supported = protocol.supported_reasoning_efforts();
        for effort in agent_core::UNIVERSAL_REASONING_EFFORTS {
            assert!(
                supported.contains(effort),
                "全局通用档位 `{effort:?}` 必须受协议 `{protocol:?}` 支持"
            );
        }
    }
    assert_eq!(
        ProtocolKind::AnthropicMessages.supported_reasoning_efforts(),
        &[
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ]
    );
    assert_eq!(
        ProtocolKind::OpenAiChatCompletions.supported_reasoning_efforts(),
        &[
            ReasoningEffort::Off,
            ReasoningEffort::Minimal,
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ]
    );
    assert_eq!(
        ProtocolKind::OpenAiResponses.supported_reasoning_efforts(),
        &[
            ReasoningEffort::Off,
            ReasoningEffort::Minimal,
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ]
    );
    assert_eq!(
        agent_core::TurnRequest::new("s1", "claude-sonnet-4-5", vec![]).max_steps,
        None
    );
}

#[test]
fn ir_roundtrip_covers_stop_reasons_usage_and_protocol_stream_events() {
    // 全部 8 种 StopReason
    let all_stop_reasons = vec![
        StopReason::EndTurn,
        StopReason::ToolUse,
        StopReason::MaxTokens,
        StopReason::StopSequence,
        StopReason::ContentFilter,
        StopReason::PauseTurn,
        StopReason::ContextWindowExceeded,
        StopReason::Other("vendor_custom_stop".into()),
    ];
    assert_json_roundtrip(&all_stop_reasons);

    // TokenUsage（完整 6 字段）与 PartialUsage（流式增量分片样例）
    let full_usage = sample_full_usage();
    assert_json_roundtrip(&full_usage);

    // Anthropic 流式合规序列：message_start 含归一化输入/缓存与初始 output_tokens，
    // message_delta 仅含 output_tokens（未重发字段保持 None，绝不落成 Some(0)）。
    let anthropic_stream = vec![
        ModelStreamEvent::MessageStart {
            response_id: Some("msg_01".into()),
            model: Some("claude-sonnet-4-5".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(1500),
                output_tokens: Some(1),
                cache_read_tokens: Some(800),
                cache_creation_tokens: Some(200),
                reasoning_tokens: None,
                total_tokens: None,
            }),
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Thinking,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Thinking("逐步分析".into()),
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                protocol: ProtocolKind::AnthropicMessages,
                payload: "sig_stream_01".into(),
                item_id: None,
            }),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::BlockStart {
            index: 1,
            kind: StreamBlockKind::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "redacted_stream_01".into(),
                    item_id: None,
                },
            },
        },
        ModelStreamEvent::BlockStop { index: 1 },
        ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::Text("已完成检查".into()),
        },
        ModelStreamEvent::BlockStop { index: 2 },
        ModelStreamEvent::BlockStart {
            index: 3,
            kind: StreamBlockKind::ToolUse {
                id: "toolu_01".into(),
                name: "read_file".into(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 3,
            delta: StreamBlockDelta::ToolInputJson("{\"path\":\"README.md\"}".into()),
        },
        ModelStreamEvent::BlockStop { index: 3 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: Some(PartialUsage {
                output_tokens: Some(42),
                ..PartialUsage::default()
            }),
        },
        ModelStreamEvent::MessageStop,
    ];
    let decoded_anthropic_stream = assert_json_roundtrip(&anthropic_stream);
    match &decoded_anthropic_stream[13] {
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: Some(u),
        } => {
            assert_eq!(u.input_tokens, None);
            assert_eq!(u.cache_read_tokens, None);
            assert_eq!(u.cache_creation_tokens, None);
            assert_eq!(u.output_tokens, Some(42));
        }
        other => panic!("预期仅含 output_tokens 的 MessageDelta，实际：{other:?}"),
    }

    // OpenAI Chat Completions include_usage 末两块拆分 stop_reason 与 usage
    let openai_tail_events = vec![
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        },
        ModelStreamEvent::MessageDelta {
            stop_reason: None,
            usage: Some(PartialUsage {
                input_tokens: Some(120),
                output_tokens: Some(30),
                cache_read_tokens: Some(64),
                cache_creation_tokens: None,
                reasoning_tokens: Some(12),
                total_tokens: Some(150),
            }),
        },
        ModelStreamEvent::MessageStop,
    ];
    assert_json_roundtrip(&openai_tail_events);

    let response = ModelResponse {
        id: Some("msg_01".into()),
        model: Some("claude-sonnet-4-5".into()),
        content: vec![ContentBlock::Text {
            text: "已完成检查".into(),
        }],
        stop_reason: StopReason::EndTurn,
        usage: full_usage,
    };
    assert_json_roundtrip(&response);
}

#[test]
fn ir_roundtrip_covers_agent_events_and_none_field_omission() {
    let full_usage = sample_full_usage();
    let response = ModelResponse {
        id: Some("msg_01".into()),
        model: Some("claude-sonnet-4-5".into()),
        content: vec![ContentBlock::Text {
            text: "已完成检查".into(),
        }],
        stop_reason: StopReason::EndTurn,
        usage: full_usage,
    };
    let approval_req = ApprovalRequest {
        session_id: "sess_1".into(),
        step_index: 0,
        prompt: ApprovalPrompt {
            tool_use_id: "toolu_01".into(),
            tool_name: "run_cmd".into(),
            reason: "执行外部命令需要确认".into(),
            remember_options: vec![RememberOption {
                option_id: "cmd_prefix:git_status".into(),
                label: "总是允许 git status".into(),
                payload: RememberPayload::CommandPrefix {
                    shell: ShellKind::Pwsh,
                    prefix: vec!["git".into(), "status".into()],
                },
            }],
        },
        arguments: json!({ "cmd": "git status" }),
    };
    let tool_output = ToolOutput {
        content: vec![ToolResultContent::Text("On branch main".into())],
        is_error: false,
        display_text: Some("\x1b[32mOn branch main\x1b[0m".into()),
    };
    let events = vec![
        AgentEvent::RunStarted {
            session_id: "sess_1".into(),
        },
        AgentEvent::UserMessagePersisted {
            session_id: "sess_1".into(),
            message_id: "sess_1:msg:0".into(),
            turn_seq: 0,
            created_at_ms: 1_733_200_000_000,
        },
        AgentEvent::StepStarted {
            session_id: "sess_1".into(),
            step_index: 0,
            model: Some("claude-sonnet-4-5".into()),
        },
        AgentEvent::ModelStream {
            session_id: "sess_1".into(),
            step_index: 0,
            event: ModelStreamEvent::MessageStop,
        },
        AgentEvent::ModelCompleted {
            session_id: "sess_1".into(),
            step_index: 0,
            response: response.clone(),
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: Some(120),
            model_duration_ms: 280,
            cost_micro_usd: Some(420),
        },
        AgentEvent::ToolCallStarted {
            session_id: "sess_1".into(),
            step_index: 0,
            tool_use_id: "toolu_01".into(),
            tool_name: "run_cmd".into(),
            arguments: json!({ "cmd": "git status" }),
        },
        AgentEvent::ApprovalRequested {
            request: approval_req,
        },
        AgentEvent::ApprovalResolved {
            session_id: "sess_1".into(),
            step_index: 0,
            tool_use_id: "toolu_01".into(),
            approved: true,
            reason: None,
        },
        AgentEvent::ApprovalResolved {
            session_id: "sess_1".into(),
            step_index: 0,
            tool_use_id: "toolu_02".into(),
            approved: false,
            reason: Some("用户拒绝执行外部命令".into()),
        },
        AgentEvent::ToolCallFinished {
            session_id: "sess_1".into(),
            step_index: 0,
            tool_use_id: "toolu_01".into(),
            tool_name: "run_cmd".into(),
            output: tool_output,
            duration_ms: 42,
        },
        AgentEvent::StepFinished {
            session_id: "sess_1".into(),
            step_index: 0,
            duration_ms: 350,
            first_token_ms: Some(120),
            model_duration_ms: Some(280),
            usage: full_usage,
            stop_reason: Some(StopReason::ToolUse),
            model: Some("claude-sonnet-4-5".into()),
            cost_micro_usd: Some(420),
        },
        AgentEvent::RunFinished {
            session_id: "sess_1".into(),
            outcome: RunOutcome::Completed,
            usage: full_usage,
            finished_at_ms: 1_733_200_001_234,
        },
    ];
    assert_json_roundtrip(&events);

    // 新增计时与模型字段为 None 时须省略序列化，不输出 null。
    let none_step_started = serde_json::to_value(AgentEvent::StepStarted {
        session_id: "sess_1".into(),
        step_index: 0,
        model: None,
    })
    .unwrap();
    assert!(none_step_started.get("model").is_none());
    let none_model_completed = serde_json::to_value(AgentEvent::ModelCompleted {
        session_id: "sess_1".into(),
        step_index: 0,
        response,
        model: None,
        first_token_ms: None,
        model_duration_ms: 50,
        cost_micro_usd: None,
    })
    .unwrap();
    assert!(none_model_completed.get("model").is_none());
    assert!(none_model_completed.get("first_token_ms").is_none());
    assert!(none_model_completed.get("cost_micro_usd").is_none());
    let none_step_finished = serde_json::to_value(AgentEvent::StepFinished {
        session_id: "sess_1".into(),
        step_index: 0,
        duration_ms: 50,
        first_token_ms: None,
        model_duration_ms: None,
        usage: full_usage,
        stop_reason: None,
        model: None,
        cost_micro_usd: None,
    })
    .unwrap();
    assert!(none_step_finished.get("first_token_ms").is_none());
    assert!(none_step_finished.get("model_duration_ms").is_none());
    assert!(none_step_finished.get("cost_micro_usd").is_none());
}

#[test]
fn ir_roundtrip_covers_file_snapshots_outcomes_and_storage_records() {
    let full_usage = sample_full_usage();
    let snapshots = vec![
        CapturedFileChange {
            workspace_root: "/repo".into(),
            canonical_path: "/repo/a.txt".into(),
            relative_path: Some("a.txt".into()),
            inside_workspace: true,
            path_key: "/repo/a.txt".into(),
            pre_state: FileSnapshotPreState::Absent,
            created_parents: vec!["/repo/sub".into()],
        },
        CapturedFileChange {
            workspace_root: "/repo".into(),
            canonical_path: "/repo/b.bin".into(),
            relative_path: Some("b.bin".into()),
            inside_workspace: true,
            path_key: "/repo/b.bin".into(),
            pre_state: FileSnapshotPreState::Bytes(vec![0, 255, b'a']),
            created_parents: Vec::new(),
        },
        CapturedFileChange {
            workspace_root: "/repo".into(),
            canonical_path: "/outside/big.dat".into(),
            relative_path: None,
            inside_workspace: false,
            path_key: "/outside/big.dat".into(),
            pre_state: FileSnapshotPreState::Oversized {
                byte_len: 3 * 1024 * 1024,
            },
            created_parents: Vec::new(),
        },
    ];
    assert_json_roundtrip(&snapshots);

    let snapshot_record = FileSnapshotRecord {
        id: "snap-1".into(),
        session_id: "sess_1".into(),
        turn_seq: 0,
        run_id: "run-1".into(),
        workspace_root: "/repo".into(),
        canonical_path: "/repo/b.bin".into(),
        relative_path: Some("b.bin".into()),
        inside_workspace: true,
        path_key: "/repo/b.bin".into(),
        pre_state: FileSnapshotPreState::Bytes(vec![1, 2, 3]),
        created_parents: Vec::new(),
        created_at_ms: 1_733_200_000_500,
    };
    assert_json_roundtrip(&snapshot_record);

    let outcomes = vec![
        RunOutcome::Completed,
        RunOutcome::Cancelled,
        RunOutcome::MaxStepsExceeded,
        RunOutcome::Failed {
            error: "upstream 503".into(),
        },
    ];
    assert_json_roundtrip(&outcomes);

    let run_result = RunResult {
        session_id: "sess_1".into(),
        outcome: RunOutcome::Completed,
        messages: vec![Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "ok".into() }],
        }],
        steps_completed: 2,
        usage: full_usage,
    };
    assert_json_roundtrip(&run_result);

    let session = SessionRecord {
        id: "sess_1".into(),
        title: "重构内核".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: Some("/tmp/workspace".into()),
        approval_mode: ApprovalMode::FullAuto,
        preset_id: Some("code-assistant".into()),
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_005_000,
    };
    assert_json_roundtrip(&session);
    // workspace_root 与 preset_id 为 None 时序列化必须省略该字段，反序列化缺省回落 None。
    let session_no_ws = SessionRecord {
        id: "sess_2".into(),
        title: "纯对话".into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_000,
    };
    let no_ws_val = serde_json::to_value(&session_no_ws).unwrap();
    assert!(no_ws_val.get("workspace_root").is_none());
    assert!(no_ws_val.get("preset_id").is_none());
    assert_json_roundtrip(&session_no_ws);

    let stored = StoredMessage {
        id: "m_1".into(),
        session_id: "sess_1".into(),
        seq: 1,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "hello".into(),
            }],
        },
        created_at_ms: 1_700_000_000_100,
    };
    assert_json_roundtrip(&stored);
}

#[test]
fn ir_roundtrip_covers_trace_entries_strict_schema_and_approval_decisions() {
    let full_usage = sample_full_usage();
    let tool_output = ToolOutput {
        content: vec![ToolResultContent::Text("On branch main".into())],
        is_error: false,
        display_text: Some("\x1b[32mOn branch main\x1b[0m".into()),
    };
    let trace = TraceEntry {
        id: "run_1:step:0".into(),
        session_id: "sess_1".into(),
        run_id: "run_1".into(),
        turn_seq: 4,
        step_index: 0,
        status: TraceStepStatus::Failed,
        error: Some("工具宿主错误".into()),
        request_model: Some("claude-sonnet-4-5".into()),
        model: Some("claude-sonnet-4-5-20250929".into()),
        duration_ms: 350,
        first_token_ms: Some(120),
        model_duration_ms: Some(280),
        stop_reason: Some(StopReason::ToolUse),
        usage: full_usage,
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "toolu_01".into(),
            tool_name: "run_cmd".into(),
            arguments: json!({ "cmd": "git status" }),
            output: tool_output,
            duration_ms: 45,
            status: TraceToolStatus::Error,
        }],
        context_through_seq: Some(5),
        context_hard_truncated: false,
        context_compaction_id: Some("cmp_1".into()),
        context_fingerprint: Some("0123456789abcdef0123456789abcdef".into()),
        cost_micro_usd: Some(420),
        attempts: Vec::new(),
        created_at_ms: 1_700_000_000_500,
    };
    assert_json_roundtrip(&trace);
    let trace_json = serde_json::to_value(&trace).unwrap();
    assert_eq!(trace_json["status"], json!("failed"));
    assert_eq!(trace_json["turn_seq"], json!(4));
    assert_eq!(trace_json["run_id"], json!("run_1"));
    assert_eq!(trace_json["first_token_ms"], json!(120));
    assert_eq!(trace_json["model_duration_ms"], json!(280));
    assert_eq!(trace_json["tool_calls"][0]["status"], json!("error"));

    // 工具状态 snake_case 稳定取值；缺 status 的工具记录直接拒绝，发布前不做缺省兜底。
    for (status, text) in [
        (TraceToolStatus::Completed, "completed"),
        (TraceToolStatus::Error, "error"),
        (TraceToolStatus::Cancelled, "cancelled"),
    ] {
        assert_eq!(serde_json::to_value(status).unwrap(), json!(text));
        assert_eq!(
            serde_json::from_value::<TraceToolStatus>(json!(text)).unwrap(),
            status
        );
    }
    let mut missing_status = trace_json["tool_calls"][0].clone();
    missing_status
        .as_object_mut()
        .expect("工具记录是 JSON 对象")
        .remove("status");
    assert!(serde_json::from_value::<TraceToolRecord>(missing_status).is_err());

    // 必填字段 run_id / turn_seq / status 缺失时直接拒绝反序列化（发布前不做旧版缺省兜底）。
    for missing_field in ["run_id", "turn_seq", "status"] {
        let mut incomplete = trace_json.clone();
        incomplete
            .as_object_mut()
            .expect("Trace JSON 应为对象")
            .remove(missing_field);
        assert!(
            serde_json::from_value::<TraceEntry>(incomplete).is_err(),
            "缺少必填字段 `{missing_field}` 的 TraceEntry JSON 必须被拒绝"
        );
    }

    // 显式提供必填字段、省略全部可选字段时正常反序列化且序列化跳过 None 可选字段。
    let minimal: TraceEntry = serde_json::from_value(json!({
        "id": "run_min:step:2",
        "session_id": "sess_1",
        "run_id": "run_min",
        "turn_seq": 0,
        "step_index": 2,
        "status": "completed",
        "duration_ms": 10,
        "usage": { "input_tokens": 1, "output_tokens": 2 },
        "created_at_ms": 5
    }))
    .unwrap();
    assert_eq!(minimal.status, TraceStepStatus::Completed);
    assert_eq!(minimal.turn_seq, 0);
    assert_eq!(minimal.run_id, "run_min");
    assert_eq!(minimal.error, None);
    assert_eq!(minimal.first_token_ms, None);
    assert_eq!(minimal.model_duration_ms, None);
    let minimal_json = serde_json::to_value(&minimal).unwrap();
    assert!(minimal_json.get("first_token_ms").is_none());
    assert!(minimal_json.get("model_duration_ms").is_none());
    assert_eq!(
        serde_json::to_value(TraceStepStatus::Cancelled).unwrap(),
        json!("cancelled")
    );
    for status in [
        TraceStepStatus::Completed,
        TraceStepStatus::Cancelled,
        TraceStepStatus::Failed,
    ] {
        assert_eq!(TraceStepStatus::parse(status.as_str()), Some(status));
    }
    assert_eq!(TraceStepStatus::parse("running"), None);

    assert_json_roundtrip(&vec![
        ApprovalDecision::Approve,
        ApprovalDecision::Deny { reason: None },
        ApprovalDecision::Deny {
            reason: Some("用户拒绝".into()),
        },
    ]);
    assert_json_roundtrip(&vec![
        ToolHookDecision::Allow,
        ToolHookDecision::RequireApproval(ApprovalPrompt {
            tool_use_id: "tu_1".into(),
            tool_name: "read".into(),
            reason: "越界路径".into(),
            remember_options: vec![RememberOption {
                option_id: "ext_dir:read:/tmp".into(),
                label: "允许读取 /tmp".into(),
                payload: RememberPayload::ExternalDirectory {
                    canonical_dir: std::path::PathBuf::from("/tmp"),
                    access: PathAccessKind::Read,
                },
            }],
        }),
        ToolHookDecision::Deny {
            reason: "黑名单命令".into(),
        },
    ]);
    assert_json_roundtrip(&vec![
        ApprovalMode::ReadOnly,
        ApprovalMode::AutoEdit,
        ApprovalMode::FullAuto,
    ]);
    assert_json_roundtrip(&vec![RememberScope::Session, RememberScope::Workspace]);
    assert_json_roundtrip(&vec![
        RememberPayload::CommandPrefix {
            shell: ShellKind::GitBash,
            prefix: vec!["cargo".into(), "test".into()],
        },
        RememberPayload::ExternalDirectory {
            canonical_dir: std::path::PathBuf::from("/var/tmp/work"),
            access: PathAccessKind::Write,
        },
        RememberPayload::Tool {
            tool_name: "custom_tool".into(),
        },
    ]);
}

#[test]
fn secret_string_redacts_debug_and_display_and_exposes_explicitly() {
    let raw = "sk-ant-api03-very-sensitive-token-987654";
    let secret = SecretString::new(raw);
    let debug_text = format!("{secret:?}");
    let display_text = format!("{secret}");
    assert_eq!(debug_text, "[REDACTED]");
    assert_eq!(display_text, "[REDACTED]");
    assert!(!debug_text.contains("sk-ant"));
    assert!(!display_text.contains("987654"));
    assert_eq!(secret.expose(), raw);

    let from_ref = SecretString::from(raw);
    assert_eq!(from_ref, secret);
    let from_json: SecretString = serde_json::from_str(&format!("\"{raw}\"")).unwrap();
    assert_eq!(format!("{from_json:?}"), "[REDACTED]");
    assert_eq!(from_json.expose(), raw);

    let cloned = secret.clone();
    assert_eq!(cloned.expose(), raw);
    drop(cloned);
    drop(secret);
}

#[test]
fn cancel_token_wakes_multiple_waiters_and_resolves_immediately_after_cancel() {
    let source = CancelSource::new();
    let token = source.token();
    assert!(!source.is_cancelled());
    assert!(!token.is_cancelled());

    let w1 = CountingWake::new();
    let w2 = CountingWake::new();
    let w3 = CountingWake::new();
    let mut f1 = token.cancelled();
    let mut f2 = token.cancelled();
    let mut f3 = token.cancelled();

    for (fut, wake) in [(&mut f1, &w1), (&mut f2, &w2), (&mut f3, &w3)] {
        let waker = Waker::from(Arc::clone(wake));
        let mut cx = TaskContext::from_waker(&waker);
        assert_eq!(Pin::new(fut).poll(&mut cx), Poll::Pending);
        assert_eq!(wake.count(), 0);
    }
    assert_eq!(token.waiter_slots(), 3);

    source.cancel();
    assert!(source.is_cancelled());
    assert!(token.is_cancelled());
    assert_eq!(w1.count(), 1);
    assert_eq!(w2.count(), 1);
    assert_eq!(w3.count(), 1);
    assert_eq!(token.waiter_slots(), 0);

    // 重复 cancel 保持幂等，不重复唤醒
    source.cancel();
    assert_eq!(w1.count(), 1);
    assert_eq!(w2.count(), 1);
    assert_eq!(w3.count(), 1);

    for (fut, wake) in [(&mut f1, &w1), (&mut f2, &w2), (&mut f3, &w3)] {
        let waker = Waker::from(Arc::clone(wake));
        let mut cx = TaskContext::from_waker(&waker);
        assert_eq!(Pin::new(fut).poll(&mut cx), Poll::Ready(()));
    }

    // 取消后新建的等待 future 立即就绪且不分配等待槽位
    let late_wake = CountingWake::new();
    let late_waker = Waker::from(Arc::clone(&late_wake));
    let mut late_cx = TaskContext::from_waker(&late_waker);
    let mut late_fut = token.cancelled();
    assert_eq!(Pin::new(&mut late_fut).poll(&mut late_cx), Poll::Ready(()));
    assert_eq!(token.waiter_slots(), 0);
}

#[test]
fn cancel_token_drop_reclaims_waiter_slot_without_linear_growth() {
    let source = CancelSource::new();
    let token = source.token();
    let wake = CountingWake::new();
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);

    for _ in 0..10_000 {
        let mut fut = token.cancelled();
        assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending);
        drop(fut);
    }
    assert!(!token.is_cancelled());
    assert!(
        token.waiter_slots() <= 1,
        "高频创建并 drop CancelFuture 发生槽位泄漏，当前槽位数：{}",
        token.waiter_slots()
    );

    // 同一 future 使用新 Waker 再次 poll 时覆盖原槽位而不新增槽位
    let old_wake = CountingWake::new();
    let new_wake = CountingWake::new();
    let old_waker = Waker::from(Arc::clone(&old_wake));
    let new_waker = Waker::from(Arc::clone(&new_wake));
    let mut old_cx = TaskContext::from_waker(&old_waker);
    let mut new_cx = TaskContext::from_waker(&new_waker);

    let mut fut = token.cancelled();
    assert_eq!(Pin::new(&mut fut).poll(&mut old_cx), Poll::Pending);
    assert_eq!(Pin::new(&mut fut).poll(&mut new_cx), Poll::Pending);
    assert!(token.waiter_slots() <= 1);

    source.cancel();
    assert_eq!(old_wake.count(), 0);
    assert_eq!(new_wake.count(), 1);

    // 并发挂起两个 future 后仅 drop 其中一个，再触发 cancel 时被丢弃的 Waker 不得被唤醒
    let source2 = CancelSource::new();
    let token2 = source2.token();
    let dropped_wake = CountingWake::new();
    let active_wake = CountingWake::new();
    let dropped_waker = Waker::from(Arc::clone(&dropped_wake));
    let active_waker = Waker::from(Arc::clone(&active_wake));
    let mut dropped_cx = TaskContext::from_waker(&dropped_waker);
    let mut active_cx = TaskContext::from_waker(&active_waker);

    let mut dropped_fut = token2.cancelled();
    let mut active_fut = token2.cancelled();
    assert_eq!(
        Pin::new(&mut dropped_fut).poll(&mut dropped_cx),
        Poll::Pending
    );
    assert_eq!(
        Pin::new(&mut active_fut).poll(&mut active_cx),
        Poll::Pending
    );
    drop(dropped_fut);

    source2.cancel();
    assert_eq!(dropped_wake.count(), 0);
    assert_eq!(active_wake.count(), 1);
    assert_eq!(
        Pin::new(&mut active_fut).poll(&mut active_cx),
        Poll::Ready(())
    );
}

#[test]
fn cancel_token_wakes_outside_lock_to_prevent_reentrant_deadlock() {
    struct ReentrantWake {
        token: CancelToken,
        observed_slots: AtomicUsize,
    }
    impl Wake for ReentrantWake {
        fn wake(self: Arc<Self>) {
            // 如果 cancel() 持锁调用 waker.wake()，此处获取 waiters 锁会立即死锁。
            self.observed_slots
                .store(self.token.waiter_slots(), Ordering::SeqCst);
        }
    }

    let source = CancelSource::new();
    let token = source.token();
    let reentrant = Arc::new(ReentrantWake {
        token: token.clone(),
        observed_slots: AtomicUsize::new(usize::MAX),
    });
    let waker = Waker::from(Arc::clone(&reentrant));
    let mut cx = TaskContext::from_waker(&waker);
    let mut fut = token.cancelled();
    assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending);

    source.cancel();
    assert_eq!(reentrant.observed_slots.load(Ordering::SeqCst), 0);
}

#[test]
fn cancel_token_concurrent_poll_and_cancel_never_loses_wakeup_or_deadlocks() {
    const ROUNDS: usize = 200;
    const WAITERS: usize = 4;

    for _ in 0..ROUNDS {
        let source = CancelSource::new();
        let barrier = Arc::new(Barrier::new(WAITERS + 1));

        thread::scope(|scope| {
            for _ in 0..WAITERS {
                let token = source.token();
                let b = Arc::clone(&barrier);
                scope.spawn(move || {
                    b.wait();
                    block_on_with_timeout(token.cancelled(), Duration::from_secs(2));
                    assert!(token.is_cancelled());
                });
            }
            let b = Arc::clone(&barrier);
            scope.spawn(move || {
                b.wait();
                source.cancel();
            });
        });
    }
}

// --- SPI 对象安全与默认契约测试桩 ---

/// 不覆盖任何方法，用于验证 `Hook` 四个默认 no-op 实现。
struct NoopHook;

impl Hook for NoopHook {}

struct AutoApprove;

impl ApprovalHandler for AutoApprove {
    fn request_approval(
        &self,
        _req: ApprovalRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                Err(CoreError::Cancelled)
            } else {
                Ok(ApprovalDecision::Approve)
            }
        })
    }
}

#[derive(Default)]
struct MemoryCredentialStore {
    secrets: Mutex<HashMap<String, SecretString>>,
    fail_key: Option<String>,
}

impl CredentialStore for MemoryCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            if self.fail_key.as_deref() == Some(key) {
                return Err(CoreError::Credential {
                    message: "keychain locked".into(),
                });
            }
            Ok(self.secrets.lock().expect("test lock").get(key).cloned())
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.secrets
                .lock()
                .expect("test lock")
                .insert(key.to_owned(), secret);
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.secrets.lock().expect("test lock").remove(key);
            Ok(())
        })
    }
}

/// 模拟未来运行时宿主组合全部 `Arc<dyn Trait>`，手写 `Debug` 而不强迫插件实现 `Debug`。
struct PluginBundle {
    provider: Arc<dyn ModelProvider>,
    tools: Vec<Arc<dyn Tool>>,
    storage: Arc<dyn Storage>,
    context: Arc<dyn ContextPlugin>,
    hooks: Vec<Arc<dyn Hook>>,
    approval: Option<Arc<dyn ApprovalHandler>>,
    credentials: Arc<dyn CredentialStore>,
}

impl fmt::Debug for PluginBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginBundle")
            .field("provider_id", &self.provider.id())
            .field("tool_count", &self.tools.len())
            .field("hook_count", &self.hooks.len())
            .field("has_approval", &self.approval.is_some())
            .finish()
    }
}

fn assert_error_traits<E: std::error::Error + Send + Sync + 'static>() {}

fn make_plugin_bundle() -> PluginBundle {
    PluginBundle {
        provider: ScriptedProvider::with_id(
            "mock-provider",
            vec![ProviderStep::Stream(vec![StreamAction::Emit(Ok(
                ModelStreamEvent::MessageStop,
            ))])],
            true,
        ),
        tools: vec![MockTool::echo_cancellable("echo")],
        storage: RecordingStorage::new(),
        context: RecordingContext::new(None, None),
        hooks: vec![Arc::new(NoopHook)],
        approval: Some(Arc::new(AutoApprove)),
        credentials: Arc::new(MemoryCredentialStore {
            secrets: Mutex::new(HashMap::new()),
            fail_key: Some("broken_key".into()),
        }),
    }
}

#[test]
fn spi_provider_context_hook_tool_and_approval_traits_are_dyn_compatible() {
    assert_error_traits::<CoreError>();

    let bundle = make_plugin_bundle();
    assert!(format!("{bundle:?}").contains("mock-provider"));
    assert_eq!(bundle.provider.id(), "mock-provider");
    assert_eq!(bundle.provider.protocol(), ProtocolKind::AnthropicMessages);

    let source = CancelSource::new();
    let token = source.token();

    // Context + Hook 默认 no-op + ModelProvider + Tool + ApprovalHandler 动态分发
    let mut request = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: Some(SystemPrompt::from_plain("sys")),
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "ping".into(),
            }],
        }],
        tools: vec![bundle.tools[0].definition()],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    let context_input = ContextInput {
        session_id: "s1".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: request.model.clone(),
        system: request.system.clone(),
        history: request
            .messages
            .iter()
            .enumerate()
            .map(|(idx, message)| StoredMessage {
                id: format!("s1:msg:{idx}"),
                session_id: "s1".into(),
                seq: idx as u64,
                message: message.clone(),
                created_at_ms: 1,
            })
            .collect(),
        tools: request.tools.clone(),
        latest_compaction: None,
        last_usage: None,
        max_context_tokens: Some(8192),
        window_tokens_known: Some(true),
        max_output_tokens: Some(4096),
        auto_compact_enabled: None,
        auto_compact_threshold_percent: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: std::collections::BTreeMap::new(),
    };
    assert_json_roundtrip(&context_input);
    let prepared = block_on_with_timeout(
        bundle.context.prepare(context_input),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(prepared.messages.len(), 1);

    block_on_with_timeout(
        bundle.hooks[0].before_model(0, &mut request),
        Duration::from_secs(1),
    )
    .unwrap();

    let mut stream = block_on_with_timeout(
        bundle.provider.stream(request, token.clone()),
        Duration::from_secs(1),
    )
    .unwrap();
    let wake = CountingWake::new();
    let waker = Waker::from(wake);
    let mut cx = TaskContext::from_waker(&waker);
    assert_eq!(
        stream.as_mut().poll_next(&mut cx),
        Poll::Ready(Some(Ok(ModelStreamEvent::MessageStop)))
    );

    let call = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu_1".into(),
        tool_name: "echo".into(),
        arguments: json!({ "k": "v" }),
    };
    let before_call = BeforeToolCall {
        session_id: &call.session_id,
        step_index: call.step_index,
        tool_use_id: &call.tool_use_id,
        tool_name: &call.tool_name,
        capability: ToolCapability::ExternalAction,
        paths: Vec::new(),
        command: None,
        arguments: &call.arguments,
    };
    let hook_decision = block_on_with_timeout(
        bundle.hooks[0].before_tool(&before_call),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(hook_decision, ToolHookDecision::Allow);

    let approval = block_on_with_timeout(
        bundle.approval.as_ref().unwrap().request_approval(
            ApprovalRequest {
                session_id: "s1".into(),
                step_index: 0,
                prompt: ApprovalPrompt {
                    tool_use_id: "tu_1".into(),
                    tool_name: "echo".into(),
                    reason: "confirm".into(),
                    remember_options: Vec::new(),
                },
                arguments: call.arguments.clone(),
            },
            token.clone(),
        ),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(approval, ApprovalDecision::Approve);

    let mut output = block_on_with_timeout(
        bundle.tools[0].execute(call.clone(), token, agent_core::ToolProgress::noop()),
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(!output.is_error);
    let delta_json = serde_json::to_string(&agent_core::ToolOutputDelta {
        channel: agent_core::ToolOutputChannel::Stderr,
        text: "warn\n".into(),
    })
    .unwrap();
    assert_eq!(delta_json, r#"{"channel":"stderr","text":"warn\n"}"#);
    let roundtrip: agent_core::ToolOutputDelta = serde_json::from_str(&delta_json).unwrap();
    assert_eq!(roundtrip.channel, agent_core::ToolOutputChannel::Stderr);
    assert!(format!("{:?}", agent_core::ToolProgress::noop()).contains("noop"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let cb_progress = agent_core::ToolProgress::from_fn(move |d| {
        seen_cb.lock().unwrap().push(d);
    });
    assert!(format!("{cb_progress:?}").contains("callback"));
    cb_progress.emit(roundtrip.clone());
    assert_eq!(*seen.lock().unwrap(), vec![roundtrip]);
    block_on_with_timeout(
        bundle.hooks[0].after_tool(&call, &mut output),
        Duration::from_secs(1),
    )
    .unwrap();
    block_on_with_timeout(
        bundle.hooks[0].on_event(&AgentEvent::RunStarted {
            session_id: "s1".into(),
        }),
        Duration::from_secs(1),
    );
}

#[test]
fn spi_storage_dyn_contract_covers_crud_rename_and_workspace_updates() {
    let bundle = make_plugin_bundle();
    let rec = SessionRecord {
        id: "s1".into(),
        title: "t".into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    block_on_with_timeout(
        bundle.storage.create_session(rec.clone()),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        block_on_with_timeout(bundle.storage.get_session("s1"), Duration::from_secs(1)).unwrap(),
        Some(rec)
    );
    assert_eq!(
        block_on_with_timeout(bundle.storage.list_sessions(), Duration::from_secs(1))
            .unwrap()
            .len(),
        1
    );
    let stored = StoredMessage {
        id: "m1".into(),
        session_id: "s1".into(),
        seq: 0,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        },
        created_at_ms: 3,
    };
    block_on_with_timeout(
        bundle.storage.append_messages("s1", &[stored]),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        block_on_with_timeout(bundle.storage.load_messages("s1"), Duration::from_secs(1))
            .unwrap()
            .len(),
        1
    );
    let trace = TraceEntry {
        id: "r1:step:0".into(),
        session_id: "s1".into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: None,
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: vec![],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 4,
    };
    block_on_with_timeout(
        bundle.storage.append_traces("s1", &[trace]),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        block_on_with_timeout(bundle.storage.load_traces("s1"), Duration::from_secs(1))
            .unwrap()
            .len(),
        1
    );
    let renamed = block_on_with_timeout(
        bundle.storage.rename_session("s1", "新标题"),
        Duration::from_secs(1),
    )
    .unwrap()
    .expect("s1 重命名应返回更新记录");
    assert_eq!(renamed.title, "新标题");
    assert_eq!(renamed.updated_at_ms, 2, "重命名不得修改 updated_at_ms");
    assert_eq!(
        block_on_with_timeout(
            bundle.storage.rename_session("missing", "新标题"),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    let with_ws = block_on_with_timeout(
        bundle
            .storage
            .update_session_workspace("s1", Some("/work/repo")),
        Duration::from_secs(1),
    )
    .unwrap()
    .expect("s1 更新工作区应返回更新记录");
    assert_eq!(with_ws.workspace_root.as_deref(), Some("/work/repo"));
    assert_eq!(with_ws.updated_at_ms, 2, "更新工作区不得修改 updated_at_ms");
    let cleared_ws = block_on_with_timeout(
        bundle.storage.update_session_workspace("s1", None),
        Duration::from_secs(1),
    )
    .unwrap()
    .expect("清空工作区应返回更新记录");
    assert_eq!(cleared_ws.workspace_root, None);
    assert_eq!(cleared_ws.updated_at_ms, 2);
    assert_eq!(
        block_on_with_timeout(
            bundle
                .storage
                .update_session_workspace("missing", Some("/work/repo")),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    assert!(matches!(
        block_on_with_timeout(
            bundle.storage.update_session_workspace("s1", Some("   ")),
            Duration::from_secs(1)
        ),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            bundle
                .storage
                .update_session_workspace("s1", Some("/bad\0path")),
            Duration::from_secs(1)
        ),
        Err(CoreError::InvalidInput { .. })
    ));
}

#[test]
fn spi_storage_dyn_contract_covers_turn_outcomes_cascade_delete_and_noop() {
    let bundle = make_plugin_bundle();
    let rec = SessionRecord {
        id: "s1".into(),
        title: "t".into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    block_on_with_timeout(bundle.storage.create_session(rec), Duration::from_secs(1)).unwrap();
    let stored = StoredMessage {
        id: "m1".into(),
        session_id: "s1".into(),
        seq: 0,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: "hi".into() }],
        },
        created_at_ms: 3,
    };
    block_on_with_timeout(
        bundle.storage.append_messages("s1", &[stored]),
        Duration::from_secs(1),
    )
    .unwrap();
    let trace = TraceEntry {
        id: "r1:step:0".into(),
        session_id: "s1".into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: None,
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: vec![],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 4,
    };
    block_on_with_timeout(
        bundle.storage.append_traces("s1", &[trace]),
        Duration::from_secs(1),
    )
    .unwrap();

    // TurnOutcomeRecord serde 往返与 dyn Storage record_turn_outcome / load_turn_outcomes 契约
    let turn_outcome = TurnOutcomeRecord {
        session_id: "s1".into(),
        turn_seq: 2,
        run_id: "r1".into(),
        outcome: RunOutcome::Cancelled,
        finished_at_ms: 1_733_000_000_000,
    };
    assert_json_roundtrip(&turn_outcome);
    block_on_with_timeout(
        bundle.storage.record_turn_outcome(&turn_outcome),
        Duration::from_secs(1),
    )
    .unwrap();
    let loaded_outcomes = block_on_with_timeout(
        bundle.storage.load_turn_outcomes("s1"),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(loaded_outcomes, vec![turn_outcome]);

    assert!(
        block_on_with_timeout(bundle.storage.delete_session("s1"), Duration::from_secs(1)).unwrap()
    );
    assert!(
        !block_on_with_timeout(bundle.storage.delete_session("s1"), Duration::from_secs(1))
            .unwrap()
    );
    assert_eq!(
        block_on_with_timeout(bundle.storage.get_session("s1"), Duration::from_secs(1)).unwrap(),
        None
    );
    assert!(
        block_on_with_timeout(bundle.storage.load_messages("s1"), Duration::from_secs(1))
            .unwrap()
            .is_empty()
    );
    assert!(
        block_on_with_timeout(bundle.storage.load_traces("s1"), Duration::from_secs(1))
            .unwrap()
            .is_empty()
    );
    let noop: Arc<dyn Storage> = Arc::new(agent_core::NoopStorage);
    assert_eq!(
        block_on_with_timeout(noop.rename_session("s1", "x"), Duration::from_secs(1)).unwrap(),
        None
    );
    assert!(!block_on_with_timeout(noop.delete_session("s1"), Duration::from_secs(1)).unwrap());
}

#[test]
fn spi_storage_default_cost_aggregation_covers_none_zero_and_compactions() {
    let storage: Arc<dyn Storage> = RecordingStorage::new();
    let mk_sess = |id: &str| SessionRecord {
        id: id.into(),
        title: id.into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let mk_trace = |sid: &str, id: &str, cost: Option<u64>| TraceEntry {
        id: id.into(),
        session_id: sid.into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: None,
        duration_ms: 1,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: cost,
        attempts: Vec::new(),
        created_at_ms: 2,
    };
    for sid in ["s-none", "s-free", "s-mixed"] {
        block_on_with_timeout(storage.create_session(mk_sess(sid)), Duration::from_secs(1))
            .unwrap();
    }
    block_on_with_timeout(
        storage.append_traces("s-none", &[mk_trace("s-none", "t-n", None)]),
        Duration::from_secs(1),
    )
    .unwrap();
    block_on_with_timeout(
        storage.append_traces("s-free", &[mk_trace("s-free", "t-f", Some(0))]),
        Duration::from_secs(1),
    )
    .unwrap();
    block_on_with_timeout(
        storage.append_traces("s-mixed", &[mk_trace("s-mixed", "t-m", Some(400))]),
        Duration::from_secs(1),
    )
    .unwrap();
    let mut cmp = sample_compaction_record();
    cmp.id = "cmp-mixed".into();
    cmp.session_id = "s-mixed".into();
    cmp.details.cost_micro_usd = Some(250);
    block_on_with_timeout(storage.append_compaction(&cmp), Duration::from_secs(1)).unwrap();

    assert_eq!(
        block_on_with_timeout(
            storage.load_session_cost_micro_usd("s-none"),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    assert_eq!(
        block_on_with_timeout(
            storage.load_session_cost_micro_usd("s-free"),
            Duration::from_secs(1)
        )
        .unwrap(),
        Some(0)
    );
    assert_eq!(
        block_on_with_timeout(
            storage.load_session_cost_micro_usd("s-mixed"),
            Duration::from_secs(1)
        )
        .unwrap(),
        Some(650)
    );
    let all = block_on_with_timeout(
        storage.load_all_session_costs_micro_usd(),
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(!all.contains_key("s-none"));
    assert_eq!(all.get("s-free"), Some(&0));
    assert_eq!(all.get("s-mixed"), Some(&650));

    let noop: Arc<dyn Storage> = Arc::new(agent_core::NoopStorage);
    assert_eq!(
        block_on_with_timeout(
            noop.load_session_cost_micro_usd("s-none"),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    assert!(
        block_on_with_timeout(
            noop.load_all_session_costs_micro_usd(),
            Duration::from_secs(1)
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn spi_credential_store_and_core_error_display_contracts_hold() {
    let bundle = make_plugin_bundle();
    // CredentialStore 契约：缺密钥 Ok(None)，写入可读，删除后 Ok(None)，后端异常 Err(Credential)
    assert_eq!(
        block_on_with_timeout(
            bundle.credentials.get_secret("missing_api_key"),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    block_on_with_timeout(
        bundle
            .credentials
            .set_secret("anthropic", SecretString::new("sk-test")),
        Duration::from_secs(1),
    )
    .unwrap();
    let fetched = block_on_with_timeout(
        bundle.credentials.get_secret("anthropic"),
        Duration::from_secs(1),
    )
    .unwrap()
    .unwrap();
    assert_eq!(fetched.expose(), "sk-test");
    block_on_with_timeout(
        bundle.credentials.delete_secret("anthropic"),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        block_on_with_timeout(
            bundle.credentials.get_secret("anthropic"),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    let cred_err = block_on_with_timeout(
        bundle.credentials.get_secret("broken_key"),
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert!(matches!(cred_err, CoreError::Credential { .. }));

    // CoreError 全部 9 种变体（含 Provider 带/不带状态码与错误码两条分支）的 Display 精确覆盖
    let expected_displays: [(CoreError, &str); 10] = [
        (
            CoreError::Provider {
                code: Some("rate_limit_error".into()),
                message: "too many requests".into(),
                recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
                retry_after_ms: Some(5_000),
                status_code: Some(429),
            },
            "模型提供方错误 (HTTP 429) [rate_limit_error]: too many requests",
        ),
        (
            CoreError::Provider {
                code: None,
                message: "stream truncated".into(),
                recovery: ProviderRecoveryAction::TransientTransport,
                retry_after_ms: None,
                status_code: None,
            },
            "模型提供方错误: stream truncated",
        ),
        (
            CoreError::Tool {
                tool_name: "read_file".into(),
                message: "io error".into(),
            },
            "工具 `read_file` 执行失败: io error",
        ),
        (
            CoreError::Storage {
                message: "sqlite busy".into(),
            },
            "存储操作失败: sqlite busy",
        ),
        (
            CoreError::Context {
                message: "budget exceeded".into(),
            },
            "上下文准备失败: budget exceeded",
        ),
        (
            CoreError::Credential {
                message: "keychain denied".into(),
            },
            "凭据访问失败: keychain denied",
        ),
        (
            CoreError::InvalidInput {
                message: "empty model".into(),
            },
            "输入参数无效: empty model",
        ),
        (
            CoreError::PolicyDenied {
                reason: "rm -rf".into(),
            },
            "策略拒绝执行: rm -rf",
        ),
        (CoreError::Cancelled, "操作已取消"),
        (
            CoreError::Internal {
                message: "invariant".into(),
            },
            "内核内部错误: invariant",
        ),
    ];
    for (err, expected) in &expected_displays {
        assert_eq!(err.to_string(), *expected);
    }
}

#[test]
fn context_window_override_budget_formula_and_overflow_error_check() {
    use agent_core::{
        ContextBudgetConfig, DEFAULT_CONTEXT_WINDOW_TOKENS, compute_input_budget,
        effective_output_tokens,
    };

    assert_eq!(DEFAULT_CONTEXT_WINDOW_TOKENS, 200_000);
    let cfg = ContextBudgetConfig::default();
    assert_eq!(cfg.default_context_window, DEFAULT_CONTEXT_WINDOW_TOKENS);
    assert_eq!(compute_input_budget(200_000, &cfg).unwrap(), 194_880);
    assert!(matches!(
        compute_input_budget(0, &cfg),
        Err(CoreError::InvalidInput { .. })
    ));
    assert_eq!(effective_output_tokens(200_000, &cfg), 4_096);
    assert_eq!(effective_output_tokens(0, &cfg), 1);

    // CoreError::is_context_window_exceeded 精确判定
    assert!(
        CoreError::Provider {
            code: Some("context_length_exceeded".into()),
            message: "prompt is too long".into(),
            recovery: ProviderRecoveryAction::ContextOverflow,
            retry_after_ms: None,
            status_code: Some(400),
        }
        .is_context_window_exceeded()
    );
    assert!(
        CoreError::Provider {
            code: Some(" MODEL_CONTEXT_WINDOW_EXCEEDED ".into()),
            message: "exceeded".into(),
            recovery: ProviderRecoveryAction::ContextOverflow,
            retry_after_ms: None,
            status_code: None,
        }
        .is_context_window_exceeded()
    );
    for non_overflow in [
        CoreError::Provider {
            code: Some("invalid_request_error".into()),
            message: "context_length_exceeded".into(),
            recovery: ProviderRecoveryAction::Fatal,
            retry_after_ms: None,
            status_code: Some(400),
        },
        CoreError::Provider {
            code: None,
            message: "timeout".into(),
            recovery: ProviderRecoveryAction::TransientTransport,
            retry_after_ms: None,
            status_code: Some(504),
        },
        CoreError::Context {
            message: "context_length_exceeded".into(),
        },
        CoreError::Cancelled,
    ] {
        assert!(!non_overflow.is_context_window_exceeded());
    }
}

fn sample_compaction_record() -> agent_core::CompactionRecord {
    agent_core::CompactionRecord {
        id: "cmp-1".into(),
        session_id: "s1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "## 当前目标\n实现压缩 SPI".into(),
        details: agent_core::CompactionDetails {
            trigger_kind: agent_core::CompactionTriggerKind::Auto,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 180_000,
            tokens_after: 22_000,
            usage: Some(sample_full_usage()),
            cost_micro_usd: Some(321),
            read_files: vec!["src/lib.rs".into()],
            modified_files: vec!["src/spi.rs".into()],
            focus_prompt: Some("保留 Schema 不变量".into()),
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 1_733_500_000_000,
    }
}

#[test]
fn compaction_ir_roundtrip_and_validation() {
    use agent_core::{
        CompactionTriggerKind, ContextTelemetry, ContextTokenBreakdown, ContextUsageSource,
        LastStepUsage, TurnRequest,
    };

    let valid_record = sample_compaction_record();
    valid_record.validate().expect("合法检查点应通过校验");
    assert_json_roundtrip(&valid_record);

    for idx in 0..5 {
        let mut bad = valid_record.clone();
        match idx {
            0 => bad.id = "  ".into(),
            1 => bad.session_id = String::new(),
            2 => bad.summary_text = "\n\t ".into(),
            3 => {
                bad.anchor_turn_seq = 2;
                bad.source_max_seq = 1;
                bad.first_kept_seq = 3;
            }
            _ => {
                bad.anchor_turn_seq = 0;
                bad.source_max_seq = 2;
                bad.first_kept_seq = 2;
            }
        }
        assert!(matches!(
            bad.validate(),
            Err(CoreError::InvalidInput { .. })
        ));
    }

    let breakdown = ContextTokenBreakdown {
        system_tokens: 4_000,
        tools_tokens: 6_000,
        summary_tokens: 10_000,
        conversation_tokens: 45_000,
        tool_io_tokens: 51_800,
        media_tokens: 3_200,
    };
    assert_eq!(breakdown.total(), 120_000);
    assert_json_roundtrip(&breakdown);

    let telemetry = ContextTelemetry {
        used_tokens: 120_000,
        breakdown,
        window_tokens: 200_000,
        window_tokens_known: true,
        input_budget_tokens: 194_880,
        auto_compact_threshold_tokens: 165_648,
        usage_source: ContextUsageSource::Exact,
        compaction_recommended: false,
        applied_micro_prune: true,
        applied_hard_truncate: false,
    };
    assert_json_roundtrip(&telemetry);
    assert_json_roundtrip(&ContextUsageSource::Exact);
    assert_json_roundtrip(&ContextUsageSource::ExactPlusDelta);
    assert_json_roundtrip(&ContextUsageSource::Estimated);
    let legacy_telemetry: ContextTelemetry = serde_json::from_str(
        r#"{
            "used_tokens": 120000,
            "window_tokens": 200000,
            "input_budget_tokens": 194880,
            "auto_compact_threshold_tokens": 165648,
            "usage_source": "exact_plus_delta",
            "compaction_recommended": false,
            "applied_micro_prune": true,
            "applied_hard_truncate": false
        }"#,
    )
    .expect("telemetry without breakdown must deserialize via #[serde(default)]");
    assert_eq!(legacy_telemetry.breakdown, ContextTokenBreakdown::default());
    assert_eq!(legacy_telemetry.breakdown.total(), 0);
    assert!(!legacy_telemetry.window_tokens_known);
    assert_json_roundtrip(&LastStepUsage {
        through_seq: 5,
        input_tokens: 100_000,
        output_tokens: 1_500,
        reasoning_tokens: 900,
    });
    // 验证上下文指纹确定性以及协议/系统指令/工具定义变更敏感性。
    let tool_a = ToolDefinition {
        name: "read_file".into(),
        description: "read a file".into(),
        input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        strict: None,
    };
    let tool_b = ToolDefinition {
        strict: Some(true),
        ..tool_a.clone()
    };
    let fp1 = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        None,
        std::slice::from_ref(&tool_a),
    );
    let fp2 = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        None,
        std::slice::from_ref(&tool_a),
    );
    assert_eq!(fp1, fp2);
    assert_eq!(fp1.len(), 32);
    assert_ne!(
        fp1,
        agent_core::compute_context_fingerprint(
            ProtocolKind::OpenAiResponses,
            None,
            std::slice::from_ref(&tool_a)
        )
    );
    let sys_plain = SystemPrompt::from_plain("sys");
    assert_ne!(
        fp1,
        agent_core::compute_context_fingerprint(
            ProtocolKind::AnthropicMessages,
            Some(&sys_plain),
            std::slice::from_ref(&tool_a)
        )
    );
    assert_ne!(
        fp1,
        agent_core::compute_context_fingerprint(ProtocolKind::AnthropicMessages, None, &[tool_b])
    );
    assert_ne!(
        fp1,
        agent_core::compute_context_fingerprint(ProtocolKind::AnthropicMessages, None, &[])
    );
    for ev in [
        AgentEvent::ContextStatusUpdated {
            session_id: "s1".into(),
            step_index: 0,
            telemetry,
        },
        AgentEvent::ContextCompactionStarted {
            session_id: "s1".into(),
            trigger_kind: CompactionTriggerKind::Manual,
        },
        AgentEvent::ContextCompacted {
            session_id: "s1".into(),
            record: valid_record,
        },
        AgentEvent::ContextCompactionFailed {
            session_id: "s1".into(),
            trigger_kind: CompactionTriggerKind::OverflowRecovery,
            error: "timeout".into(),
        },
    ] {
        assert_json_roundtrip(&ev);
    }

    let turn_req = TurnRequest::new("s1", "claude-sonnet-4-5", Vec::new());
    assert_eq!(turn_req.auto_compact_enabled, None);
    assert_eq!(turn_req.auto_compact_threshold_percent, None);
    assert_eq!(turn_req.initial_last_usage, None);
}

#[test]
fn context_compact_borrow_across_await_and_hook_defaults() {
    use agent_core::{
        CompactionHookContext, CompactionHookDecision, CompactionRecord, CompactionRequest,
        CompactionTriggerKind, ContextTelemetry, PassThroughContext as CorePassThroughContext,
    };

    let valid_record = sample_compaction_record();

    // 验证自定义 Context::compact 跨 .await 借用 provider: &'a dyn ModelProvider 可编译并执行
    struct BorrowingCompactionContext;
    impl ContextPlugin for BorrowingCompactionContext {
        fn prepare(
            &self,
            input: ContextInput,
        ) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
            Box::pin(std::future::ready(Ok(PreparedContext {
                system: input.system,
                messages: input.history.into_iter().map(|m| m.message).collect(),
                telemetry: ContextTelemetry::default(),
            })))
        }

        fn compact<'a>(
            &'a self,
            req: CompactionRequest,
            provider: &'a dyn ModelProvider,
            cancel: CancelToken,
        ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
            Box::pin(async move {
                let model_req = ModelRequest {
                    model: req.model.clone(),
                    system: None,
                    messages: Vec::new(),
                    tools: Vec::new(),
                    max_tokens: Some(256),
                    temperature: None,
                    stop_sequences: Vec::new(),
                    reasoning: None,
                    cache_policy: agent_core::PromptCachePolicy::Disabled,
                };
                let _stream = provider.stream(model_req, cancel).await?;
                let _provider_id = provider.id();
                Ok(None)
            })
        }
    }

    let bundle = make_plugin_bundle();
    let req = CompactionRequest {
        session_id: "s1".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        system: None,
        history: Vec::new(),
        tools: Vec::new(),
        latest_compaction: None,
        max_context_tokens: Some(200_000),
        max_output_tokens: Some(4_096),
        trigger_kind: CompactionTriggerKind::Manual,
        focus_prompt: None,
        extra_instructions: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: std::collections::BTreeMap::new(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };
    assert_json_roundtrip(&req);
    let cancel = CancelSource::new().token();

    // 默认 PassThroughContext::compact 返回 CoreError::Context
    let default_res = block_on_with_timeout(
        CorePassThroughContext.compact(req.clone(), bundle.provider.as_ref(), cancel.clone()),
        Duration::from_secs(1),
    );
    assert!(matches!(default_res, Err(CoreError::Context { .. })));

    // 跨 .await 借用 provider 的自定义实现通过 dyn Context 正常返回 Ok(None)
    let dyn_ctx: Arc<dyn ContextPlugin> = Arc::new(BorrowingCompactionContext);
    let custom_res = block_on_with_timeout(
        dyn_ctx.compact(req, bundle.provider.as_ref(), cancel),
        Duration::from_secs(1),
    )
    .expect("跨 await 借用 provider 应成功");
    assert_eq!(custom_res, None);

    // 默认 Hook::before_compact 返回 Continue，after_compact 正常返回 ()
    let mut hook_ctx = CompactionHookContext {
        session_id: "s1".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        trigger_kind: CompactionTriggerKind::Auto,
        history_len: 4,
        latest_compaction: None,
        focus_prompt: None,
        extra_instructions: None,
    };
    assert_json_roundtrip(&hook_ctx);
    let hook_decision = block_on_with_timeout(
        bundle.hooks[0].before_compact(&mut hook_ctx),
        Duration::from_secs(1),
    )
    .expect("默认 before_compact 应成功");
    assert_eq!(hook_decision, CompactionHookDecision::Continue);
    assert_json_roundtrip(&CompactionHookDecision::Skip {
        reason: "policy".into(),
    });
    assert_json_roundtrip(&CompactionHookDecision::Override {
        record: Box::new(valid_record.clone()),
    });
    block_on_with_timeout(
        bundle.hooks[0].after_compact(&valid_record),
        Duration::from_secs(1),
    );
}

fn test_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(33);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    out
}

fn test_gif(magic: &[u8; 6], width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(14);
    out.extend_from_slice(magic);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&[0x80, 0, 0, b';']);
    out
}

fn test_jpeg(sof_marker: u8, width: u16, height: u16, with_fake_app1_thumb: bool) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    if with_fake_app1_thumb {
        let thumb = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 8, 0, 16, 0, 16, 3, 1, 0x11, 0,
        ];
        let app1_len = u16::try_from(2 + thumb.len()).expect("APP1 长度不超 u16");
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&app1_len.to_be_bytes());
        out.extend_from_slice(&thumb);
    }
    out.extend_from_slice(&[0xFF, sof_marker, 0x00, 0x08, 8]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.push(1);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn test_riff_webp(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let chunk_len = u32::try_from(payload.len()).expect("WebP chunk 长度不超 u32");
    let pad = payload.len() % 2;
    let riff_len = u32::try_from(4 + 8 + payload.len() + pad).expect("RIFF 长度不超 u32");
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&chunk_len.to_le_bytes());
    out.extend_from_slice(payload);
    if pad == 1 {
        out.push(0);
    }
    out
}

#[test]
fn image_constants_and_magic_header_dimensions_hold() {
    use agent_core::{
        ImageFormat, MAX_IMAGES_PER_MESSAGE, MAX_OUTBOUND_IMAGE_BYTES, MAX_TOOL_IMAGE_BYTES,
        MAX_USER_IMAGE_BYTES, inspect_image_bytes,
    };

    assert_eq!(MAX_USER_IMAGE_BYTES, 20 * 1024 * 1024);
    assert_eq!(MAX_TOOL_IMAGE_BYTES, 5 * 1024 * 1024);
    assert_eq!(MAX_OUTBOUND_IMAGE_BYTES, 5 * 1024 * 1024);
    assert_eq!(MAX_IMAGES_PER_MESSAGE, 10);

    // PNG / JPEG(跳过APP1缩略图) / WebP(VP8/VP8L/VP8X) / GIF(87a/89a) 魔数与精确尺寸解析
    let png = inspect_image_bytes(&test_png(321, 245)).expect("PNG 应通过");
    assert_eq!(png.format, ImageFormat::Png);
    assert_eq!((png.width, png.height), (321, 245));
    assert_eq!(png.format.media_type(), "image/png");
    assert_eq!(png.format.extension(), "png");

    let jpeg = inspect_image_bytes(&test_jpeg(0xC2, 640, 480, true)).expect("JPEG 应通过");
    assert_eq!(jpeg.format, ImageFormat::Jpeg);
    assert_eq!((jpeg.width, jpeg.height), (640, 480));
    assert_eq!(jpeg.format.media_type(), "image/jpeg");

    let mut vp8_payload = vec![0, 0, 0, 0x9D, 0x01, 0x2A];
    vp8_payload.extend_from_slice(&800u16.to_le_bytes());
    vp8_payload.extend_from_slice(&600u16.to_le_bytes());
    let vp8 = inspect_image_bytes(&test_riff_webp(b"VP8 ", &vp8_payload)).expect("VP8 应通过");
    assert_eq!(vp8.format, ImageFormat::Webp);
    assert_eq!((vp8.width, vp8.height), (800, 600));

    let vp8l_bits = ((123u32 - 1) & 0x3FFF) | (((456u32 - 1) & 0x3FFF) << 14);
    let mut vp8l_payload = vec![0x2F];
    vp8l_payload.extend_from_slice(&vp8l_bits.to_le_bytes());
    let vp8l = inspect_image_bytes(&test_riff_webp(b"VP8L", &vp8l_payload)).expect("VP8L 应通过");
    assert_eq!((vp8l.width, vp8l.height), (123, 456));

    let vp8x_payload = vec![0x10, 0, 0, 0, 0x7F, 0x07, 0x00, 0x37, 0x04, 0x00];
    let vp8x = inspect_image_bytes(&test_riff_webp(b"VP8X", &vp8x_payload)).expect("VP8X 应通过");
    assert_eq!((vp8x.width, vp8x.height), (1920, 1080));

    let gif87 = inspect_image_bytes(&test_gif(b"GIF87a", 32, 64)).expect("GIF87a 应通过");
    assert_eq!(gif87.format, ImageFormat::Gif);
    assert_eq!((gif87.width, gif87.height), (32, 64));
    let gif89 = inspect_image_bytes(&test_gif(b"GIF89a", 100, 200)).expect("GIF89a 应通过");
    assert_eq!((gif89.width, gif89.height), (100, 200));

    // 坏头、空字节、未知格式、0 宽高均返回 InvalidInput
    for bad in [
        Vec::new(),
        b"<svg></svg>".to_vec(),
        b"\x89PNG\r\n\x1a\nshort".to_vec(),
        test_png(0, 10),
        test_png(10, 0),
        test_jpeg(0xC0, 0, 10, false),
        test_gif(b"GIF89a", 10, 0),
        test_riff_webp(b"VP8 ", &[0, 0, 0, 0, 0, 0, 1, 0, 1, 0]),
        test_riff_webp(b"VP8L", &[0x00, 0, 0, 0, 0]),
    ] {
        assert!(
            matches!(
                inspect_image_bytes(&bad),
                Err(CoreError::InvalidInput { .. })
            ),
            "非法图片头必须拒绝：{bad:?}"
        );
    }
}

#[test]
fn image_batch_validation_holds() {
    use agent_core::{
        ImageFormat, MAX_IMAGES_PER_MESSAGE, MAX_TOOL_IMAGE_BYTES, MAX_USER_IMAGE_BYTES,
        NewAttachment, UserAttachmentInput, validate_new_tool_attachment,
        validate_new_user_attachment, validate_user_attachment_inputs,
    };

    let ok_bytes = test_png(10, 10);
    let too_many: Vec<UserAttachmentInput> = (0..=MAX_IMAGES_PER_MESSAGE)
        .map(|_| {
            UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: ok_bytes.clone(),
            })
        })
        .collect();
    assert!(matches!(
        validate_user_attachment_inputs(&too_many),
        Err(CoreError::InvalidInput { .. })
    ));

    let mut tool_oversized = test_png(10, 10);
    tool_oversized.resize(MAX_TOOL_IMAGE_BYTES + 1, 0);
    assert!(matches!(
        validate_new_tool_attachment(&NewAttachment {
            media_type: "image/png".into(),
            bytes: tool_oversized.clone(),
        }),
        Err(CoreError::InvalidInput { .. })
    ));
    // 用户附件上限为 20 MiB：6 MiB 合法图片允许进入用户入库，超过 20 MiB 则拒收
    assert!(
        validate_new_user_attachment(&NewAttachment {
            media_type: "image/png".into(),
            bytes: tool_oversized,
        })
        .is_ok()
    );
    let mut user_oversized = test_png(10, 10);
    user_oversized.resize(MAX_USER_IMAGE_BYTES + 1, 0);
    assert!(matches!(
        validate_user_attachment_inputs(&[UserAttachmentInput::Inline(NewAttachment {
            media_type: "image/png".into(),
            bytes: user_oversized,
        })]),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        validate_user_attachment_inputs(&[UserAttachmentInput::BlobRef {
            sha256: "not-a-sha256".into(),
        }]),
        Err(CoreError::InvalidInput { .. })
    ));

    for bad_mime in ["image/jpeg", "image/webp", "image/gif", "image/svg+xml", ""] {
        assert!(
            matches!(
                validate_user_attachment_inputs(&[UserAttachmentInput::Inline(NewAttachment {
                    media_type: bad_mime.into(),
                    bytes: ok_bytes.clone(),
                })]),
                Err(CoreError::InvalidInput { .. })
            ),
            "声明 MIME 与魔数不一致或非法必须拒绝：{bad_mime}"
        );
    }

    let jpeg_bytes = test_jpeg(0xC0, 2048, 1536, false);
    assert!(matches!(
        validate_user_attachment_inputs(&[UserAttachmentInput::Inline(NewAttachment {
            media_type: "image/png".into(),
            bytes: jpeg_bytes.clone(),
        })]),
        Err(CoreError::InvalidInput { .. })
    ));

    let validated = validate_user_attachment_inputs(&[
        UserAttachmentInput::Inline(NewAttachment {
            media_type: "IMAGE/JPEG".into(),
            bytes: jpeg_bytes.clone(),
        }),
        UserAttachmentInput::Inline(NewAttachment {
            media_type: "image/png".into(),
            bytes: ok_bytes.clone(),
        }),
        UserAttachmentInput::BlobRef {
            sha256: "a".repeat(64),
        },
    ])
    .expect("合法附件批次应通过 validate_user_attachment_inputs");
    let v0 = validated[0].as_ref().unwrap();
    let v1 = validated[1].as_ref().unwrap();
    assert_eq!(v0.format, ImageFormat::Jpeg);
    assert_eq!(v0.media_type, "image/jpeg");
    assert_eq!((v0.width, v0.height), (2048, 1536));
    assert_eq!(v0.byte_size, jpeg_bytes.len() as u64);
    assert_eq!(v1.format, ImageFormat::Png);
    assert_eq!(v1.media_type, "image/png");
    assert_eq!((v1.width, v1.height), (10, 10));
    assert_eq!(v1.byte_size, ok_bytes.len() as u64);
    assert!(validated[2].is_none());
}

#[test]
fn storage_spi_attachment_defaults_fail_explicitly_and_noop_storage_overrides() {
    use agent_core::{
        AttachmentCleanupReport, CompactionRecord, NewAttachment, NoopStorage, UserAttachmentInput,
    };

    /// 仅实现 `Storage` 必需方法、完全不覆写附件默认方法的测试桩，用于验证默认拒绝实现。
    struct DefaultAttachmentStorageStub(NoopStorage);
    impl Storage for DefaultAttachmentStorageStub {
        fn create_session(&self, s: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
            self.0.create_session(s)
        }
        fn get_session<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
            self.0.get_session(id)
        }
        fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
            self.0.list_sessions()
        }
        fn append_messages<'a>(
            &'a self,
            id: &'a str,
            m: &'a [StoredMessage],
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            self.0.append_messages(id, m)
        }
        fn load_messages<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
            self.0.load_messages(id)
        }
        fn append_traces<'a>(
            &'a self,
            id: &'a str,
            e: &'a [TraceEntry],
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            self.0.append_traces(id, e)
        }
        fn load_traces<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
            self.0.load_traces(id)
        }
        fn rename_session<'a>(
            &'a self,
            id: &'a str,
            t: &'a str,
        ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
            self.0.rename_session(id, t)
        }
        fn update_session_workspace<'a>(
            &'a self,
            id: &'a str,
            r: Option<&'a str>,
        ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
            self.0.update_session_workspace(id, r)
        }
        fn update_session_approval_mode<'a>(
            &'a self,
            id: &'a str,
            m: agent_core::ApprovalMode,
        ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
            self.0.update_session_approval_mode(id, m)
        }
        fn update_session_preset<'a>(
            &'a self,
            id: &'a str,
            preset_id: Option<&'a str>,
        ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
            self.0.update_session_preset(id, preset_id)
        }
        fn delete_session<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
            self.0.delete_session(id)
        }
        fn record_turn_outcome<'a>(
            &'a self,
            r: &'a TurnOutcomeRecord,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            self.0.record_turn_outcome(r)
        }
        fn load_turn_outcomes<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
            self.0.load_turn_outcomes(id)
        }
        fn append_file_snapshots<'a>(
            &'a self,
            id: &'a str,
            s: &'a [FileSnapshotRecord],
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            self.0.append_file_snapshots(id, s)
        }
        fn load_file_snapshots_from<'a>(
            &'a self,
            id: &'a str,
            seq: u64,
        ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
            self.0.load_file_snapshots_from(id, seq)
        }
        fn append_compaction<'a>(
            &'a self,
            r: &'a CompactionRecord,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            self.0.append_compaction(r)
        }
        fn load_compactions<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
            self.0.load_compactions(id)
        }
        fn rewind_session_to<'a>(
            &'a self,
            id: &'a str,
            fs: u64,
            ft: u64,
        ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
            self.0.rewind_session_to(id, fs, ft)
        }
    }

    // 未覆写附件方法的测试桩直接复用 Storage trait 默认不支持报错
    let stub: Arc<dyn Storage> = Arc::new(DefaultAttachmentStorageStub(NoopStorage));
    assert!(matches!(
        block_on_with_timeout(
            stub.persist_user_message_with_attachments(
                "s1",
                Vec::new(),
                100,
                Box::new(|_| Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text { text: "hi".into() }],
                }),
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            stub.load_attachment_blob("a".repeat(64).as_str()),
            Duration::from_secs(1)
        ),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            stub.cleanup_attachments(500 * 1024 * 1024, &[]),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            stub.stage_attachment_blob(
                NewAttachment {
                    media_type: "image/png".into(),
                    bytes: test_png(10, 10),
                },
                100,
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            stub.persist_tool_attachment(
                "s1",
                0,
                NewAttachment {
                    media_type: "image/png".into(),
                    bytes: test_png(10, 10),
                },
                100,
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));

    // NoopStorage 覆写：读取/清理返回空与零统计；空附件持久化成功；非空附件先校验再明确拒绝持久化
    let noop: Arc<dyn Storage> = Arc::new(NoopStorage);
    assert_eq!(
        block_on_with_timeout(
            noop.load_attachment_blob(&"a".repeat(64)),
            Duration::from_secs(1)
        )
        .unwrap(),
        None
    );
    assert!(matches!(
        block_on_with_timeout(noop.load_attachment_blob("   "), Duration::from_secs(1)),
        Err(CoreError::InvalidInput { .. })
    ));
    assert_eq!(
        block_on_with_timeout(
            noop.cleanup_attachments(500 * 1024 * 1024, &[]),
            Duration::from_secs(1),
        )
        .unwrap(),
        AttachmentCleanupReport::default()
    );
    let (msg, atts) = block_on_with_timeout(
        noop.persist_user_message_with_attachments(
            "s1",
            Vec::new(),
            100,
            Box::new(|_| Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "reattach".into(),
                }],
            }),
        ),
        Duration::from_secs(1),
    )
    .expect("NoopStorage 空附件回注路径应成功");
    assert_eq!(msg.seq, 0);
    assert!(atts.is_empty());
    assert!(matches!(
        block_on_with_timeout(
            noop.persist_user_message_with_attachments(
                "s1",
                Vec::new(),
                100,
                Box::new(|_| Message {
                    role: Role::User,
                    content: vec![ContentBlock::Image {
                        source: ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "AAAA".into(),
                        },
                    }],
                }),
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::InvalidInput { .. })
    ));

    assert!(matches!(
        block_on_with_timeout(
            noop.persist_user_message_with_attachments(
                "s1",
                vec![UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/jpeg".into(),
                    bytes: test_png(10, 10),
                })],
                100,
                Box::new(|_| Message {
                    role: Role::User,
                    content: Vec::new(),
                }),
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            noop.persist_user_message_with_attachments(
                "s1",
                vec![UserAttachmentInput::BlobRef {
                    sha256: "bad".into(),
                }],
                100,
                Box::new(|_| Message {
                    role: Role::User,
                    content: Vec::new(),
                }),
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            noop.persist_user_message_with_attachments(
                "s1",
                vec![UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: test_png(10, 10),
                })],
                100,
                Box::new(|_| Message {
                    role: Role::User,
                    content: Vec::new(),
                }),
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            noop.stage_attachment_blob(
                NewAttachment {
                    media_type: "image/png".into(),
                    bytes: test_png(10, 10),
                },
                100,
            ),
            Duration::from_secs(1),
        ),
        Err(CoreError::Storage { .. })
    ));
}

#[test]
fn image_ref_block_serde_roundtrip() {
    let missing_sha = json!({
        "type": "image_ref",
        "media_type": "image/png"
    });
    assert!(
        serde_json::from_value::<ContentBlock>(missing_sha).is_err(),
        "Schema v13 定稿后缺少 sha256 的 ImageRef 必须拒绝反序列化"
    );

    let with_dims = ContentBlock::ImageRef {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        byte_size: 4096,
        width: 1280,
        height: 720,
    };
    let encoded_normal = serde_json::to_value(&with_dims).expect("serialize ImageRef");
    assert_eq!(
        encoded_normal,
        json!({
            "type": "image_ref",
            "sha256": "a".repeat(64),
            "media_type": "image/png",
            "byte_size": 4096,
            "width": 1280,
            "height": 720
        })
    );
    assert!(encoded_normal.get("attachment_id").is_none());
    assert!(encoded_normal.get("seq_no").is_none());
    assert!(encoded_normal.get("filename").is_none());
    assert!(encoded_normal.get("reattached").is_none());
    assert_json_roundtrip(&with_dims);

    let legacy_extra_fields = json!({
        "type": "image_ref",
        "attachment_id": "att-2",
        "seq_no": 2,
        "filename": "chart.webp",
        "sha256": "b".repeat(64),
        "media_type": "image/webp",
        "byte_size": 1024,
        "width": 64,
        "height": 64,
        "reattached": true
    });
    let decoded_extra: ContentBlock =
        serde_json::from_value(legacy_extra_fields).expect("ignore extra fields");
    let reencoded = serde_json::to_value(&decoded_extra).expect("reencode without legacy fields");
    assert_eq!(
        reencoded,
        json!({
            "type": "image_ref",
            "sha256": "b".repeat(64),
            "media_type": "image/webp",
            "byte_size": 1024,
            "width": 64,
            "height": 64
        })
    );
}

#[test]
fn decode_base64_strict_and_inline_base64_guards_work() {
    assert_eq!(encode_base64(b""), "");
    assert_eq!(encode_base64(&[0, 0, 0]), "AAAA");
    assert_eq!(encode_base64(b"Hello"), "SGVsbG8=");
    assert_eq!(encode_base64(b"ab"), "YWI=");
    assert_eq!(encode_base64(b"a"), "YQ==");
    for len in 1usize..=16 {
        let raw: Vec<u8> = (0..len).map(|i| (i * 37 + 13) as u8).collect();
        let encoded = encode_base64(&raw);
        assert_eq!(decode_base64_strict(&encoded).unwrap(), raw);
    }

    assert!(is_valid_sha256_hex(&"0123456789abcdef".repeat(4)));
    assert!(!is_valid_sha256_hex(&"0123456789ABCDEF".repeat(4)));
    assert!(!is_valid_sha256_hex("0123"));

    assert_eq!(decode_base64_strict("AAAA").unwrap(), vec![0, 0, 0]);
    assert_eq!(decode_base64_strict("SGVsbG8=").unwrap(), b"Hello");
    assert_eq!(decode_base64_strict("YWI=").unwrap(), b"ab");
    assert_eq!(decode_base64_strict("YQ==").unwrap(), b"a");
    for bad in [
        "",
        "   ",
        "SGVsbG8",
        "SGVs bG8=",
        "SGVs\nbG8=",
        "AAAAA",
        "SGVs=bG8",
        "YWJ=",
        "====",
    ] {
        assert!(
            decode_base64_strict(bad).is_err(),
            "非法 Base64 输入 {bad:?} 必须拒绝"
        );
    }

    let tool_ref = ToolResultContent::ImageRef(ToolImageRef {
        sha256: "a".repeat(64),
        media_type: "image/webp".into(),
        width: 30,
        height: 40,
        byte_size: 256,
    });
    assert_json_roundtrip(&tool_ref);

    let safe_msg = StoredMessage {
        id: "m1".into(),
        session_id: "s1".into(),
        seq: 0,
        message: Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu1".into(),
                content: vec![
                    tool_ref,
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://example.invalid/a.png".into(),
                    }),
                ],
                is_error: false,
            }],
        },
        created_at_ms: 1,
    };
    assert!(!message_contains_inline_base64(&safe_msg.message));
    assert!(validate_no_inline_base64_messages(&[safe_msg]).is_ok());

    let bad_user_msg = StoredMessage {
        id: "m2".into(),
        session_id: "s1".into(),
        seq: 1,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                },
            }],
        },
        created_at_ms: 2,
    };
    assert!(matches!(
        validate_no_inline_base64_messages(&[bad_user_msg]),
        Err(CoreError::InvalidInput { .. })
    ));

    let bad_output = ToolOutput {
        content: vec![ToolResultContent::Image(ImageSource::Base64 {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        })],
        is_error: false,
        display_text: None,
    };
    assert!(tool_output_contains_inline_base64(&bad_output));
    let bad_trace = TraceEntry {
        id: "t1".into(),
        session_id: "s1".into(),
        run_id: "r1".into(),
        turn_seq: 0,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        request_model: None,
        model: Some("m".into()),
        duration_ms: 1,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::ToolUse),
        usage: TokenUsage::default(),
        tool_calls: vec![TraceToolRecord {
            tool_use_id: "tu2".into(),
            tool_name: "read".into(),
            arguments: json!({}),
            output: bad_output,
            duration_ms: 1,
            status: TraceToolStatus::Completed,
        }],
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 3,
    };
    assert!(matches!(
        validate_no_inline_base64_traces(&[bad_trace]),
        Err(CoreError::InvalidInput { .. })
    ));
}

#[test]
fn user_attachment_message_builder_rejects_inline_base64_and_non_user_roles() {
    use agent_core::{
        NewAttachment, build_user_message_with_attachment_records, validate_new_user_attachment,
    };

    let validated = vec![
        validate_new_user_attachment(&NewAttachment {
            media_type: "image/png".into(),
            bytes: test_png(4, 4),
        })
        .expect("合法附件应通过校验"),
    ];
    let hashes = vec!["deadbeef".to_owned()];

    let (stored, records) = build_user_message_with_attachment_records(
        "s1",
        7,
        10,
        &validated,
        &hashes,
        Box::new(|records| Message {
            role: Role::User,
            content: vec![ContentBlock::ImageRef {
                sha256: records[0].sha256.clone(),
                media_type: records[0].media_type.clone(),
                byte_size: records[0].byte_size,
                width: records[0].width,
                height: records[0].height,
            }],
        }),
    )
    .expect("纯引用用户消息应放行");
    assert_eq!(stored.seq, 7);
    assert_eq!(records[0].sha256, "deadbeef");
    assert_eq!(records[0].media_type, "image/png");
    assert_eq!((records[0].width, records[0].height), (4, 4));
    assert_eq!(records[0].created_at_ms, 10);

    let inline = build_user_message_with_attachment_records(
        "s1",
        8,
        11,
        &validated,
        &hashes,
        Box::new(|_| Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                },
            }],
        }),
    );
    assert!(
        matches!(inline, Err(CoreError::InvalidInput { .. })),
        "原子用户附件落盘不得放行内联 Base64"
    );

    let wrong_role = build_user_message_with_attachment_records(
        "s1",
        9,
        12,
        &validated,
        &hashes,
        Box::new(|_| Message {
            role: Role::Assistant,
            content: Vec::new(),
        }),
    );
    assert!(matches!(wrong_role, Err(CoreError::InvalidInput { .. })));
}

#[test]
fn image_scaling_math_and_pixel_bomb_bounds_enforce_adr_0030() {
    use agent_core::{
        DEFAULT_OUTBOUND_IMAGE_MAX_DIM, MAX_IMAGE_RAW_DIMENSION, check_image_pixel_bounds,
        inspect_image_bytes, scale_dimensions_to_max_edge,
    };

    assert_eq!(DEFAULT_OUTBOUND_IMAGE_MAX_DIM, 2000);
    assert_eq!(scale_dimensions_to_max_edge(1200, 800, 2000), (1200, 800));
    assert_eq!(scale_dimensions_to_max_edge(4000, 2000, 2000), (2000, 1000));
    assert_eq!(scale_dimensions_to_max_edge(2000, 4000, 2000), (1000, 2000));
    assert_eq!(scale_dimensions_to_max_edge(4000, 3000, 2000), (2000, 1500));
    assert_eq!(scale_dimensions_to_max_edge(100_000, 1, 2000), (2000, 1));
    assert_eq!(scale_dimensions_to_max_edge(0, 100, 2000), (0, 100));

    // 边界：10000x10000 = 100MP 允许，超单边 32768 或超 100MP 必须拒绝。
    assert!(check_image_pixel_bounds(10_000, 10_000).is_ok());
    assert!(check_image_pixel_bounds(MAX_IMAGE_RAW_DIMENSION, 100).is_ok());
    assert!(check_image_pixel_bounds(MAX_IMAGE_RAW_DIMENSION + 1, 100).is_err());
    assert!(check_image_pixel_bounds(10_001, 10_001).is_err());

    let safe_png = test_png(4000, 3000);
    let inspected = inspect_image_bytes(&safe_png).expect("4000x3000 应在解码安全上限内");
    assert_eq!((inspected.width, inspected.height), (4000, 3000));

    let wide_bomb = test_png(MAX_IMAGE_RAW_DIMENSION + 1, 16);
    assert!(
        inspect_image_bytes(&wide_bomb).is_err(),
        "单边超过 MAX_IMAGE_RAW_DIMENSION 的 PNG 必须被拒绝"
    );

    let area_bomb = test_png(12_000, 12_000);
    assert!(
        inspect_image_bytes(&area_bomb).is_err(),
        "总像素超过 100MP 的 PNG 必须被拒绝"
    );
}

#[test]
fn outbound_image_dimensions_align_known_models_and_conservatively_default_unknowns() {
    use agent_core::{
        DEFAULT_OUTBOUND_IMAGE_MAX_DIM, ProtocolKind, compute_outbound_image_dimensions,
        outbound_image_max_edge,
    };

    // 已知 Claude 4.7+ -> 2576
    for model in [
        "claude-opus-4-7",
        "anthropic/claude-opus-4.7",
        "us.anthropic.claude-sonnet-5-20270101-v1:0",
    ] {
        assert_eq!(
            outbound_image_max_edge(ProtocolKind::AnthropicMessages, model),
            2576,
            "model={model}"
        );
    }
    assert_eq!(
        compute_outbound_image_dimensions(
            4000,
            3000,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        (2576, 1932)
    );

    // 标准 Claude -> 1568
    for model in [
        "claude-sonnet-4-5",
        "claude-sonnet-4-5-20250929",
        "claude-opus-4-6",
        "claude-3-5-sonnet-20241022",
    ] {
        assert_eq!(
            outbound_image_max_edge(ProtocolKind::AnthropicMessages, model),
            1568,
            "model={model}"
        );
    }
    assert_eq!(
        compute_outbound_image_dimensions(
            4000,
            3000,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        ),
        (1568, 1176)
    );

    // 已知 OpenAI 视觉模型 -> 2048
    for proto in [
        ProtocolKind::OpenAiResponses,
        ProtocolKind::OpenAiChatCompletions,
    ] {
        for model in [
            "gpt-4o",
            "gpt-4o-mini",
            "gpt-4.1",
            "gpt-4.1-mini",
            "openai/gpt-4.1-nano",
            "gpt-5",
            "gpt-5-mini",
            "o3",
            "o4-mini",
        ] {
            assert_eq!(
                outbound_image_max_edge(proto, model),
                2048,
                "{proto:?}/{model}"
            );
        }
        assert_eq!(
            compute_outbound_image_dimensions(4000, 3000, proto, "gpt-4o"),
            (2048, 1536)
        );
    }

    // 未知模型、空白、非视觉变体或跨协议不匹配 -> 保守 DEFAULT_OUTBOUND_IMAGE_MAX_DIM (2000)
    for (proto, model) in [
        (ProtocolKind::AnthropicMessages, ""),
        (ProtocolKind::AnthropicMessages, "glm-5.4"),
        (ProtocolKind::AnthropicMessages, "gpt-4o"),
        (ProtocolKind::AnthropicMessages, "claude-2.1"),
        (ProtocolKind::OpenAiChatCompletions, "deepseek-chat"),
        (ProtocolKind::OpenAiChatCompletions, "qwen3-vl-plus"),
        (ProtocolKind::OpenAiChatCompletions, "gpt-oss-120b"),
        (ProtocolKind::OpenAiChatCompletions, "gpt-4o-audio-preview"),
        (ProtocolKind::OpenAiResponses, "claude-opus-4-7"),
        (ProtocolKind::OpenAiResponses, "custom-vision-model"),
    ] {
        assert_eq!(
            outbound_image_max_edge(proto, model),
            DEFAULT_OUTBOUND_IMAGE_MAX_DIM,
            "未知模型须保守取 2000：{proto:?}/{model}"
        );
        assert_eq!(
            compute_outbound_image_dimensions(4000, 3000, proto, model),
            (2000, 1500)
        );
    }
    assert_eq!(
        compute_outbound_image_dimensions(
            0,
            100,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ),
        (0, 100)
    );
}

#[test]
fn system_prompt_flatten_empty_roundtrip_and_segmented_fingerprint_invariants() {
    // 1. 空态与空白过滤不变量（cache_key 不影响 is_empty() 与 flatten_text()）
    let empty = SystemPrompt::default();
    assert!(empty.is_empty());
    assert_eq!(empty.flatten_text(), "");
    assert_eq!(empty.static_text(), None);
    assert_eq!(empty.session_text(), None);
    assert_eq!(empty.normalized_cache_key(), None);
    assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));
    assert_json_roundtrip(&empty);

    assert!(SystemPrompt::from_plain("").is_empty());
    assert!(SystemPrompt::from_plain("   \t\n ").is_empty());
    let plain = SystemPrompt::from_plain("L0 kernel");
    assert!(!plain.is_empty());
    assert_eq!(plain.static_blocks, vec!["L0 kernel"]);
    assert!(plain.session_blocks.is_empty());
    assert_eq!(plain.flatten_text(), "L0 kernel");

    let blank_only_with_key = SystemPrompt {
        static_blocks: vec!["".into(), "   \t ".into()],
        session_blocks: vec!["\n\n".into()],
        cache_key: Some("  key-only  ".into()),
    };
    assert!(blank_only_with_key.is_empty());
    assert_eq!(blank_only_with_key.flatten_text(), "");
    assert_eq!(blank_only_with_key.normalized_cache_key(), Some("key-only"));

    // 2. 两段顺序与空白块过滤确定性拼接
    let full = SystemPrompt {
        static_blocks: vec!["  ".into(), "S0".into(), "".into(), "S1".into()],
        session_blocks: vec!["M0".into(), "\t".into(), "M1".into()],
        cache_key: Some("cache-key-1".into()),
    };
    assert!(!full.is_empty());
    assert_eq!(full.static_text().as_deref(), Some("S0\n\nS1"));
    assert_eq!(full.session_text().as_deref(), Some("M0\n\nM1"));
    assert_eq!(full.flatten_text(), "S0\n\nS1\n\nM0\n\nM1");
    assert_json_roundtrip(&full);

    // 3. compute_context_fingerprint 段边界分隔与 cache_key 无关性
    let split_a_b = SystemPrompt {
        static_blocks: vec!["a".into()],
        session_blocks: vec!["b".into()],
        cache_key: None,
    };
    let merged_ab_in_static = SystemPrompt {
        static_blocks: vec!["a\n\nb".into()],
        session_blocks: Vec::new(),
        cache_key: None,
    };
    let merged_ab_in_session = SystemPrompt {
        static_blocks: Vec::new(),
        session_blocks: vec!["a\n\nb".into()],
        cache_key: None,
    };
    assert_eq!(split_a_b.flatten_text(), merged_ab_in_static.flatten_text());
    assert_eq!(
        split_a_b.flatten_text(),
        merged_ab_in_session.flatten_text()
    );

    let fp_a_b = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        Some(&split_a_b),
        &[],
    );
    let fp_merged_static = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        Some(&merged_ab_in_static),
        &[],
    );
    let fp_merged_session = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        Some(&merged_ab_in_session),
        &[],
    );
    assert_ne!(fp_a_b, fp_merged_static, "跨段切分不同必须产生不同指纹");
    assert_ne!(fp_a_b, fp_merged_session);
    assert_ne!(fp_merged_static, fp_merged_session);

    // 仅变更 cache_key 或增删空白块不得改变指纹
    let with_key_1 = SystemPrompt {
        static_blocks: vec!["  ".into(), "a".into()],
        session_blocks: vec!["b".into(), "".into()],
        cache_key: Some("route-1".into()),
    };
    let with_key_2 = SystemPrompt {
        cache_key: Some("route-2".into()),
        ..split_a_b.clone()
    };
    assert_eq!(
        fp_a_b,
        agent_core::compute_context_fingerprint(
            ProtocolKind::AnthropicMessages,
            Some(&with_key_1),
            &[]
        )
    );
    assert_eq!(
        fp_a_b,
        agent_core::compute_context_fingerprint(
            ProtocolKind::AnthropicMessages,
            Some(&with_key_2),
            &[]
        )
    );

    // 全空 SystemPrompt（无论是否带 cache_key）与 None 指纹等价
    let fp_none =
        agent_core::compute_context_fingerprint(ProtocolKind::AnthropicMessages, None, &[]);
    assert_eq!(
        fp_none,
        agent_core::compute_context_fingerprint(ProtocolKind::AnthropicMessages, Some(&empty), &[])
    );
    assert_eq!(
        fp_none,
        agent_core::compute_context_fingerprint(
            ProtocolKind::AnthropicMessages,
            Some(&blank_only_with_key),
            &[]
        )
    );

    // 4. PromptCachePolicy 与 PromptCacheTtl 默认与往返契约（ADR-0033）
    assert_eq!(
        agent_core::PromptCachePolicy::default(),
        agent_core::PromptCachePolicy::enabled_default()
    );
    assert_eq!(
        agent_core::PromptCachePolicy::from_extended_ttl(false),
        agent_core::PromptCachePolicy::Enabled {
            ttl: agent_core::PromptCacheTtl::Default
        }
    );
    assert_eq!(
        agent_core::PromptCachePolicy::from_extended_ttl(true),
        agent_core::PromptCachePolicy::Enabled {
            ttl: agent_core::PromptCacheTtl::Extended
        }
    );
    assert_eq!(agent_core::PromptCachePolicy::Disabled.enabled_ttl(), None);
    assert_eq!(
        agent_core::PromptCachePolicy::enabled_extended().enabled_ttl(),
        Some(agent_core::PromptCacheTtl::Extended)
    );
    assert_json_roundtrip(&agent_core::PromptCachePolicy::enabled_default());
    assert_json_roundtrip(&agent_core::PromptCachePolicy::enabled_extended());
    assert_json_roundtrip(&agent_core::PromptCachePolicy::Disabled);
}

#[test]
fn validate_optional_preset_id_and_storage_update_session_preset_contract() {
    assert!(validate_optional_preset_id(None).is_ok());
    assert!(validate_optional_preset_id(Some("code-assistant")).is_ok());
    for bad in [
        "",
        "   ",
        "\t",
        "bad\0id",
        "line\nbreak",
        "cr\rchar",
        "ctrl\x1f",
    ] {
        assert!(
            matches!(
                validate_optional_preset_id(Some(bad)),
                Err(CoreError::InvalidInput { .. })
            ),
            "非法 preset_id 必须拒绝：{bad:?}"
        );
    }

    let storage: Arc<dyn Storage> = RecordingStorage::new();
    let rec = SessionRecord {
        id: "s-preset".into(),
        title: "预设测试".into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: None,
        created_at_ms: 100,
        updated_at_ms: 200,
    };
    block_on_with_timeout(storage.create_session(rec), Duration::from_secs(1)).unwrap();

    let updated = block_on_with_timeout(
        storage.update_session_preset("s-preset", Some("code-assistant")),
        Duration::from_secs(1),
    )
    .unwrap()
    .expect("应返回更新后的会话");
    assert_eq!(updated.preset_id.as_deref(), Some("code-assistant"));
    assert_eq!(updated.updated_at_ms, 200, "更新预设不得修改 updated_at_ms");

    let cleared = block_on_with_timeout(
        storage.update_session_preset("s-preset", None),
        Duration::from_secs(1),
    )
    .unwrap()
    .expect("清空预设应返回更新后的会话");
    assert_eq!(cleared.preset_id, None);
    assert_eq!(cleared.updated_at_ms, 200);

    assert_eq!(
        block_on_with_timeout(
            storage.update_session_preset("missing", Some("code-assistant")),
            Duration::from_secs(1),
        )
        .unwrap(),
        None
    );

    let noop: Arc<dyn Storage> = Arc::new(agent_core::NoopStorage);
    assert_eq!(
        block_on_with_timeout(
            noop.update_session_preset("s-preset", Some("code-assistant")),
            Duration::from_secs(1),
        )
        .unwrap(),
        None
    );
}
