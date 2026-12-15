#![cfg(test)]

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};

use agent_core::{
    BoxFuture, CancelSource, CancelToken, CompactionDetails, CompactionRecord, CompactionRequest,
    CompactionTriggerKind, ContentBlock, Context, ContextInput, ContextUsageSource, CoreError,
    ImageSource, LastStepUsage, Message, ModelProvider, ModelRequest, ModelStream,
    ModelStreamEvent, PartialUsage, PostModelContextInput, ProtocolKind, ProviderRecoveryAction,
    RetrySleeper, Role, StopReason, StoredMessage, StreamBlockDelta, StreamBlockKind, SystemPrompt,
    TokenUsage, ToolDefinition, ToolImageRef, ToolResultContent,
};
use futures_core::Stream;
use serde_json::json;

use crate::{
    ContextManagerPlugin, MICRO_PRUNE_NOTICE_MARKER, estimate_message_tokens,
    estimate_request_tokens,
};

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = TaskContext::from_waker(waker);
    let mut pinned = Box::pin(future);
    loop {
        if let Poll::Ready(val) = pinned.as_mut().poll(&mut cx) {
            return val;
        }
        std::thread::yield_now();
    }
}

struct VecStream(VecDeque<Result<ModelStreamEvent, CoreError>>);

impl Stream for VecStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.pop_front())
    }
}

struct CaptureProvider {
    summary_response: String,
    fail_with: Option<CoreError>,
    hang_forever: bool,
    seen_requests: Mutex<Vec<ModelRequest>>,
}

impl CaptureProvider {
    fn ok(summary: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            summary_response: summary.into(),
            fail_with: None,
            hang_forever: false,
            seen_requests: Mutex::new(Vec::new()),
        })
    }

    fn hanging() -> Arc<Self> {
        Arc::new(Self {
            summary_response: String::new(),
            fail_with: None,
            hang_forever: true,
            seen_requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<ModelRequest> {
        self.seen_requests.lock().expect("requests lock").clone()
    }
}

impl ModelProvider for CaptureProvider {
    fn id(&self) -> &str {
        "capture-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        self.seen_requests.lock().expect("lock").push(request);
        if self.hang_forever {
            return Box::pin(std::future::pending());
        }
        if let Some(err) = self.fail_with.clone() {
            return Box::pin(std::future::ready(Err(err)));
        }
        let events = vec![
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("r1".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: None,
            }),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text(self.summary_response.clone()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: Some(PartialUsage {
                    input_tokens: Some(420),
                    output_tokens: Some(95),
                    ..Default::default()
                }),
            }),
            Ok(ModelStreamEvent::MessageStop),
        ];
        Box::pin(std::future::ready(Ok(
            Box::pin(VecStream(events.into())) as ModelStream
        )))
    }
}

fn stored(seq: u64, message: Message) -> StoredMessage {
    StoredMessage {
        id: format!("s1:msg:{seq}"),
        session_id: "s1".into(),
        seq,
        message,
        created_at_ms: i64::try_from(seq).unwrap_or(0),
    }
}

fn user_text(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn asst_text(text: &str) -> Message {
    Message {
        role: Role::Assistant,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn asst_tool(id: &str, name: &str, path: &str) -> Message {
    Message {
        role: Role::Assistant,
        content: vec![ContentBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            input: json!({ "path": path }),
        }],
    }
}

fn tool_res(id: &str, text: &str) -> Message {
    Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: id.into(),
            content: vec![ToolResultContent::Text(text.into())],
            is_error: false,
        }],
    }
}

fn sample_tools() -> Vec<ToolDefinition> {
    vec![ToolDefinition {
        name: "read".into(),
        description: "Read file".into(),
        input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        strict: None,
    }]
}

fn sample_waterline_compaction() -> CompactionRecord {
    CompactionRecord {
        id: "cmp-1".into(),
        session_id: "s1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "## 当前目标与约束\n继续重构".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Auto,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 10_000,
            tokens_after: 1_200,
            usage: Some(TokenUsage::default()),
            cost_micro_usd: None,
            read_files: vec!["README.md".into()],
            modified_files: vec!["src/lib.rs".into()],
            focus_prompt: None,
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 10,
    }
}

#[test]
fn layer0_waterline_populates_breakdown_exact_plus_delta_and_threshold_clamping() {
    let plugin = ContextManagerPlugin::default();
    let cp = sample_waterline_compaction();

    let history = vec![
        stored(0, user_text("已经被压缩的早期问题")),
        stored(1, asst_text("已经被压缩的早期回复")),
        stored(2, user_text("保留区用户问题")),
        stored(3, asst_text("保留区助手回复")),
        stored(4, user_text("最新增量追问内容")),
    ];

    // 1. Estimated 模式（无 last_usage 且 auto_compact_enabled: None => false，阈值默认 85% = 165_648）
    let estimated = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(SystemPrompt::from_plain("系统提示")),
            history: history.clone(),
            tools: sample_tools(),
            latest_compaction: Some(cp.clone()),
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("Estimated 准备成功");

    assert_eq!(
        estimated.telemetry.usage_source,
        ContextUsageSource::Estimated
    );
    assert_eq!(estimated.telemetry.window_tokens, 200_000);
    assert_eq!(estimated.telemetry.input_budget_tokens, 194_880);
    assert_eq!(estimated.telemetry.auto_compact_threshold_tokens, 165_648);
    assert!(!estimated.telemetry.compaction_recommended);
    assert_eq!(
        estimated.telemetry.breakdown.total(),
        estimated.telemetry.used_tokens
    );
    assert!(estimated.telemetry.breakdown.system_tokens > 0);
    assert!(estimated.telemetry.breakdown.tools_tokens > 0);
    assert!(estimated.telemetry.breakdown.summary_tokens > 0);
    assert!(estimated.telemetry.breakdown.conversation_tokens > 0);
    assert_eq!(estimated.telemetry.breakdown.tool_io_tokens, 0);
    assert_eq!(estimated.telemetry.breakdown.media_tokens, 0);
    // 第 0 条必须为包含 summary + 文件清单的合成 User 锚点，紧跟 seq >= 2 原文
    let first_json = serde_json::to_string(&estimated.messages[0]).expect("serialize");
    assert!(first_json.contains("<conversation_summary"));
    assert!(first_json.contains("src/lib.rs"));
    assert_eq!(estimated.messages.len(), 4);

    // 2. ExactPlusDelta 模式（through_seq = 3 >= first_kept_seq = 2，input_tokens > 0）
    let exact = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(SystemPrompt::from_plain("系统提示")),
            history: history.clone(),
            tools: sample_tools(),
            latest_compaction: Some(cp.clone()),
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 165_600,
                output_tokens: 40,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: Some(true),
            auto_compact_threshold_percent: Some(99),
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(), // 钳位到 85% -> 165_648
        })
        .expect("ExactPlusDelta 准备成功");

    assert_eq!(
        exact.telemetry.usage_source,
        ContextUsageSource::ExactPlusDelta
    );
    assert_eq!(exact.telemetry.auto_compact_threshold_tokens, 165_648);
    assert!(exact.telemetry.compaction_recommended);
    assert_eq!(
        exact.telemetry.used_tokens,
        165_600 + 40 + estimate_message_tokens(&history[4].message)
    );
    assert_eq!(
        exact.telemetry.breakdown.total(),
        exact.telemetry.used_tokens
    );
    assert!(exact.telemetry.breakdown.system_tokens > 0);
    assert!(exact.telemetry.breakdown.tools_tokens > 0);
    assert!(exact.telemetry.breakdown.summary_tokens > 0);
    assert!(exact.telemetry.breakdown.conversation_tokens > 0);
    assert_eq!(exact.telemetry.breakdown.tool_io_tokens, 0);
    assert_eq!(exact.telemetry.breakdown.media_tokens, 0);

    // 3. 零用量或陈旧 through_seq < first_kept_seq 必须退化为 Estimated
    let zero_usage = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: history.clone(),
            tools: Vec::new(),
            latest_compaction: Some(cp.clone()),
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 0,
                output_tokens: 20,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: Some(true),
            auto_compact_threshold_percent: Some(50),
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("zero usage");
    assert_eq!(
        zero_usage.telemetry.usage_source,
        ContextUsageSource::Estimated
    );

    let stale_usage = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: Some(cp),
            last_usage: Some(LastStepUsage {
                through_seq: 1,
                input_tokens: 50_000,
                output_tokens: 100,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("stale usage");
    assert_eq!(
        stale_usage.telemetry.usage_source,
        ContextUsageSource::Estimated
    );
}

#[test]
fn layer0_exact_plus_delta_caps_breakdown_on_tiny_last_usage() {
    let plugin = ContextManagerPlugin::default();
    let out = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(SystemPrompt::from_plain("A".repeat(400))),
            history: vec![stored(0, user_text("hi"))],
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 0,
                input_tokens: 10,
                output_tokens: 5,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("breakdown bounded");
    assert_eq!(out.telemetry.used_tokens, 15);
    assert_eq!(out.telemetry.breakdown.total(), out.telemetry.used_tokens);
    assert!(out.telemetry.breakdown.system_tokens > 0);
    assert_eq!(out.telemetry.breakdown.summary_tokens, 0);
    assert_eq!(out.telemetry.breakdown.tool_io_tokens, 0);
    assert_eq!(out.telemetry.breakdown.media_tokens, 0);
}

#[test]
fn layer1_micro_prune_keeps_early_turns_untouched_and_soft_prunes_huge_tool_result() {
    let plugin = ContextManagerPlugin::default();
    let long_lines = (0..1_200)
        .map(|i| format!("line-{i:04}: 工作区日志与状态快照内容"))
        .collect::<Vec<_>>()
        .join("\n");

    let history = vec![
        stored(0, user_text("第一轮稳定问题")),
        stored(1, asst_text("第一轮稳定回复")),
        stored(2, user_text("第二轮读取大文件")),
        stored(3, asst_tool("call_big", "read", "logs/app.log")),
        stored(4, tool_res("call_big", &long_lines)),
    ];

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: history.clone(),
            tools: sample_tools(),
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
        .expect("微裁剪成功");

    assert!(prepared.telemetry.applied_micro_prune);
    assert!(!prepared.telemetry.applied_hard_truncate);
    // 早期前缀必须逐字节原样保留（前缀缓存稳定）。
    assert_eq!(prepared.messages[0], history[0].message);
    assert_eq!(prepared.messages[1], history[1].message);
    let ContentBlock::ToolResult { content, .. } = &prepared.messages[4].content[0] else {
        panic!("应保留 ToolResult");
    };
    let ToolResultContent::Text(pruned) = &content[0] else {
        panic!("应保留 ToolResult Text");
    };
    assert!(pruned.starts_with("line-0000"));
    assert!(pruned.ends_with("工作区日志与状态快照内容"));
    assert!(pruned.contains(MICRO_PRUNE_NOTICE_MARKER));
    assert!(pruned.contains("read(logs/app.log)"));
    assert!(pruned.contains("1200 行"));
}

#[test]
fn layer1_micro_prune_protects_latest_step_tool_result_within_32kib_while_pruning_older_steps() {
    let plugin = ContextManagerPlugin::default();
    // ~9,000 tokens / ~13.5 KiB（小于 32 KiB 与 12k tokens，但大于小窗口 input_budget / 3 ≈ 7,600 tokens）
    let mid_cjk = "中".repeat(4_500);
    assert!(mid_cjk.len() < 32 * 1024);

    let history = vec![
        stored(0, user_text("检查历史与最新文件")),
        stored(1, asst_tool("old_call", "grep", "src")),
        stored(2, tool_res("old_call", &mid_cjk)),
        stored(3, asst_tool("new_call", "read", "src/lib.rs")),
        stored(4, tool_res("new_call", &mid_cjk)),
    ];

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(28_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("小窗口保护成功");

    assert!(prepared.telemetry.applied_micro_prune);
    let ContentBlock::ToolResult { content: old_c, .. } = &prepared.messages[2].content[0] else {
        panic!("应保留旧 ToolResult");
    };
    let ToolResultContent::Text(old_text) = &old_c[0] else {
        panic!("应保留旧文本");
    };
    assert!(
        old_text.contains(MICRO_PRUNE_NOTICE_MARKER),
        "旧步 ToolResult 超 input_budget/3 应软裁剪"
    );

    let ContentBlock::ToolResult { content: new_c, .. } = &prepared.messages[4].content[0] else {
        panic!("应保留新 ToolResult");
    };
    let ToolResultContent::Text(new_text) = &new_c[0] else {
        panic!("应保留新文本");
    };
    assert_eq!(
        new_text, &mid_cjk,
        "当前步新返回的 <=32KiB/12k tokens 结果不得被二次裁剪为 4 KiB"
    );
}

#[test]
fn layer2_compact_splits_turns_merges_inventory_disables_tools_and_supports_short_manual() {
    let plugin = ContextManagerPlugin::default();
    let provider = CaptureProvider::ok(
        "## 当前目标与约束\n持续迭代\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
    );

    let prev_cp = CompactionRecord {
        id: "cmp-prev".into(),
        session_id: "s1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "前序摘要".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Auto,
            model: None,
            tokens_before: 1000,
            tokens_after: 200,
            usage: None,
            cost_micro_usd: None,
            read_files: vec!["a.rs".into(), "b.rs".into()],
            modified_files: vec!["m0.rs".into()],
            focus_prompt: None,
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 1,
    };

    // 1. Manual 短会话 >= 2 轮（总 token 远小于 keep_recent），至少保留最新 1 轮并把 b.rs 升级到 modified
    let history = vec![
        stored(0, user_text("t0")),
        stored(1, asst_text("a0")),
        stored(2, user_text("t1")),
        stored(3, asst_tool("c1", "read", "c.rs")),
        stored(4, tool_res("c1", "c contents")),
        stored(5, asst_tool("c2", "edit", "b.rs")),
        stored(6, tool_res("c2", "edited b")),
        stored(7, asst_tool("c3", "grep", "d.rs")),
        stored(8, tool_res("c3", "matched d")),
        stored(9, user_text("t2 最新保留轮")),
        stored(10, asst_text("a2")),
    ];

    let expected_system = SystemPrompt {
        static_blocks: vec!["L0-sys".into()],
        session_blocks: vec!["L1-preset".into()],
        cache_key: Some("k".into()),
    };
    let expected_reasoning = Some(agent_core::ReasoningConfig {
        effort: agent_core::ReasoningEffort::High,
    });
    let expected_cache_policy = agent_core::PromptCachePolicy::enabled_extended();

    let record = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(expected_system.clone()),
            history: history.clone(),
            tools: sample_tools(),
            latest_compaction: Some(prev_cp.clone()),
            max_context_tokens: Some(200_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Manual,
            focus_prompt: Some("保留 API 契约".into()),
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: expected_reasoning.clone(),
            cache_policy: expected_cache_policy,
        },
        provider.as_ref(),
        CancelSource::new().token(),
    ))
    .expect("compact ok")
    .expect("Manual 短会话 >= 2 轮必须切出记录");

    record.validate().expect("满足 CompactionRecord 不变量");
    assert_eq!(record.anchor_turn_seq, 2);
    assert_eq!(record.source_max_seq, 8);
    assert_eq!(record.first_kept_seq, 9);
    assert_eq!(record.details.modified_files, vec!["b.rs", "m0.rs"]);
    assert_eq!(record.details.read_files, vec!["a.rs", "c.rs", "d.rs"]);
    assert_eq!(
        record.details.focus_prompt.as_deref(),
        Some("保留 API 契约")
    );

    // Forked Cache-Preserving Compaction 主路径：原样复用主对话的 system、tools、reasoning、cache_policy 与完整前缀消息
    let reqs = provider.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].system.as_ref(), Some(&expected_system));
    assert_eq!(reqs[0].tools, sample_tools());
    assert_eq!(reqs[0].reasoning, expected_reasoning);
    assert_eq!(reqs[0].cache_policy, expected_cache_policy);
    assert!(
        reqs[0].messages.len() >= 2,
        "Forked 压缩须复用完整历史前缀并在末尾追加摘要指令"
    );
    assert!(record.details.tokens_before > record.details.tokens_after);
    let req_json = serde_json::to_string(&reqs[0]).expect("serialize");
    assert!(req_json.contains("前序摘要"));
    assert!(req_json.contains("保留 API 契约"));

    // 2. Auto 在相同短会话 (< keep_recent) 返回 Ok(None)
    let auto_none = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: Some(prev_cp),
            max_context_tokens: Some(200_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Auto,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        },
        provider.as_ref(),
        CancelSource::new().token(),
    ))
    .expect("Auto short ok");
    assert_eq!(auto_none, None);
}

#[test]
fn layer2_single_huge_turn_cuts_at_atomic_tool_group_and_never_splits_tool_pairs() {
    let plugin = ContextManagerPlugin::default();
    let provider = CaptureProvider::ok("summary text");
    let big = "大块工具结果内容".repeat(250); // 4000 tokens
    let history = vec![
        stored(0, user_text("单轮超长调试任务")),
        stored(1, asst_tool("g1", "file_read", "f1.rs")),
        stored(2, tool_res("g1", &big)),
        stored(3, asst_tool("g2", "file_read", "f2.rs")),
        stored(4, tool_res("g2", &big)),
        stored(5, asst_tool("g3", "file_read", "f3.rs")),
        stored(6, tool_res("g3", &big)),
    ];

    // window = 20_000 -> keep_recent = 3_000 -> g3(4000 tokens) 已满足 keep_recent，应切在 seq=5，保留 [5, 6]
    let rec = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: None,
            max_context_tokens: Some(20_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Auto,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        },
        provider.as_ref(),
        CancelSource::new().token(),
    ))
    .expect("single turn atomic cut")
    .expect("产出检查点");

    assert_eq!(rec.anchor_turn_seq, 0);
    assert_eq!(rec.source_max_seq, 4);
    assert_eq!(
        rec.first_kept_seq, 5,
        "不得拆散 [ToolUse(g3), ToolResult(g3)]"
    );
}

#[test]
fn layer2_compact_respects_cancel_and_pretruncates_giant_transcript() {
    let plugin = ContextManagerPlugin::default();

    // 1. 取消即时中断摘要调用
    let hang_provider = CaptureProvider::hanging();
    let cancel = CancelSource::new();
    cancel.cancel();
    let err = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                stored(0, user_text("u0")),
                stored(1, asst_text("a0")),
                stored(2, user_text("u1")),
            ],
            tools: Vec::new(),
            latest_compaction: None,
            max_context_tokens: Some(200_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Manual,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        },
        hang_provider.as_ref(),
        cancel.token(),
    ))
    .expect_err("取消必须返回 Cancelled");
    assert!(matches!(err, CoreError::Cancelled));

    // 2. 摘要入参受小窗口预截断，防摘要自身超窗
    let ok_provider = CaptureProvider::ok("compact summary");
    let huge = "abc ".repeat(5_000);
    let rec = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                stored(0, user_text(&huge)),
                stored(1, asst_text(&huge)),
                stored(2, user_text("tail turn")),
            ],
            tools: Vec::new(),
            latest_compaction: None,
            max_context_tokens: Some(2_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::OverflowRecovery,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::enabled_extended(),
        },
        ok_provider.as_ref(),
        CancelSource::new().token(),
    ))
    .expect("预截断后摘要调用成功")
    .expect("产出检查点");
    assert_eq!(rec.summary_text, "compact summary");
    let sent = &ok_provider.requests()[0];
    assert_eq!(
        sent.cache_policy,
        agent_core::PromptCachePolicy::Disabled,
        "OverflowRecovery 走一次性 transcript 兜底必须禁用缓存避免 1.25x 写溢价"
    );
    assert!(sent.tools.is_empty());
    assert_eq!(sent.reasoning, None);
    assert!(estimate_request_tokens(sent.system.as_ref(), &sent.tools, &sent.messages) <= 1_500);
}

#[test]
fn layer0_exact_plus_delta_exceeding_input_budget_tightens_and_triggers_layer3() {
    let plugin = ContextManagerPlugin::default();
    let old_turn_u = stored(0, user_text(&"old ".repeat(200)));
    let old_turn_a = stored(1, asst_text(&"ans ".repeat(200)));
    let kept_u = stored(2, user_text("keep tail turn"));
    let history = vec![old_turn_u, old_turn_a, kept_u.clone()];

    // 离线总估算 ~ 430 <= input_budget (900 @ window=1200)，但 ExactPlusDelta 为 950 + 50 + delta(10) = 1010 > 900。
    let offline_all = estimate_request_tokens(
        None,
        &[],
        &history
            .iter()
            .map(|m| m.message.clone())
            .collect::<Vec<_>>(),
    );
    assert!(offline_all <= 900);

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 1,
                input_tokens: 950,
                output_tokens: 50,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(1_200),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("收紧预算后第 3 层裁剪成功");

    assert!(prepared.telemetry.applied_hard_truncate);
    assert_eq!(
        prepared.telemetry.usage_source,
        ContextUsageSource::Estimated
    );
    assert_eq!(prepared.messages, vec![kept_u.message]);
    let expected_used = estimate_request_tokens(None, &[], &prepared.messages);
    assert_eq!(prepared.telemetry.used_tokens, expected_used);
    assert!(expected_used <= offline_all.saturating_sub(110));
}

#[test]
fn layer2_compact_cancels_mid_async_stream_wait_and_pending_stream_future() {
    struct CancelOnFirstPollProvider {
        cancel_source: CancelSource,
        hang_in_stream_future: bool,
    }
    impl ModelProvider for CancelOnFirstPollProvider {
        fn id(&self) -> &str {
            "cancel-on-poll"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            _request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            let cancel_source = self.cancel_source.clone();
            if self.hang_in_stream_future {
                let mut cancelled_once = false;
                return Box::pin(std::future::poll_fn(move |cx| {
                    if !cancelled_once {
                        cancelled_once = true;
                        cancel_source.cancel();
                        cx.waker().wake_by_ref();
                    }
                    Poll::Pending
                }));
            }
            struct PendingAfterStartStream {
                emitted_start: bool,
                cancel_source: CancelSource,
            }
            impl Stream for PendingAfterStartStream {
                type Item = Result<ModelStreamEvent, CoreError>;
                fn poll_next(
                    mut self: Pin<&mut Self>,
                    cx: &mut TaskContext<'_>,
                ) -> Poll<Option<Self::Item>> {
                    if !self.emitted_start {
                        self.emitted_start = true;
                        return Poll::Ready(Some(Ok(ModelStreamEvent::MessageStart {
                            response_id: Some("r1".into()),
                            model: Some("claude-sonnet-4-5".into()),
                            usage: None,
                        })));
                    }
                    self.cancel_source.cancel();
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            }
            Box::pin(std::future::ready(Ok(Box::pin(PendingAfterStartStream {
                emitted_start: false,
                cancel_source,
            }) as ModelStream)))
        }
    }

    let plugin = ContextManagerPlugin::default();
    let req = CompactionRequest {
        session_id: "s1".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        system: None,
        history: vec![
            stored(0, user_text("u0")),
            stored(1, asst_text("a0")),
            stored(2, user_text("u1")),
        ],
        tools: Vec::new(),
        latest_compaction: None,
        max_context_tokens: Some(200_000),
        max_output_tokens: None,
        trigger_kind: CompactionTriggerKind::Manual,
        focus_prompt: None,
        extra_instructions: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: Default::default(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    for hang_in_stream_future in [true, false] {
        let cancel_source = CancelSource::new();
        let provider = CancelOnFirstPollProvider {
            cancel_source: cancel_source.clone(),
            hang_in_stream_future,
        };
        let err = block_on(plugin.compact(req.clone(), &provider, cancel_source.token()))
            .expect_err("异步等待期间取消必须立即返回 Cancelled");
        assert!(matches!(err, CoreError::Cancelled));
    }
}

#[test]
fn layer0_distinguishes_exact_from_delta_deducts_reasoning_and_tracks_known_window() {
    let plugin = ContextManagerPlugin::default();
    let idle_history = vec![stored(0, user_text("hello")), stored(1, asst_text("world"))];

    // 1. 静止态零 delta：扣除不回传的 reasoning_tokens，标记为纯权威 Exact 且窗口已知。
    let exact = plugin
        .prepare_sync(ContextInput {
            session_id: "s-exact".into(),
            protocol: ProtocolKind::OpenAiResponses,
            model: "gpt-4o".into(),
            system: None,
            history: idle_history.clone(),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 1,
                input_tokens: 10_000,
                output_tokens: 3_000,
                reasoning_tokens: 2_400,
            }),
            max_context_tokens: Some(128_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("Exact 准备成功");
    assert_eq!(exact.telemetry.usage_source, ContextUsageSource::Exact);
    assert_eq!(exact.telemetry.used_tokens, 10_600);
    assert!(exact.telemetry.window_tokens_known);

    // 2. reasoning_tokens > output_tokens 时饱和归零且不发生下溢；兜底窗口标记 window_tokens_known = false。
    let saturated = plugin
        .prepare_sync(ContextInput {
            session_id: "s-sat".into(),
            protocol: ProtocolKind::OpenAiChatCompletions,
            model: "custom-unknown-model".into(),
            system: None,
            history: idle_history.clone(),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 1,
                input_tokens: 10_000,
                output_tokens: 300,
                reasoning_tokens: 900,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(false),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("饱和扣减成功");
    assert_eq!(saturated.telemetry.usage_source, ContextUsageSource::Exact);
    assert_eq!(saturated.telemetry.used_tokens, 10_000);
    assert!(!saturated.telemetry.window_tokens_known);

    // 3. 追加未送模消息（seq > through_seq）必须降级为 ExactPlusDelta 并累加估算 delta。
    let mut with_delta = idle_history.clone();
    let new_user = stored(2, user_text("follow up question"));
    with_delta.push(new_user.clone());
    let delta = plugin
        .prepare_sync(ContextInput {
            session_id: "s-delta".into(),
            protocol: ProtocolKind::OpenAiResponses,
            model: "gpt-4o".into(),
            system: None,
            history: with_delta,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 1,
                input_tokens: 10_000,
                output_tokens: 3_000,
                reasoning_tokens: 2_400,
            }),
            max_context_tokens: Some(128_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("ExactPlusDelta 准备成功");
    assert_eq!(
        delta.telemetry.usage_source,
        ContextUsageSource::ExactPlusDelta
    );
    assert_eq!(
        delta.telemetry.used_tokens,
        10_600 + estimate_message_tokens(&new_user.message)
    );

    // 4. 锚点序号不存在于清洗后历史（如回退或孤立消息被清洗）时，必须退化为 Estimated。
    let dangling = plugin
        .prepare_sync(ContextInput {
            session_id: "s-dangling".into(),
            protocol: ProtocolKind::OpenAiResponses,
            model: "gpt-4o".into(),
            system: None,
            history: idle_history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 99,
                input_tokens: 10_000,
                output_tokens: 300,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(128_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("悬空锚点准备成功");
    assert_eq!(
        dangling.telemetry.usage_source,
        ContextUsageSource::Estimated
    );
}

#[test]
fn layer0_small_window_micro_prune_downgrades_exact_to_exact_plus_delta() {
    let plugin = ContextManagerPlugin::default();
    // ~9,000 tokens（超过 28k 窗口的 input_budget / 3 ≈ 7,626 tokens，但小于默认 12k 软上限）。
    let huge_tool_output = "中".repeat(4_500);
    let micro_history = vec![
        stored(0, user_text("run")),
        stored(
            1,
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call-1".into(),
                    name: "read".into(),
                    input: serde_json::json!({"path": "a.txt"}),
                }],
            },
        ),
        stored(
            2,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call-1".into(),
                    content: vec![ToolResultContent::Text(huge_tool_output)],
                    is_error: false,
                }],
            },
        ),
        stored(3, asst_text("done")),
    ];
    let pruned_small_window = plugin
        .prepare_sync(ContextInput {
            session_id: "s-small-prune".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: micro_history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 10_000,
                output_tokens: 100,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(28_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("小窗微裁剪准备成功");
    assert!(pruned_small_window.telemetry.applied_micro_prune);
    assert_eq!(
        pruned_small_window.telemetry.usage_source,
        ContextUsageSource::ExactPlusDelta
    );

    // 常规大窗（200k，input_budget / 3 > 12k 软上限）下超 32 KiB / 12k tokens 的 ToolResult 触发第 1 层微裁剪，
    // 但由于软上限与锚定步一致且无新增消息，仍应保持纯权威 Exact。
    let giant_tool_output = "大".repeat(14_000);
    let large_micro_history = vec![
        stored(0, user_text("run large")),
        stored(
            1,
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call-big".into(),
                    name: "read".into(),
                    input: serde_json::json!({"path": "big.log"}),
                }],
            },
        ),
        stored(
            2,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call-big".into(),
                    content: vec![ToolResultContent::Text(giant_tool_output)],
                    is_error: false,
                }],
            },
        ),
        stored(3, asst_text("done")),
    ];
    let pruned_large_window = plugin
        .prepare_sync(ContextInput {
            session_id: "s-large-prune".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: large_micro_history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 18_000,
                output_tokens: 200,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("大窗微裁剪准备成功");
    assert!(pruned_large_window.telemetry.applied_micro_prune);
    assert_eq!(
        pruned_large_window.telemetry.usage_source,
        ContextUsageSource::Exact
    );
    assert!(
        pruned_large_window.telemetry.window_tokens_known,
        "window_tokens_known 为 None 且显式给出 max_context_tokens 时应推导为 true"
    );

    // window_tokens_known 为 None 且未提供 max_context_tokens（回退配置默认窗口）时，应推导为 false。
    let inferred_unknown_window = plugin
        .prepare_sync(ContextInput {
            session_id: "s-default-window".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "custom".into(),
            system: None,
            history: vec![stored(0, user_text("hi")), stored(1, asst_text("ok"))],
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: None,
            window_tokens_known: None,
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("默认窗口准备成功");
    assert!(
        !inferred_unknown_window.telemetry.window_tokens_known,
        "window_tokens_known 与 max_context_tokens 均为 None 时应推导为 false"
    );
}

#[test]
fn layer2_compact_formats_image_ref_markers_and_prompts_retention() {
    let plugin = ContextManagerPlugin::default();
    let provider = CaptureProvider::ok(
        "## 当前目标与约束\n分析 [Image 1]\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
    );
    let history = vec![
        stored(
            0,
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        sha256: "1".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 0,
                        width: 0,
                        height: 0,
                    },
                    ContentBlock::ImageRef {
                        sha256: "2".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 0,
                        width: 0,
                        height: 0,
                    },
                    ContentBlock::Text {
                        text: "帮我排查这个报错".into(),
                    },
                ],
            },
        ),
        stored(1, asst_text("这是权限报错")),
        stored(
            2,
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        sha256: "3".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 0,
                        width: 0,
                        height: 0,
                    },
                    ContentBlock::Text {
                        text: "再看这一张".into(),
                    },
                ],
            },
        ),
        stored(3, asst_text("第二轮分析")),
        stored(4, user_text("最新问题")),
        stored(5, asst_text("最新回答")),
    ];

    let record = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s-img".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: None,
            max_context_tokens: Some(200_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Manual,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: None,
            cache_policy: agent_core::PromptCachePolicy::default(),
        },
        provider.as_ref(),
        CancelSource::new().token(),
    ))
    .expect("compact ok")
    .expect("应生成摘要记录");

    assert_eq!(record.anchor_turn_seq, 2);
    let reqs = provider.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].cache_policy,
        agent_core::PromptCachePolicy::Disabled,
        "含未水化 ImageRef 自动降级 transcript 兜底并禁用缓存写入"
    );
    let system_prompt = reqs[0]
        .system
        .as_ref()
        .map(SystemPrompt::flatten_text)
        .unwrap_or_default();
    assert!(
        !system_prompt.contains("[Image #N | filename]") && !system_prompt.contains("回注"),
        "摘要系统提示词不应包含跨轮 #N 回注与文件名指令: {system_prompt}"
    );
    let req_json = serde_json::to_string(&reqs[0]).expect("serialize");
    assert!(
        req_json.contains("[Image 1]") && req_json.contains("[Image 2]"),
        "transcript 必须包含单条消息 1-based 图片锚点标记: {req_json}"
    );
    assert!(
        !req_json.contains("[Image #") && !req_json.contains(&"1".repeat(64)),
        "transcript 不得再包含旧的 #seq_no 或透出 sha256: {req_json}"
    );
    assert!(
        req_json.contains("[seq:2 User] [Image 1]"),
        "第 2 条用户消息必须重新从 [Image 1] 开始编号: {req_json}"
    );
}

fn sample_six_module_compaction() -> CompactionRecord {
    CompactionRecord {
        id: "cmp-six".into(),
        session_id: "s-six".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "前序工作区分析与架构摘要".repeat(8),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 10_000,
            tokens_after: 800,
            usage: None,
            cost_micro_usd: None,
            read_files: vec!["src/app.rs".into()],
            modified_files: vec![],
            focus_prompt: None,
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 1_000,
    }
}

#[test]
fn layer0_exact_tracks_six_module_breakdown_and_ignores_plain_summary_tag() {
    let plugin = ContextManagerPlugin::default();
    let cp = sample_six_module_compaction();

    let history = vec![
        stored(
            2,
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "检查截图中的日志错误".into(),
                    },
                    ContentBlock::ImageRef {
                        sha256: "4".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 0,
                        width: 0,
                        height: 0,
                    },
                ],
            },
        ),
        stored(3, asst_tool("call_read", "read", "src/app.rs")),
        stored(4, tool_res("call_read", &"log line\n".repeat(40))),
        stored(5, asst_text("已经定位到空指针问题。")),
    ];

    // 1. Exact 态：system 为 None => system_tokens 必须恒为 0，其余 5 项均 > 0 且总和等于 exact 总量。
    let exact = plugin
        .prepare_sync(ContextInput {
            session_id: "s-six".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: sample_tools(),
            latest_compaction: Some(cp),
            last_usage: Some(LastStepUsage {
                through_seq: 5,
                input_tokens: 18_000,
                output_tokens: 1_200,
                reasoning_tokens: 200,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("exact 准备成功");

    assert_eq!(exact.telemetry.usage_source, ContextUsageSource::Exact);
    assert_eq!(exact.telemetry.used_tokens, 19_000);
    let bd = exact.telemetry.breakdown;
    assert_eq!(bd.total(), 19_000);
    assert_eq!(bd.system_tokens, 0);
    assert!(bd.tools_tokens > 0);
    assert!(bd.summary_tokens > 0);
    assert!(bd.conversation_tokens > 0);
    assert!(bd.tool_io_tokens > 0);
    assert!(bd.media_tokens > 0);

    // 2. 用户手打 <conversation_summary> 文本且无 latest_compaction 时，绝不误判为 summary_tokens。
    let fake_summary = plugin
        .prepare_sync(ContextInput {
            session_id: "s-fake".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![stored(
                0,
                user_text("<conversation_summary>用户手打文本</conversation_summary>"),
            )],
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("fake summary");
    assert_eq!(fake_summary.telemetry.breakdown.summary_tokens, 0);
    assert_eq!(
        fake_summary.telemetry.breakdown.conversation_tokens,
        fake_summary.telemetry.used_tokens
    );
}

#[test]
fn layer3_hard_truncate_updates_summary_breakdown_on_drop_and_keep() {
    let plugin = ContextManagerPlugin::default();
    let cp = sample_six_module_compaction();

    // 1. 第 3 层硬裁剪丢弃首轮摘要锚点后，summary_tokens 必须归零。
    let hard_drop_summary = plugin
        .prepare_sync(ContextInput {
            session_id: "s-drop-summary".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                stored(2, user_text(&"早期保留轮次内容".repeat(200))),
                stored(3, asst_text("收到")),
                stored(4, user_text("末轮短问")),
            ],
            tools: Vec::new(),
            latest_compaction: Some(cp.clone()),
            last_usage: None,
            max_context_tokens: Some(600),
            window_tokens_known: Some(true),
            max_output_tokens: Some(64),
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("硬裁剪丢弃摘要应成功");
    assert!(hard_drop_summary.telemetry.applied_hard_truncate);
    assert_eq!(hard_drop_summary.telemetry.breakdown.summary_tokens, 0);
    assert_eq!(
        hard_drop_summary.telemetry.breakdown.total(),
        hard_drop_summary.telemetry.used_tokens
    );

    // 2. 仅剩摘要轮自身（无后续历史）且触发硬裁剪截断时，仍识别为 summary_tokens > 0。
    let hard_keep_only_summary = plugin
        .prepare_sync(ContextInput {
            session_id: "s-keep-summary".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: Vec::new(),
            tools: Vec::new(),
            latest_compaction: Some(CompactionRecord {
                summary_text: "超长压缩摘要正文".repeat(300),
                ..cp
            }),
            last_usage: None,
            max_context_tokens: Some(500),
            window_tokens_known: Some(true),
            max_output_tokens: Some(64),
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("仅剩摘要触发截断应成功");
    assert!(hard_keep_only_summary.telemetry.applied_hard_truncate);
    assert!(hard_keep_only_summary.telemetry.breakdown.summary_tokens > 0);
    assert_eq!(
        hard_keep_only_summary
            .telemetry
            .breakdown
            .conversation_tokens,
        0
    );
    assert_eq!(
        hard_keep_only_summary.telemetry.breakdown.total(),
        hard_keep_only_summary.telemetry.used_tokens
    );
}

#[test]
fn observe_step_usage_emits_exact_six_module_telemetry_and_preserves_unpaired_tool_use() {
    let plugin = ContextManagerPlugin::default();
    let cp = sample_six_module_compaction();
    let tool_def = ToolDefinition {
        name: "file_read".into(),
        description: "读取文件".into(),
        input_schema: json!({"type": "object"}),
        strict: None,
    };

    // 1. 常规工具步：历史含压缩检查点与用户提问，本步返回未配对 ToolUse + 正文 + reasoning_tokens，
    //    必须扣除 reasoning_tokens 并保留 ToolUse 归入 tool_io_tokens、摘要归入 summary_tokens。
    let assistant_tool_msg = Message {
        role: Role::Assistant,
        content: vec![
            ContentBlock::Text {
                text: "先查看配置文件内容".into(),
            },
            ContentBlock::ToolUse {
                id: "call-post-1".into(),
                name: "file_read".into(),
                input: json!({"path": "Cargo.toml"}),
            },
        ],
    };
    let observed = plugin
        .observe_step_usage(PostModelContextInput {
            session_id: "s-post-exact".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(SystemPrompt::from_plain("你是严谨的工程师")),
            history: vec![stored(2, user_text("帮我看看 Cargo.toml"))],
            tools: vec![tool_def.clone()],
            latest_compaction: Some(cp),
            assistant_message: assistant_tool_msg,
            usage: TokenUsage {
                input_tokens: 10_000,
                output_tokens: 1_200,
                reasoning_tokens: Some(400),
                ..Default::default()
            },
            max_context_tokens: Some(100_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: Some(true),
            auto_compact_threshold_percent: Some(80),
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("合法权威用量必须返回 Exact 步末遥测");
    assert_eq!(observed.usage_source, ContextUsageSource::Exact);
    assert_eq!(observed.used_tokens, 10_800, "10_000 + (1_200 - 400)");
    assert_eq!(observed.breakdown.total(), 10_800);
    assert!(observed.breakdown.system_tokens > 0);
    assert!(observed.breakdown.tools_tokens > 0);
    assert!(observed.breakdown.summary_tokens > 0);
    assert!(observed.breakdown.conversation_tokens > 0);
    assert!(
        observed.breakdown.tool_io_tokens > 0,
        "尚未配对 ToolResult 的 ToolUse 必须保留并计入 tool_io_tokens"
    );
    assert_eq!(observed.breakdown.media_tokens, 0);
    assert!(observed.window_tokens_known);
    assert!(!observed.applied_hard_truncate);
    assert!(!observed.compaction_recommended);

    // 2. reasoning_tokens > output_tokens 时饱和扣减不发生下溢，且未知窗口标志透传为 false。
    let saturated = plugin
        .observe_step_usage(PostModelContextInput {
            session_id: "s-post-sat".into(),
            protocol: ProtocolKind::OpenAiChatCompletions,
            model: "custom-local".into(),
            system: None,
            history: vec![stored(0, user_text("hi"))],
            tools: Vec::new(),
            latest_compaction: None,
            assistant_message: asst_text("hello"),
            usage: TokenUsage {
                input_tokens: 5_000,
                output_tokens: 200,
                reasoning_tokens: Some(500),
                ..Default::default()
            },
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(false),
            max_output_tokens: None,
            auto_compact_enabled: Some(false),
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("饱和扣减后仍应返回 Exact");
    assert_eq!(saturated.used_tokens, 5_000);
    assert_eq!(saturated.breakdown.total(), 5_000);
    assert!(!saturated.window_tokens_known);
}

#[test]
fn observe_step_usage_sets_compaction_recommended_and_strips_empty_assistant_blocks() {
    let plugin = ContextManagerPlugin::default();

    // 高水位达自动压缩阈值时按 auto_compact_enabled 正确设置 compaction_recommended，
    // 且纯图用户轮次下助手空 Text / 空 Thinking 块被剥离，不污染 conversation_tokens。
    let image_only_user = stored(
        0,
        Message {
            role: Role::User,
            content: vec![ContentBlock::ImageRef {
                sha256: "5".repeat(64),
                media_type: "image/png".into(),
                byte_size: 0,
                width: 0,
                height: 0,
            }],
        },
    );
    let empty_text_and_tool_assistant = Message {
        role: Role::Assistant,
        content: vec![
            ContentBlock::Text {
                text: String::new(),
            },
            ContentBlock::Thinking {
                text: String::new(),
                opaque: None,
            },
            ContentBlock::ToolUse {
                id: "call-img".into(),
                name: "file_read".into(),
                input: json!({"path": "a.rs"}),
            },
        ],
    };
    let make_high_water_input = |auto_compact_enabled: bool| PostModelContextInput {
        session_id: "s-post-high".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        system: None,
        history: vec![image_only_user.clone()],
        tools: Vec::new(),
        latest_compaction: None,
        assistant_message: empty_text_and_tool_assistant.clone(),
        usage: TokenUsage {
            input_tokens: 72_000,
            output_tokens: 8_000,
            ..Default::default()
        },
        max_context_tokens: Some(100_000),
        window_tokens_known: Some(true),
        max_output_tokens: None,
        auto_compact_enabled: Some(auto_compact_enabled),
        auto_compact_threshold_percent: Some(75),
        active_skill_ids: Vec::new(),
        authorized_skill_contents: Default::default(),
    };
    let high_enabled = plugin
        .observe_step_usage(make_high_water_input(true))
        .expect("高水位应返回 Exact");
    assert!(
        high_enabled.compaction_recommended,
        "开启自动压缩且 exact_used 达阈值时 compaction_recommended 必须为 true"
    );
    assert_eq!(
        high_enabled.breakdown.conversation_tokens, 0,
        "纯图首轮叠加空 Text/空 Thinking 块不得污染 conversation_tokens"
    );
    assert!(high_enabled.breakdown.media_tokens > 0);
    assert!(high_enabled.breakdown.tool_io_tokens > 0);
    assert_eq!(high_enabled.breakdown.total(), 80_000);

    let high_disabled = plugin
        .observe_step_usage(make_high_water_input(false))
        .expect("关闭自动压缩时仍应返回 Exact");
    assert!(
        !high_disabled.compaction_recommended,
        "关闭自动压缩时 compaction_recommended 必须为 false"
    );
}

#[test]
fn observe_step_usage_returns_none_on_zero_input_invalid_window_or_tight_micro_prune() {
    let plugin = ContextManagerPlugin::default();

    // 1. input_tokens == 0 必须返回 None。
    assert!(
        plugin
            .observe_step_usage(PostModelContextInput {
                session_id: "s-zero".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: None,
                history: vec![stored(0, user_text("hi"))],
                tools: Vec::new(),
                latest_compaction: None,
                assistant_message: asst_text("ok"),
                usage: TokenUsage::default(),
                max_context_tokens: Some(100_000),
                window_tokens_known: Some(true),
                max_output_tokens: None,
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: Vec::new(),
                authorized_skill_contents: Default::default(),
            })
            .is_none(),
        "input_tokens == 0 必须返回 None"
    );

    // 2. 非法窗口预算必须返回 None。
    assert!(
        plugin
            .observe_step_usage(PostModelContextInput {
                session_id: "s-invalid-win".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: None,
                history: vec![stored(0, user_text("hi"))],
                tools: Vec::new(),
                latest_compaction: None,
                assistant_message: asst_text("ok"),
                usage: TokenUsage {
                    input_tokens: 1_000,
                    output_tokens: 100,
                    ..Default::default()
                },
                max_context_tokens: Some(0),
                window_tokens_known: Some(true),
                max_output_tokens: None,
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: Vec::new(),
                authorized_skill_contents: Default::default(),
            })
            .is_none(),
        "非法窗口预算必须返回 None"
    );

    // 3. 小窗微裁剪软上限收紧时必须与 prepare_context 保持一致，不得输出 Exact。
    let giant_tool_output = "长".repeat(14_000);
    assert!(
        plugin
            .observe_step_usage(PostModelContextInput {
                session_id: "s-tight-micro".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: None,
                history: vec![
                    stored(0, user_text("run")),
                    stored(
                        1,
                        Message {
                            role: Role::Assistant,
                            content: vec![ContentBlock::ToolUse {
                                id: "call-tight".into(),
                                name: "file_read".into(),
                                input: json!({}),
                            }],
                        },
                    ),
                    stored(
                        2,
                        Message {
                            role: Role::Tool,
                            content: vec![ContentBlock::ToolResult {
                                tool_use_id: "call-tight".into(),
                                content: vec![ToolResultContent::Text(giant_tool_output)],
                                is_error: false,
                            }],
                        },
                    ),
                ],
                tools: Vec::new(),
                latest_compaction: None,
                assistant_message: asst_text("已处理"),
                usage: TokenUsage {
                    input_tokens: 4_000,
                    output_tokens: 100,
                    ..Default::default()
                },
                // 极小窗口导致 input_budget / 3 < micro_prune_soft_cap_tokens(12_000)
                max_context_tokens: Some(24_000),
                window_tokens_known: Some(true),
                max_output_tokens: Some(1_024),
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: Vec::new(),
                authorized_skill_contents: Default::default(),
            })
            .is_none(),
        "小窗微裁剪软上限收紧时必须与 prepare_context 保持一致，不得输出 Exact"
    );
}

#[test]
fn layer1_micro_prune_collapses_older_tool_images_keeps_latest_step_and_user_images() {
    let plugin = ContextManagerPlugin::default();
    let history = vec![
        stored(
            0,
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "分析这两张截图".into(),
                    },
                    ContentBlock::Image {
                        source: ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "USERIMG".into(),
                        },
                    },
                    ContentBlock::ImageRef {
                        sha256: "6".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 0,
                        width: 0,
                        height: 0,
                    },
                ],
            },
        ),
        stored(1, asst_tool("c-old", "read", "old.png")),
        stored(
            2,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-old".into(),
                    content: vec![
                        ToolResultContent::Text("[image old.png 800x600 1024B]".into()),
                        ToolResultContent::Image(ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "OLDTOOLIMG".into(),
                        }),
                        ToolResultContent::Image(ImageSource::Url {
                            url: format!("https://example.invalid/{}.png", "x".repeat(400)),
                        }),
                    ],
                    is_error: false,
                }],
            },
        ),
        stored(3, asst_tool("c-new", "read", "new.png")),
        stored(
            4,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-new".into(),
                    content: vec![
                        ToolResultContent::Text("[image new.png 640x480 2048B]".into()),
                        ToolResultContent::Image(ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "NEWTOOLIMG".into(),
                        }),
                    ],
                    is_error: false,
                }],
            },
        ),
    ];

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s-img-prune".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("微裁剪旧步工具图成功");

    assert!(prepared.telemetry.applied_micro_prune);
    // 用户图与 ImageRef 均原样保留
    assert!(matches!(
        &prepared.messages[0].content[1],
        ContentBlock::Image { .. }
    ));
    assert!(matches!(
        &prepared.messages[0].content[2],
        ContentBlock::ImageRef { .. }
    ));

    // 更早步工具图（含 Base64 与超长 Url）被折叠为轻量来源占位，Token 从 IMAGE_TOKEN_ESTIMATE(1600) 降至纯文本级别
    let ContentBlock::ToolResult {
        content: old_res, ..
    } = &prepared.messages[2].content[0]
    else {
        panic!("应保留 ToolResult");
    };
    assert_eq!(old_res.len(), 3);
    let ToolResultContent::Text(notice) = &old_res[1] else {
        panic!("旧步工具图片应被替换为文本占位: {old_res:?}");
    };
    assert!(notice.contains(MICRO_PRUNE_NOTICE_MARKER));
    assert!(notice.contains("read(old.png)"));
    assert!(notice.contains("image/png"));
    let ToolResultContent::Text(url_notice) = &old_res[2] else {
        panic!("旧步 URL 工具图片应被替换为截断占位: {old_res:?}");
    };
    assert!(url_notice.contains("url: https://example.invalid/"));
    assert!(url_notice.contains("..."));
    assert!(!url_notice.contains(&"x".repeat(200)));
    assert!(estimate_message_tokens(&prepared.messages[2]) < 1600);

    // 最新步工具图片原样保留
    let ContentBlock::ToolResult {
        content: new_res, ..
    } = &prepared.messages[4].content[0]
    else {
        panic!("最新步应保留 ToolResult");
    };
    assert!(matches!(new_res[1], ToolResultContent::Image(_)));
    assert!(estimate_message_tokens(&prepared.messages[4]) > 1600);
}

#[test]
fn layer0_waterline_invalidates_anchor_on_newly_pruned_tool_image_and_preserves_after() {
    let plugin = ContextManagerPlugin::default();
    let msg_user = stored(0, user_text("检查两张截图"));
    let msg_asst1 = stored(1, asst_tool("c-a", "read", "a.png"));
    let msg_tool1 = stored(
        2,
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "c-a".into(),
                content: vec![
                    ToolResultContent::Text("[image a.png 100x100 500B]".into()),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "IMGA".into(),
                    }),
                ],
                is_error: false,
            }],
        },
    );
    let msg_asst2 = stored(3, asst_tool("c-b", "read", "b.png"));
    let msg_tool2 = stored(
        4,
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "c-b".into(),
                content: vec![
                    ToolResultContent::Text("[image b.png 100x100 600B]".into()),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "IMGB".into(),
                    }),
                ],
                is_error: false,
            }],
        },
    );

    // 场景 1：多步工具循环中 through_seq=3 为产出 seq=3 Asst 时的锚点（当时 seq=2 处于最新步未裁剪并已计入 50_000）
    let multi_step = plugin
        .prepare_sync(ContextInput {
            session_id: "s-wl-multi".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                msg_user.clone(),
                msg_asst1.clone(),
                msg_tool1.clone(),
                msg_asst2.clone(),
                msg_tool2.clone(),
            ],
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 50_000,
                output_tokens: 100,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("多步准备成功");
    assert_eq!(
        multi_step.telemetry.usage_source,
        ContextUsageSource::Estimated,
        "seq=2 在 through_seq=3 时未裁剪、本步新裁剪，必须回退 Estimated 防止重复计费"
    );

    // 场景 2：下轮追问中 seq=3 Asst 直接给出终答后用户追问（seq=4 User），同样严格按 seq < 3 识别新失效锚点
    let msg_asst_final = stored(3, asst_text("已分析 a.png"));
    let msg_followup = stored(4, user_text("继续对比"));
    let follow_up_first = plugin
        .prepare_sync(ContextInput {
            session_id: "s-wl-followup-1".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                msg_user.clone(),
                msg_asst1.clone(),
                msg_tool1.clone(),
                msg_asst_final.clone(),
                msg_followup.clone(),
            ],
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 3,
                input_tokens: 50_000,
                output_tokens: 100,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("追问首轮准备成功");
    assert_eq!(
        follow_up_first.telemetry.usage_source,
        ContextUsageSource::Estimated
    );

    // 场景 3：再往下一轮（through_seq=5 在调用时 seq=2 已被裁剪），无新裁剪图片则保留 ExactPlusDelta
    let msg_asst5 = stored(5, asst_text("已对比"));
    let msg_followup2 = stored(6, user_text("还有别的吗"));
    let follow_up_second = plugin
        .prepare_sync(ContextInput {
            session_id: "s-wl-followup-2".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                msg_user,
                msg_asst1,
                msg_tool1,
                msg_asst_final,
                msg_followup,
                msg_asst5,
                msg_followup2,
            ],
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: Some(LastStepUsage {
                through_seq: 5,
                input_tokens: 12_000,
                output_tokens: 80,
                reasoning_tokens: 0,
            }),
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("后续轮次准备成功");
    assert_eq!(
        follow_up_second.telemetry.usage_source,
        ContextUsageSource::ExactPlusDelta
    );
}

#[test]
fn layer0_small_window_tool_image_prune_keeps_post_model_exact_without_text_cap_tightening() {
    let plugin = ContextManagerPlugin::default();
    let telemetry = plugin
        .observe_step_usage(PostModelContextInput {
            session_id: "s-small-win-img".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: vec![
                stored(0, user_text("compare")),
                stored(1, asst_tool("c-1", "read", "1.png")),
                stored(
                    2,
                    Message {
                        role: Role::Tool,
                        content: vec![ContentBlock::ToolResult {
                            tool_use_id: "c-1".into(),
                            content: vec![ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "AAAA".into(),
                            })],
                            is_error: false,
                        }],
                    },
                ),
                stored(3, asst_tool("c-2", "read", "2.png")),
                stored(
                    4,
                    Message {
                        role: Role::Tool,
                        content: vec![ContentBlock::ToolResult {
                            tool_use_id: "c-2".into(),
                            content: vec![ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "BBBB".into(),
                            })],
                            is_error: false,
                        }],
                    },
                ),
            ],
            tools: Vec::new(),
            latest_compaction: None,
            assistant_message: asst_text("done"),
            usage: TokenUsage {
                input_tokens: 5_000,
                output_tokens: 80,
                ..Default::default()
            },
            // input_budget / 3 < micro_prune_soft_cap_tokens(12_000)，但仅触发旧步图片折叠、未收紧文本软上限
            max_context_tokens: Some(24_000),
            window_tokens_known: Some(true),
            max_output_tokens: Some(1_024),
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("仅旧图折叠不触发小窗文本上限收紧，应保留步末 Exact");
    assert_eq!(telemetry.usage_source, ContextUsageSource::Exact);
    assert!(telemetry.applied_micro_prune);
}

#[test]
fn layer1_tool_image_pruning_and_media_estimate_stay_consistent_across_all_three_protocols() {
    let plugin = ContextManagerPlugin::default();
    let history = vec![
        stored(0, user_text("compare")),
        stored(1, asst_tool("c-1", "read", "1.png")),
        stored(
            2,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-1".into(),
                    content: vec![ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    })],
                    is_error: false,
                }],
            },
        ),
        stored(3, asst_tool("c-2", "read", "2.png")),
        stored(
            4,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-2".into(),
                    content: vec![ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "BBBB".into(),
                    })],
                    is_error: false,
                }],
            },
        ),
    ];

    let mut baselines = Vec::new();
    for protocol in [
        ProtocolKind::AnthropicMessages,
        ProtocolKind::OpenAiResponses,
        ProtocolKind::OpenAiChatCompletions,
    ] {
        let out = plugin
            .prepare_sync(ContextInput {
                session_id: "s-proto".into(),
                protocol,
                model: "vision-model".into(),
                system: None,
                history: history.clone(),
                tools: Vec::new(),
                latest_compaction: None,
                last_usage: None,
                max_context_tokens: Some(200_000),
                window_tokens_known: Some(true),
                max_output_tokens: None,
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: Vec::new(),
                authorized_skill_contents: Default::default(),
            })
            .expect("三协议上下文准备均应成功");
        // 旧步图片已折叠，仅剩最新步 1 张工具图片（IMAGE_TOKEN_ESTIMATE = 1600）
        assert_eq!(out.telemetry.breakdown.media_tokens, 1600);
        baselines.push((
            out.telemetry.used_tokens,
            out.telemetry.breakdown,
            out.messages.len(),
        ));
    }
    assert_eq!(baselines[0], baselines[1]);
    assert_eq!(baselines[1], baselines[2]);
}

#[test]
fn layer1_micro_prune_folds_old_tool_image_ref_and_keeps_latest_step_ref() {
    let plugin = ContextManagerPlugin::default();
    let history = vec![
        stored(0, user_text("compare")),
        stored(1, asst_tool("c-1", "read", "old.png")),
        stored(
            2,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-1".into(),
                    content: vec![ToolResultContent::ImageRef(ToolImageRef {
                        sha256: "a".repeat(64),
                        media_type: "image/png".into(),
                        width: 800,
                        height: 600,
                        byte_size: 4096,
                    })],
                    is_error: false,
                }],
            },
        ),
        stored(3, asst_tool("c-2", "browser_shot", "new.png")),
        stored(
            4,
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "c-2".into(),
                    content: vec![ToolResultContent::ImageRef(ToolImageRef {
                        sha256: "b".repeat(64),
                        media_type: "image/png".into(),
                        width: 640,
                        height: 480,
                        byte_size: 2048,
                    })],
                    is_error: false,
                }],
            },
        ),
    ];

    let out = plugin
        .prepare_sync(ContextInput {
            session_id: "s-ref-prune".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("微裁剪 ToolImageRef 应成功");
    assert!(out.telemetry.applied_micro_prune);
    assert_eq!(
        out.telemetry.breakdown.media_tokens,
        crate::estimate_image_tokens(
            640,
            480,
            ProtocolKind::AnthropicMessages,
            "claude-sonnet-4-5"
        )
    );
    assert!(matches!(
        &out.messages[2].content[0],
        ContentBlock::ToolResult { content, .. }
            if matches!(
                content.as_slice(),
                [ToolResultContent::Text(notice)]
                    if notice.contains("old.png")
                        && notice.contains("800x600")
                        && notice.contains("4096B")
            )
    ));
    assert!(matches!(
        &out.messages[4].content[0],
        ContentBlock::ToolResult { content, .. }
            if matches!(
                content.as_slice(),
                [ToolResultContent::ImageRef(ToolImageRef { sha256, .. })]
                    if sha256 == &"b".repeat(64)
            )
    ));

    // 已知 Claude 4.7+ 直接按 2576px 计费，未知模型即使携带有效尺寸也回退 IMAGE_TOKEN_ESTIMATE (1600)
    let sized_user_img = vec![stored(
        0,
        Message {
            role: Role::User,
            content: vec![ContentBlock::ImageRef {
                sha256: "7".repeat(64),
                media_type: "image/png".into(),
                byte_size: 4096,
                width: 2400,
                height: 1200,
            }],
        },
    )];
    let opus_47 = plugin
        .prepare_sync(ContextInput {
            session_id: "s-opus47".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-opus-4-7".into(),
            system: None,
            history: sized_user_img.clone(),
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("Claude 4.7+ 上下文准备应成功");
    assert_eq!(
        opus_47.telemetry.breakdown.media_tokens,
        crate::estimate_image_tokens(
            2400,
            1200,
            ProtocolKind::AnthropicMessages,
            "claude-opus-4-7"
        ) + crate::BLOCK_OVERHEAD_TOKENS
            + crate::MESSAGE_OVERHEAD_TOKENS
            + crate::REQUEST_OVERHEAD_TOKENS
    );

    let unknown_sized = plugin
        .prepare_sync(ContextInput {
            session_id: "s-unknown-img".into(),
            protocol: ProtocolKind::OpenAiChatCompletions,
            model: "custom-vision".into(),
            system: None,
            history: sized_user_img,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("未知模型上下文准备应成功");
    assert_eq!(
        unknown_sized.telemetry.breakdown.media_tokens,
        crate::IMAGE_TOKEN_ESTIMATE
            + crate::BLOCK_OVERHEAD_TOKENS
            + crate::MESSAGE_OVERHEAD_TOKENS
            + crate::REQUEST_OVERHEAD_TOKENS
    );
}

#[test]
fn layer2_forked_compaction_falls_back_to_disabled_cache_transcript_on_tool_use_and_keeps_runtime_context()
 {
    use std::sync::Mutex;

    struct TwoPhaseSummaryProvider {
        calls: Mutex<Vec<ModelRequest>>,
    }
    impl ModelProvider for TwoPhaseSummaryProvider {
        fn id(&self) -> &str {
            "two-phase"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            let mut guard = self.calls.lock().unwrap();
            let call_idx = guard.len();
            guard.push(request);
            let events = if call_idx == 0 {
                // 首次 Forked 调用模拟模型忽略禁工具提示而发出 ToolUse
                vec![
                    Ok(ModelStreamEvent::MessageStart {
                        response_id: Some("fork-1".into()),
                        model: Some("claude-sonnet-4-6".into()),
                        usage: None,
                    }),
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::ToolUse {
                            id: "t1".into(),
                            name: "read".into(),
                        },
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::ToolInputJson("{\"path\":\"a.rs\"}".into()),
                    }),
                    Ok(ModelStreamEvent::BlockStop { index: 0 }),
                    Ok(ModelStreamEvent::MessageDelta {
                        stop_reason: Some(StopReason::ToolUse),
                        usage: None,
                    }),
                    Ok(ModelStreamEvent::MessageStop),
                ]
            } else {
                // 降级兜底调用返回正常明文摘要
                vec![
                    Ok(ModelStreamEvent::MessageStart {
                        response_id: Some("fallback-2".into()),
                        model: Some("claude-sonnet-4-6".into()),
                        usage: None,
                    }),
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::Text,
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::Text("## 当前目标与约束\nfallback summary".into()),
                    }),
                    Ok(ModelStreamEvent::BlockStop { index: 0 }),
                    Ok(ModelStreamEvent::MessageDelta {
                        stop_reason: Some(StopReason::EndTurn),
                        usage: None,
                    }),
                    Ok(ModelStreamEvent::MessageStop),
                ]
            };
            Box::pin(std::future::ready(Ok(
                Box::pin(VecStream(events.into())) as ModelStream
            )))
        }
    }

    let plugin = ContextManagerPlugin::default();
    let rt_block =
        "<runtime_context>\nDate: 2026-12-15\nApproval Mode: auto_edit\n</runtime_context>";
    let history = vec![
        stored(
            0,
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "turn 0".into(),
                    },
                    ContentBlock::RuntimeContext {
                        text: rt_block.into(),
                    },
                ],
            },
        ),
        stored(1, asst_text("ans 0")),
        stored(2, user_text("turn 1")),
        stored(3, asst_text("ans 1")),
    ];

    // 1. prepare_context 保留 User 消息中的 RuntimeContext 且计入 conversation_tokens
    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s-rt".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-6".into(),
            system: Some(SystemPrompt::from_plain("L0")),
            history: history.clone(),
            tools: sample_tools(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .expect("prepare ok");
    assert_eq!(prepared.messages[0].content.len(), 2);
    assert!(matches!(
        prepared.messages[0].content[1],
        ContentBlock::RuntimeContext { .. }
    ));

    // 2. Forked 遇到 ToolUse 自动降级到 Disabled cache 的 transcript 兜底
    let provider = TwoPhaseSummaryProvider {
        calls: Mutex::new(Vec::new()),
    };
    let record = block_on(plugin.compact(
        CompactionRequest {
            session_id: "s-rt".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-6".into(),
            system: Some(SystemPrompt::from_plain("L0")),
            history,
            tools: sample_tools(),
            latest_compaction: None,
            max_context_tokens: Some(200_000),
            max_output_tokens: None,
            trigger_kind: CompactionTriggerKind::Manual,
            focus_prompt: None,
            extra_instructions: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
            reasoning: Some(agent_core::ReasoningConfig {
                effort: agent_core::ReasoningEffort::Medium,
            }),
            cache_policy: agent_core::PromptCachePolicy::enabled_extended(),
        },
        &provider,
        CancelSource::new().token(),
    ))
    .expect("降级后应成功生成摘要")
    .expect("产出检查点");

    assert!(record.summary_text.contains("fallback summary"));
    let calls = provider.calls.lock().unwrap();
    assert_eq!(calls.len(), 2, "先走 Forked 再降级至 transcript 兜底");
    assert_eq!(
        calls[0].cache_policy,
        agent_core::PromptCachePolicy::enabled_extended()
    );
    assert_eq!(calls[0].tools, sample_tools());
    assert_eq!(
        calls[0].messages[0], prepared.messages[0],
        "Forked 路径前缀须与 prepare_context 完全一致（含 RuntimeContext）"
    );
    assert_eq!(
        calls[1].cache_policy,
        agent_core::PromptCachePolicy::Disabled
    );
    assert!(calls[1].tools.is_empty());
    assert_eq!(calls[1].reasoning, None);
    let fallback_json = serde_json::to_string(&calls[1]).unwrap();
    assert!(
        !fallback_json.contains("<runtime_context>"),
        "transcript 兜底格式化时跳过 RuntimeContext 块"
    );
}

#[test]
fn layer2_forked_compaction_fallback_covers_over_budget_empty_text_error_and_stream_overflow() {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type ScriptedStep = Result<Vec<Result<ModelStreamEvent, CoreError>>, CoreError>;
    struct ScriptedFallbackProvider {
        replies: Mutex<VecDeque<ScriptedStep>>,
        calls: Mutex<Vec<ModelRequest>>,
    }
    impl ModelProvider for ScriptedFallbackProvider {
        fn id(&self) -> &str {
            "scripted-fallback"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            self.calls.lock().unwrap().push(request);
            let step = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("测试预置响应不足");
            Box::pin(async move {
                let events = step?;
                Ok(Box::pin(VecStream(events.into())) as ModelStream)
            })
        }
    }

    let ok_text_events = |text: &str, stop_reason: StopReason| -> ScriptedStep {
        Ok(vec![
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("resp".into()),
                model: Some("claude-sonnet-4-6".into()),
                usage: None,
            }),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text(text.into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(stop_reason),
                usage: None,
            }),
            Ok(ModelStreamEvent::MessageStop),
        ])
    };
    let thinking_blank_events = || -> ScriptedStep {
        Ok(vec![
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("blank".into()),
                model: Some("claude-sonnet-4-6".into()),
                usage: None,
            }),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking("internal thought".into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
            Ok(ModelStreamEvent::BlockStart {
                index: 1,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 1,
                delta: StreamBlockDelta::Text("  \n\t ".into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 1 }),
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }),
            Ok(ModelStreamEvent::MessageStop),
        ])
    };

    let plugin = ContextManagerPlugin::default();
    let base_history = vec![
        stored(0, user_text("turn 0 question")),
        stored(1, asst_text("turn 0 answer")),
        stored(2, user_text("turn 1 question")),
        stored(3, asst_text("turn 1 answer")),
    ];
    let make_req = |history: Vec<StoredMessage>,
                    window: u64,
                    trigger_kind: CompactionTriggerKind| CompactionRequest {
        session_id: "s-fb".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-6".into(),
        system: Some(SystemPrompt::from_plain("L0")),
        history,
        tools: sample_tools(),
        latest_compaction: None,
        max_context_tokens: Some(window),
        max_output_tokens: None,
        trigger_kind,
        focus_prompt: None,
        extra_instructions: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: Default::default(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::enabled_extended(),
    };

    // 1) 超 forked_input_budget 预检：不发 Forked 请求，直接走 Disabled 缓存的 <transcript>（仅 1 次调用）
    let long_history = vec![
        stored(0, user_text(&"A".repeat(12_000))),
        stored(1, asst_text(&"B".repeat(12_000))),
        stored(2, user_text("keep recent")),
        stored(3, asst_text("keep ans")),
    ];
    let over_budget_provider = ScriptedFallbackProvider {
        replies: Mutex::new(VecDeque::from([ok_text_events(
            "over-budget fallback",
            StopReason::EndTurn,
        )])),
        calls: Mutex::new(Vec::new()),
    };
    let rec1 = block_on(plugin.compact(
        make_req(long_history, 4_096, CompactionTriggerKind::Auto),
        &over_budget_provider,
        CancelSource::new().token(),
    ))
    .expect("超预算降级应成功")
    .expect("应产出检查点");
    assert!(rec1.summary_text.contains("over-budget fallback"));
    let calls1 = over_budget_provider.calls.lock().unwrap();
    assert_eq!(
        calls1.len(),
        1,
        "超预算预检应跳过 Forked，仅发起 1 次兜底请求"
    );
    assert_eq!(
        calls1[0].cache_policy,
        agent_core::PromptCachePolicy::Disabled
    );
    assert!(calls1[0].tools.is_empty());

    // 2) Forked 仅返回 Thinking + 纯空白文本 -> 降级至 Disabled 缓存兜底
    let blank_provider = ScriptedFallbackProvider {
        replies: Mutex::new(VecDeque::from([
            thinking_blank_events(),
            ok_text_events("blank fallback", StopReason::EndTurn),
        ])),
        calls: Mutex::new(Vec::new()),
    };
    let rec2 = block_on(plugin.compact(
        make_req(base_history.clone(), 200_000, CompactionTriggerKind::Manual),
        &blank_provider,
        CancelSource::new().token(),
    ))
    .expect("空白文本降级应成功")
    .expect("应产出检查点");
    assert!(rec2.summary_text.contains("blank fallback"));
    let calls2 = blank_provider.calls.lock().unwrap();
    assert_eq!(calls2.len(), 2);
    assert_eq!(
        calls2[0].cache_policy,
        agent_core::PromptCachePolicy::enabled_extended()
    );
    assert_eq!(
        calls2[1].cache_policy,
        agent_core::PromptCachePolicy::Disabled
    );
    assert!(calls2[1].tools.is_empty());

    // 3) Forked 返回 Provider ContextWindowExceeded 错误 -> 自动降级并禁用兜底缓存
    let auto_plugin = ContextManagerPlugin::new(crate::ContextManagerConfig {
        keep_recent_tokens: 1,
        ..crate::ContextManagerConfig::default()
    });
    let err_overflow_provider = ScriptedFallbackProvider {
        replies: Mutex::new(VecDeque::from([
            Err(CoreError::Provider {
                code: Some("context_length_exceeded".into()),
                message: "prompt is too long".into(),
                status_code: Some(400),
                recovery: ProviderRecoveryAction::ContextOverflow,
                retry_after_ms: None,
            }),
            ok_text_events("err-overflow fallback", StopReason::EndTurn),
        ])),
        calls: Mutex::new(Vec::new()),
    };
    let rec3 = block_on(auto_plugin.compact(
        make_req(base_history.clone(), 200_000, CompactionTriggerKind::Auto),
        &err_overflow_provider,
        CancelSource::new().token(),
    ))
    .expect("Provider 超窗错误降级应成功")
    .expect("应产出检查点");
    assert!(rec3.summary_text.contains("err-overflow fallback"));
    let calls3 = err_overflow_provider.calls.lock().unwrap();
    assert_eq!(calls3.len(), 2);
    assert_eq!(
        calls3[1].cache_policy,
        agent_core::PromptCachePolicy::Disabled
    );
    assert!(calls3[1].tools.is_empty());

    // 4) Forked 流式返回 StopReason::ContextWindowExceeded 且含部分文本 -> 禁止落盘残缺文本，必须降级兜底
    let stream_overflow_provider = ScriptedFallbackProvider {
        replies: Mutex::new(VecDeque::from([
            ok_text_events("半截截断残缺摘要", StopReason::ContextWindowExceeded),
            ok_text_events("stream-overflow fallback", StopReason::EndTurn),
        ])),
        calls: Mutex::new(Vec::new()),
    };
    let rec4 = block_on(plugin.compact(
        make_req(base_history, 200_000, CompactionTriggerKind::Manual),
        &stream_overflow_provider,
        CancelSource::new().token(),
    ))
    .expect("流式超窗降级应成功")
    .expect("应产出检查点");
    assert!(
        !rec4.summary_text.contains("半截截断残缺摘要"),
        "绝不得将 StopReason::ContextWindowExceeded 的残缺文本落盘"
    );
    assert!(rec4.summary_text.contains("stream-overflow fallback"));
    let calls4 = stream_overflow_provider.calls.lock().unwrap();
    assert_eq!(calls4.len(), 2);
    assert_eq!(
        calls4[1].cache_policy,
        agent_core::PromptCachePolicy::Disabled
    );
    assert!(calls4[1].tools.is_empty());
}

#[test]
fn summary_call_retries_transient_errors_up_to_two_times_resets_transport_and_caps_at_15s() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct RetrySummaryProvider {
        replies: Mutex<VecDeque<Result<Vec<Result<ModelStreamEvent, CoreError>>, CoreError>>>,
        calls: AtomicUsize,
        resets: AtomicUsize,
    }

    impl ModelProvider for RetrySummaryProvider {
        fn id(&self) -> &str {
            "retry-summary"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            _request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let step = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("测试预置摘要尝试不足");
            Box::pin(async move { Ok(Box::pin(VecStream(step?.into())) as ModelStream) })
        }
        fn reset_transport(&self) {
            self.resets.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct RecordingSummarySleeper {
        delays_ms: Mutex<Vec<u64>>,
    }
    impl RetrySleeper for RecordingSummarySleeper {
        fn sleep(&self, delay: Duration) -> BoxFuture<'_, ()> {
            self.delays_ms
                .lock()
                .unwrap()
                .push(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
            Box::pin(std::future::ready(()))
        }
    }

    let ok_summary = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("sum_ok".into()),
            model: Some("claude-sonnet-4-6".into()),
            usage: None,
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("## 当前目标与约束\n重试成功摘要".into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                input_tokens: Some(80),
                output_tokens: Some(20),
                ..Default::default()
            }),
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];

    let make_history = || {
        vec![
            stored(0, user_text(&"第一轮用户需求 ".repeat(40))),
            stored(1, asst_text(&"第一轮助手回复 ".repeat(40))),
            stored(2, user_text(&"第二轮继续分析 ".repeat(40))),
            stored(3, asst_text(&"第二轮助手结论 ".repeat(40))),
            stored(4, user_text("尾轮简短指令")),
        ]
    };
    let make_req = |history| CompactionRequest {
        session_id: "sess_sum_retry".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-6".into(),
        trigger_kind: CompactionTriggerKind::OverflowRecovery,
        system: None,
        history,
        tools: Vec::new(),
        latest_compaction: None,
        max_context_tokens: Some(200_000),
        max_output_tokens: Some(4_096),
        focus_prompt: None,
        extra_instructions: None,
        active_skill_ids: Vec::new(),
        authorized_skill_contents: Default::default(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    // 1. 连续 2 次瞬态失败后第 3 次成功 -> 调 3 次 stream、2 次 reset_transport、2 次 sleeper
    let sleeper = Arc::new(RecordingSummarySleeper {
        delays_ms: Mutex::new(Vec::new()),
    });
    let plugin = ContextManagerPlugin::new(crate::ContextManagerConfig {
        keep_recent_tokens: 1,
        ..crate::ContextManagerConfig::default()
    })
    .with_retry_sleeper(Arc::clone(&sleeper) as Arc<dyn RetrySleeper>);

    let provider_recover = RetrySummaryProvider {
        replies: Mutex::new(VecDeque::from([
            Err(CoreError::Provider {
                code: Some("stream_disconnected".into()),
                message: "drop 1".into(),
                recovery: ProviderRecoveryAction::TransientTransport,
                retry_after_ms: None,
                status_code: None,
            }),
            Err(CoreError::Provider {
                code: Some("rate_limit_exceeded".into()),
                message: "429".into(),
                recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
                retry_after_ms: Some(12_000),
                status_code: Some(429),
            }),
            Ok(ok_summary),
        ])),
        calls: AtomicUsize::new(0),
        resets: AtomicUsize::new(0),
    };
    let rec = block_on(plugin.compact(
        make_req(make_history()),
        &provider_recover,
        CancelSource::new().token(),
    ))
    .expect("两次瞬态失败后第 3 次成功应产出摘要")
    .expect("应产出检查点");
    assert!(rec.summary_text.contains("重试成功摘要"));
    assert_eq!(provider_recover.calls.load(Ordering::SeqCst), 3);
    assert_eq!(provider_recover.resets.load(Ordering::SeqCst), 2);
    let delays = sleeper.delays_ms.lock().unwrap().clone();
    assert_eq!(delays.len(), 2);
    assert!(delays[0] <= 15_000);
    assert_eq!(delays[1], 12_000);

    // 2. retry_after_ms > 15_000 -> 摘要路径立即快败，0 次重试
    let provider_fast_fail = RetrySummaryProvider {
        replies: Mutex::new(VecDeque::from([Err(CoreError::Provider {
            code: Some("rate_limit_exceeded".into()),
            message: "slow down".into(),
            recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
            retry_after_ms: Some(20_000),
            status_code: Some(429),
        })])),
        calls: AtomicUsize::new(0),
        resets: AtomicUsize::new(0),
    };
    let err = block_on(plugin.compact(
        make_req(make_history()),
        &provider_fast_fail,
        CancelSource::new().token(),
    ))
    .expect_err("超过 15s 封顶必须立即快败");
    assert!(matches!(
        err,
        CoreError::Provider {
            retry_after_ms: Some(20_000),
            ..
        }
    ));
    assert_eq!(provider_fast_fail.calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider_fast_fail.resets.load(Ordering::SeqCst), 0);

    // 3. 连续 3 次瞬态失败 -> 最多重试 2 次（共 3 次尝试）后报错
    let provider_exhaust = RetrySummaryProvider {
        replies: Mutex::new(VecDeque::from([
            Err(CoreError::Provider {
                code: Some("transport_error".into()),
                message: "e0".into(),
                recovery: ProviderRecoveryAction::TransientTransport,
                retry_after_ms: None,
                status_code: None,
            }),
            Err(CoreError::Provider {
                code: Some("transport_error".into()),
                message: "e1".into(),
                recovery: ProviderRecoveryAction::TransientTransport,
                retry_after_ms: None,
                status_code: None,
            }),
            Err(CoreError::Provider {
                code: Some("transport_error".into()),
                message: "e2".into(),
                recovery: ProviderRecoveryAction::TransientTransport,
                retry_after_ms: None,
                status_code: None,
            }),
        ])),
        calls: AtomicUsize::new(0),
        resets: AtomicUsize::new(0),
    };
    let exhaust_err = block_on(plugin.compact(
        make_req(make_history()),
        &provider_exhaust,
        CancelSource::new().token(),
    ))
    .expect_err("连续 3 次失败后必须终止");
    assert!(matches!(exhaust_err, CoreError::Provider { .. }));
    assert_eq!(provider_exhaust.calls.load(Ordering::SeqCst), 3);
    assert_eq!(provider_exhaust.resets.load(Ordering::SeqCst), 2);
}
