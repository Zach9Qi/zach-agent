//! T-084 无头 `ChatRuntime` 上下文压缩编排、模型窗口覆写、压缩配置、跨轮用量过滤、
//! `Compacting` 槽位互斥/取消、`rewind_session` 一致性与 `ContextWindowExceeded` 恢复集成测试。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{
    AgentEvent, BoxFuture, CompactionDetails, CompactionHookContext, CompactionHookDecision,
    CompactionRecord, CompactionTriggerKind, ContentBlock, Context, ContextInput, CoreError, Hook,
    LastStepUsage, Message, Role, SessionRecord, StopReason, StoredMessage, TokenUsage, TraceEntry,
    TraceStepStatus,
};
use agent_runtime::{
    CancelRunInput, ChatRuntime, ChatStreamEvent, CompactSessionInput, CompactSessionOutcomeDto,
    CompactionTriggerKindDto, ContextUsageSourceDto, CustomConnectionDto, DeleteSessionAck,
    GetEffectivePromptPreviewInput, IpcErrorCode, MAX_COMPACT_FOCUS_CHARS, ProtocolKindDto,
    ProviderPresetIdDto, RenameSessionInput, RewindSessionInput, RunFinishedOutcomeDto,
    SaveProviderProfileInput, SendMessageInput, SessionIdInput, SetCompactionSettingsInput,
    SetSessionWorkspaceInput, StopReasonDto, TraceStepStatusDto, project_agent_event,
};
use context_manager::ContextManagerPlugin;
use serde_json::json;
use tokio::sync::Notify;

use super::common::http_mock::{
    MockReply, anthropic_sse_text, capture_channel, spawn_http_server, spawn_sse_server, sse_event,
};
use super::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("compact-orch", tag, Some("config"))
}

#[derive(Debug, Clone)]
struct CapturedContextCall {
    max_context_tokens: Option<u64>,
    auto_compact_enabled: Option<bool>,
    auto_compact_threshold_percent: Option<u8>,
    last_usage: Option<LastStepUsage>,
}

struct InspectContext {
    inner: ContextManagerPlugin,
    calls: Arc<Mutex<Vec<CapturedContextCall>>>,
    force_compact_none: bool,
}

impl InspectContext {
    fn new(force_compact_none: bool) -> (Self, Arc<Mutex<Vec<CapturedContextCall>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner: ContextManagerPlugin::default(),
                calls: Arc::clone(&calls),
                force_compact_none,
            },
            calls,
        )
    }
}

impl Context for InspectContext {
    fn prepare(
        &self,
        input: ContextInput,
    ) -> BoxFuture<'_, Result<agent_core::PreparedContext, CoreError>> {
        self.calls
            .lock()
            .expect("calls 锁中毒")
            .push(CapturedContextCall {
                max_context_tokens: input.max_context_tokens,
                auto_compact_enabled: input.auto_compact_enabled,
                auto_compact_threshold_percent: input.auto_compact_threshold_percent,
                last_usage: input.last_usage,
            });
        self.inner.prepare(input)
    }

    fn compact<'a>(
        &'a self,
        req: agent_core::CompactionRequest,
        provider: &'a dyn agent_core::ModelProvider,
        cancel: agent_core::CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        if self.force_compact_none {
            return Box::pin(std::future::ready(Ok(None)));
        }
        self.inner.compact(req, provider, cancel)
    }
}

struct BlockingPrepareContext {
    inner: ContextManagerPlugin,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Context for BlockingPrepareContext {
    fn prepare(
        &self,
        input: ContextInput,
    ) -> BoxFuture<'_, Result<agent_core::PreparedContext, CoreError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            self.inner.prepare(input).await
        })
    }

    fn compact<'a>(
        &'a self,
        req: agent_core::CompactionRequest,
        provider: &'a dyn agent_core::ModelProvider,
        cancel: agent_core::CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        self.inner.compact(req, provider, cancel)
    }
}

struct RecordingCompactHook {
    decision: Mutex<Option<CompactionHookDecision>>,
    seen_before_focus: Mutex<Vec<Option<String>>>,
    after_ids: Arc<Mutex<Vec<String>>>,
    before_calls: AtomicUsize,
}

impl RecordingCompactHook {
    fn new(decision: CompactionHookDecision) -> Self {
        Self {
            decision: Mutex::new(Some(decision)),
            seen_before_focus: Mutex::new(Vec::new()),
            after_ids: Arc::new(Mutex::new(Vec::new())),
            before_calls: AtomicUsize::new(0),
        }
    }
}

impl Hook for RecordingCompactHook {
    fn before_compact<'a>(
        &'a self,
        ctx: &'a mut CompactionHookContext,
    ) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>> {
        self.before_calls.fetch_add(1, Ordering::SeqCst);
        self.seen_before_focus
            .lock()
            .expect("seen_before_focus 锁中毒")
            .push(ctx.focus_prompt.clone());
        let decision = self
            .decision
            .lock()
            .expect("decision 锁中毒")
            .clone()
            .unwrap_or(CompactionHookDecision::Continue);
        Box::pin(std::future::ready(Ok(decision)))
    }

    fn after_compact<'a>(&'a self, record: &'a CompactionRecord) -> BoxFuture<'a, ()> {
        self.after_ids
            .lock()
            .expect("after_ids 锁中毒")
            .push(record.id.clone());
        Box::pin(std::future::ready(()))
    }
}

fn custom_profile_input(
    profile_id: &str,
    protocol: ProtocolKindDto,
    base_url: String,
    models: &[&str],
    _preferred: &str,
    model_context_windows: BTreeMap<String, u64>,
) -> SaveProviderProfileInput {
    let model_overrides = model_context_windows
        .into_iter()
        .map(|(model, window)| {
            (
                model,
                agent_runtime::ModelOverrideDto {
                    context_window: Some(window),
                    ..agent_runtime::ModelOverrideDto::default()
                },
            )
        })
        .collect();
    SaveProviderProfileInput {
        id: profile_id.into(),
        name: format!("Test-{profile_id}"),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol,
            base_url,
            auth_mode: (protocol == ProtocolKindDto::AnthropicMessages)
                .then_some(agent_runtime::AuthModeDto::ApiKey),
            include_usage: (protocol == ProtocolKindDto::OpenAiChatCompletions).then_some(true),
        }),
        max_output_tokens: None,
        synced_models: Vec::new(),
        custom_models: models.iter().map(|s| (*s).to_owned()).collect(),
        api_key: Some(agent_core::SecretString::new("sk-test-compaction-key")),
        clear_api_key: false,
        model_overrides,
    }
}

async fn save_custom_profile(
    runtime: &ChatRuntime,
    profile_id: &str,
    protocol: ProtocolKindDto,
    base_url: String,
    models: &[&str],
    preferred: &str,
    model_context_windows: BTreeMap<String, u64>,
) {
    runtime
        .save_provider_profile(custom_profile_input(
            profile_id,
            protocol,
            base_url,
            models,
            preferred,
            model_context_windows,
        ))
        .await
        .expect("保存测试连接配置失败");
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: profile_id.into(),
            model: preferred.into(),
        })
        .await
        .expect("激活测试模型失败");
}

async fn seed_two_turn_session(runtime: &ChatRuntime, sid: &str, model: &str) {
    let storage = runtime.storage();
    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: "多轮测试会话".into(),
            model: Some(model.into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        })
        .await
        .expect("创建测试会话失败");
    storage
        .append_messages(
            sid,
            &[
                StoredMessage {
                    id: format!("{sid}:msg:0"),
                    session_id: sid.into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第一轮用户输入".into(),
                        }],
                    },
                    created_at_ms: 1_100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:1"),
                    session_id: sid.into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第一轮助手完整分析结论".into(),
                        }],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮用户输入".into(),
                        }],
                    },
                    created_at_ms: 1_300,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮助手回答".into(),
                        }],
                    },
                    created_at_ms: 1_400,
                },
            ],
        )
        .await
        .expect("写入测试消息失败");
}

struct TraceSpec<'a> {
    id: &'a str,
    sid: &'a str,
    turn_seq: u64,
    step_index: u32,
    request_model: Option<&'a str>,
    model: Option<&'a str>,
    input_tokens: u64,
    reasoning_tokens: Option<u64>,
    context_through_seq: Option<u64>,
    context_hard_truncated: bool,
    context_compaction_id: Option<&'a str>,
    context_fingerprint: Option<&'a str>,
    status: TraceStepStatus,
}

fn make_completed_trace(spec: TraceSpec<'_>) -> TraceEntry {
    TraceEntry {
        id: spec.id.into(),
        session_id: spec.sid.into(),
        run_id: format!("run-{}", spec.id),
        turn_seq: spec.turn_seq,
        step_index: spec.step_index,
        status: spec.status,
        error: None,
        request_model: spec.request_model.map(str::to_owned),
        model: spec.model.map(str::to_owned),
        duration_ms: 100,
        first_token_ms: Some(20),
        model_duration_ms: Some(80),
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage {
            input_tokens: spec.input_tokens,
            output_tokens: 40,
            reasoning_tokens: spec.reasoning_tokens,
            ..TokenUsage::default()
        },
        tool_calls: Vec::new(),
        context_through_seq: spec.context_through_seq,
        context_hard_truncated: spec.context_hard_truncated,
        context_compaction_id: spec.context_compaction_id.map(str::to_owned),
        context_fingerprint: spec.context_fingerprint.map(str::to_owned),
        cost_micro_usd: None,
        attempts: Vec::new(),
        created_at_ms: 1_500 + (spec.turn_seq as i64) * 100 + i64::from(spec.step_index),
    }
}

async fn run_usage_filter_case(
    runtime: &ChatRuntime,
    calls: &Arc<Mutex<Vec<CapturedContextCall>>>,
    sid: &str,
    traces: Vec<TraceEntry>,
    with_compaction: bool,
) -> (ContextUsageSourceDto, Option<LastStepUsage>) {
    seed_two_turn_session(runtime, sid, "model-a").await;
    if with_compaction {
        let rec = CompactionRecord {
            id: format!("cmp-{sid}"),
            session_id: sid.to_owned(),
            anchor_turn_seq: 0,
            source_max_seq: 1,
            first_kept_seq: 2,
            summary_text: "摘要检查点".into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Manual,
                model: Some("model-a".into()),
                tokens_before: 400,
                tokens_after: 80,
                usage: None,
                cost_micro_usd: None,
                read_files: vec![],
                modified_files: vec![],
                focus_prompt: None,
                active_skill_ids: vec![],
            },
            created_at_ms: 1_250,
        };
        runtime
            .storage()
            .append_compaction(&rec)
            .await
            .expect("测试前置 append_compaction 不应失败");
    }
    runtime
        .storage()
        .append_traces(sid, &traces)
        .await
        .expect("测试前置 append_traces 不应失败");

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.to_owned(),
        })
        .await
        .expect("获取会话详情不应失败");
    let detail_source = detail
        .context_status
        .expect("会话应包含 context_status")
        .usage_source;

    let start_idx = calls.lock().expect("calls 锁中毒").len();
    let (sink, cap) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.to_owned()),
                content: "后续消息".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发送后续消息不应失败");
    let _ = cap.wait_finished().await;
    let captured = calls.lock().expect("calls 锁中毒")[start_idx].last_usage;
    (detail_source, captured)
}

fn anthropic_sse_overflow(model: &str) -> String {
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_ovf\",\"model\":\"{model}\",\"usage\":{{\"input_tokens\":5000,\"output_tokens\":0}}}}}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"model_context_window_exceeded\"}},\"usage\":{{\"output_tokens\":0}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n"
        ),
        model = model
    )
}

fn anthropic_sse_with_usage(
    model: &str,
    text: &str,
    input_tokens: u64,
    output_tokens: u64,
) -> String {
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_u\",\"model\":\"{model}\",\"usage\":{{\"input_tokens\":{input_tokens},\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":{output_tokens}}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n"
        ),
        model = model,
        input_tokens = input_tokens,
        output_tokens = output_tokens,
        delta = delta
    )
}

#[tokio::test]
async fn model_context_windows_override_and_compaction_settings_flow_into_turn_and_detail() {
    let tmp = temp_dir("window-and-settings");
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_with_usage("claude-sonnet-4-5", "turn-1-ok", 600, 40),
        anthropic_sse_with_usage("claude-sonnet-4-5", "turn-2-ok", 800, 40),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t084-win", driver));
    let (ctx, calls) = InspectContext::new(false);
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(ctx));

    let initial_status = runtime.get_runtime_status().await;
    assert!(initial_status.auto_compact_enabled);
    assert_eq!(initial_status.auto_compact_threshold_percent, 85);

    // 校验 50..=85 越界拒绝且不落盘。
    let settings_path = tmp
        .config_dir()
        .join(agent_runtime::SETTINGS_CONFIG_FILENAME);
    assert!(!settings_path.exists());
    for bad in [49u8, 86u8] {
        let err = runtime
            .set_compaction_settings(SetCompactionSettingsInput {
                auto_compact_enabled: false,
                auto_compact_threshold_percent: bad,
            })
            .await
            .expect_err("越界自动压缩阈值必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
        assert!(!settings_path.exists());
    }

    // 设置合法压缩配置，验证落盘并随重启加载生效。
    let updated_status = runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: false,
            auto_compact_threshold_percent: 60,
        })
        .await
        .expect("保存合法压缩配置应成功");
    assert!(!updated_status.auto_compact_enabled);
    assert_eq!(updated_status.auto_compact_threshold_percent, 60);
    assert!(settings_path.exists());

    // 传入模型窗口覆写：24_000（区别于默认未知模型的 32_768 / Anthropic 默认 200_000）。
    save_custom_profile(
        &runtime,
        "ant-override",
        ProtocolKindDto::AnthropicMessages,
        base_url,
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::from([("claude-sonnet-4-5".to_owned(), 24_000u64)]),
    )
    .await;

    let (sink1, cap1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第 1 轮验证窗口覆写与 settings 注入".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink1,
        )
        .await
        .expect("发起第 1 轮应成功");
    let ev1 = cap1.wait_finished().await;
    assert!(ev1.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    // 确认 send_message -> Context::prepare 收到了覆写窗口与显式关闭的 auto_compact 配置。
    let first_call = calls.lock().expect("calls 锁中毒")[0].clone();
    assert_eq!(first_call.max_context_tokens, Some(24_000));
    assert_eq!(first_call.auto_compact_enabled, Some(false));
    assert_eq!(first_call.auto_compact_threshold_percent, Some(60));

    // get_session_detail 返回覆写窗口、六模块分布遥测以及按阈值 60% 计算的 autoCompactThresholdTokens。
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .expect("读取详情失败");
    let ctx_status = detail
        .context_status
        .expect("配置激活模型后 contextStatus 必须存在");
    assert_eq!(ctx_status.window_tokens, 24_000);
    let bd = ctx_status.breakdown;
    assert!(
        bd.system_tokens > 0,
        "接入 L0 后系统提示词估算 Token 必须大于 0"
    );
    assert!(bd.conversation_tokens > 0);
    assert_eq!(bd.summary_tokens, 0);
    assert_eq!(bd.media_tokens, 0);
    assert_eq!(
        ctx_status.used_tokens,
        bd.system_tokens
            + bd.tools_tokens
            + bd.summary_tokens
            + bd.conversation_tokens
            + bd.tool_io_tokens
            + bd.media_tokens
    );
    assert!(
        ctx_status.auto_compact_threshold_tokens <= (ctx_status.input_budget_tokens * 60) / 100 + 1
    );

    // 再次开启自动压缩并将阈值设到边界值 50，下一轮收到 (Some(true), Some(50))。
    runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: true,
            auto_compact_threshold_percent: 50,
        })
        .await
        .expect("开启自动压缩边界值 50 失败");
    let calls_before = calls.lock().expect("calls 锁中毒").len();
    let (sink2, cap2) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "第 2 轮".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink2,
        )
        .await
        .expect("发起第 2 轮应成功");
    let _ = cap2.wait_finished().await;
    let recorded_after = calls.lock().expect("calls 锁中毒");
    let turn2_call = &recorded_after[calls_before];
    assert_eq!(turn2_call.auto_compact_enabled, Some(true));
    assert_eq!(turn2_call.auto_compact_threshold_percent, Some(50));
}

#[tokio::test]
async fn cross_turn_last_usage_filter_enforces_all_invariants_in_turn_runner_and_detail() {
    let tmp = temp_dir("last-usage-filter");
    // 为 8 个 send_message 轮次准备 8 组 SSE 响应。
    let (base_url, _reqs) = spawn_sse_server(vec![
        openai_chat_sse("model-a", "ok-1"),
        openai_chat_sse("model-a", "ok-1b"),
        openai_chat_sse("model-a", "ok-2"),
        openai_chat_sse("model-a", "ok-3"),
        openai_chat_sse("model-a", "ok-4"),
        openai_chat_sse("model-a", "ok-5"),
        openai_chat_sse("model-a", "ok-6"),
        openai_chat_sse("model-a", "ok-7"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t084-usage", driver));
    let (ctx, calls) = InspectContext::new(false);
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(ctx));
    runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: false,
            auto_compact_threshold_percent: 85,
        })
        .await
        .expect("关闭自动压缩失败");
    save_custom_profile(
        &runtime,
        "openai-p",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url,
        &["model-a", "model-b"],
        "model-a",
        BTreeMap::new(),
    )
    .await;

    let preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput::default())
        .await
        .expect("读取生效提示词预览失败");
    let expected_fp = preview
        .context_fingerprint
        .expect("存在激活模型时必须返回 contextFingerprint");

    // 用独立 session 隔离 7 种边界条件，验证 get_session_detail 与 turn_runner 行为完全同源。
    // Case 1：完全合法（含带日期上游 model、reasoning_tokens 与尾随 Failed），静止态应返回 Exact 且跨轮复用 last_usage。
    let (src_ok, usage_ok) = run_usage_filter_case(
        &runtime,
        &calls,
        "s-case-ok",
        vec![
            make_completed_trace(TraceSpec {
                id: "ok-0",
                sid: "s-case-ok",
                turn_seq: 2,
                step_index: 0,
                request_model: Some("model-a"),
                model: Some("model-a-2026-01-01"),
                input_tokens: 900,
                reasoning_tokens: Some(15),
                context_through_seq: Some(3),
                context_hard_truncated: false,
                context_compaction_id: Some("cmp-s-case-ok"),
                context_fingerprint: Some(&expected_fp),
                status: TraceStepStatus::Completed,
            }),
            make_completed_trace(TraceSpec {
                id: "ok-fail-tail",
                sid: "s-case-ok",
                turn_seq: 3,
                step_index: 0,
                request_model: Some("model-a"),
                model: Some("model-a"),
                input_tokens: 0,
                reasoning_tokens: None,
                context_through_seq: None,
                context_hard_truncated: false,
                context_compaction_id: Some("cmp-s-case-ok"),
                context_fingerprint: Some(&expected_fp),
                status: TraceStepStatus::Failed,
            }),
        ],
        true,
    )
    .await;
    assert_eq!(src_ok, ContextUsageSourceDto::Exact);
    assert_eq!(
        usage_ok,
        Some(LastStepUsage {
            through_seq: 3,
            input_tokens: 900,
            output_tokens: 40,
            reasoning_tokens: 15,
        })
    );

    assert_request_model_fallback_usage_case(&runtime, &calls, &expected_fp).await;

    // Case 2：切过模型（最新 Completed 是 model-b，即使更早有 model-a 也绝不跨步退回）-> None。
    let (src_model, usage_model) = run_usage_filter_case(
        &runtime,
        &calls,
        "s-case-model",
        vec![
            make_completed_trace(TraceSpec {
                id: "old-a",
                sid: "s-case-model",
                turn_seq: 0,
                step_index: 0,
                request_model: Some("model-a"),
                model: Some("model-a"),
                input_tokens: 700,
                reasoning_tokens: None,
                context_through_seq: Some(1),
                context_hard_truncated: false,
                context_compaction_id: None,
                context_fingerprint: Some(&expected_fp),
                status: TraceStepStatus::Completed,
            }),
            make_completed_trace(TraceSpec {
                id: "new-b",
                sid: "s-case-model",
                turn_seq: 2,
                step_index: 0,
                request_model: Some("model-b"),
                model: Some("model-b"),
                input_tokens: 1_200,
                reasoning_tokens: None,
                context_through_seq: Some(3),
                context_hard_truncated: false,
                context_compaction_id: None,
                context_fingerprint: Some(&expected_fp),
                status: TraceStepStatus::Completed,
            }),
        ],
        false,
    )
    .await;
    assert_eq!(src_model, ContextUsageSourceDto::Estimated);
    assert_eq!(usage_model, None);

    assert_last_usage_rejection_matrix(&runtime, &calls, &expected_fp).await;
}

async fn assert_request_model_fallback_usage_case(
    runtime: &ChatRuntime,
    calls: &Arc<Mutex<Vec<CapturedContextCall>>>,
    expected_fp: &str,
) {
    // Case 1b：request_model 缺省（None）时回退使用 model 字段比对，仍应命中 Exact 与跨轮复用。
    let (src_fallback, usage_fallback) = run_usage_filter_case(
        runtime,
        calls,
        "s-case-req-model-none",
        vec![make_completed_trace(TraceSpec {
            id: "ok-fallback",
            sid: "s-case-req-model-none",
            turn_seq: 2,
            step_index: 0,
            request_model: None,
            model: Some("model-a"),
            input_tokens: 850,
            reasoning_tokens: None,
            context_through_seq: Some(3),
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: Some(expected_fp),
            status: TraceStepStatus::Completed,
        })],
        false,
    )
    .await;
    assert_eq!(src_fallback, ContextUsageSourceDto::Exact);
    assert_eq!(
        usage_fallback,
        Some(LastStepUsage {
            through_seq: 3,
            input_tokens: 850,
            output_tokens: 40,
            reasoning_tokens: 0,
        })
    );
}

async fn assert_last_usage_rejection_matrix(
    runtime: &ChatRuntime,
    calls: &Arc<Mutex<Vec<CapturedContextCall>>>,
    expected_fp: &str,
) {
    // Case 3~7：硬裁剪、input_tokens=0、through_seq=None、检查点不匹配、上下文指纹变化 -> 一律回退 Estimated / None。
    let rejections = [
        ("s-case-trunc", 900, Some(3), true, false, Some(expected_fp)),
        ("s-case-zero", 0, Some(3), false, false, Some(expected_fp)),
        (
            "s-case-none-seq",
            900,
            None,
            false,
            false,
            Some(expected_fp),
        ),
        (
            "s-case-cmp-mismatch",
            900,
            Some(3),
            false,
            true,
            Some(expected_fp),
        ),
        (
            "s-case-fp-mismatch",
            900,
            Some(3),
            false,
            false,
            Some("deadbeefdeadbeefdeadbeefdeadbeef"),
        ),
    ];
    for (sid, input_tokens, through_seq, hard_truncated, with_cmp, fp) in rejections {
        let (src, usage) = run_usage_filter_case(
            runtime,
            calls,
            sid,
            vec![make_completed_trace(TraceSpec {
                id: sid,
                sid,
                turn_seq: 2,
                step_index: 0,
                request_model: Some("model-a"),
                model: Some("model-a"),
                input_tokens,
                reasoning_tokens: None,
                context_through_seq: through_seq,
                context_hard_truncated: hard_truncated,
                context_compaction_id: None,
                context_fingerprint: fp,
                status: TraceStepStatus::Completed,
            })],
            with_cmp,
        )
        .await;
        assert_eq!(src, ContextUsageSourceDto::Estimated, "case {sid}");
        assert_eq!(usage, None, "case {sid}");
    }
}

fn openai_chat_sse(model: &str, text: &str) -> String {
    super::common::http_mock::openai_chat_sse_text(model, text)
}

#[tokio::test]
async fn compact_session_validates_inputs_handles_compacted_skipped_and_hooks() {
    let tmp = temp_dir("compact-ops");
    let (base_url, _reqs) = spawn_sse_server(vec![anthropic_sse_text(
        "<summary>核心目标：保留契约。进度：完成前两轮。</summary>",
    )])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t084-cmp", driver));
    let hook = Arc::new(RecordingCompactHook::new(CompactionHookDecision::Continue));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_hooks(vec![Arc::clone(&hook) as Arc<dyn Hook>]);

    // 未配置激活模型时报错 INVALID_INPUT。
    let no_prof_err = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-any".into(),
            focus: None,
        })
        .await
        .expect_err("未配连接应报 INVALID_INPUT");
    assert_eq!(no_prof_err.code, IpcErrorCode::InvalidInput);

    save_custom_profile(
        &runtime,
        "ant-cmp",
        ProtocolKindDto::AnthropicMessages,
        base_url.clone(),
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    )
    .await;

    // 1. 输入校验：空白 sessionId、超长 focus、含控制字符 focus、不存在会话。
    for bad in [
        CompactSessionInput {
            session_id: "   ".into(),
            focus: None,
        },
        CompactSessionInput {
            session_id: "s-1".into(),
            focus: Some("a\nb".into()),
        },
        CompactSessionInput {
            session_id: "s-1".into(),
            focus: Some("x".repeat(MAX_COMPACT_FOCUS_CHARS + 1)),
        },
        CompactSessionInput {
            session_id: "missing-session".into(),
            focus: Some("正常聚焦指引".into()),
        },
    ] {
        let err = runtime
            .compact_session(bad)
            .await
            .expect_err("非法参数或缺失会话必须返回 INVALID_INPUT");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    // 2. 只有 1 轮消息无可压缩区间 -> status: skipped，不调模型且返回 detail。
    let storage = runtime.storage();
    storage
        .create_session(SessionRecord {
            id: "s-single".into(),
            title: "单轮会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_100,
        })
        .await
        .expect("创建单轮会话不应失败");
    storage
        .append_messages(
            "s-single",
            &[
                StoredMessage {
                    id: "s-single:m0".into(),
                    session_id: "s-single".into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "你好".into(),
                        }],
                    },
                    created_at_ms: 1_010,
                },
                StoredMessage {
                    id: "s-single:m1".into(),
                    session_id: "s-single".into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "你好！".into(),
                        }],
                    },
                    created_at_ms: 1_020,
                },
            ],
        )
        .await
        .expect("写入单轮测试消息不应失败");

    let skipped = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-single".into(),
            focus: Some("   ".into()),
        })
        .await
        .expect("无可压缩区间应返回 Ok(skipped)");
    assert_eq!(skipped.status, CompactSessionOutcomeDto::Skipped);
    assert!(skipped.compaction.is_none());
    assert!(!skipped.detail.is_active);
    assert!(skipped.detail.compactions.is_empty());

    // 3. 多轮会话 + focus -> status: compacted，执行 before_compact/after_compact 并持久化检查点。
    seed_two_turn_session(&runtime, "s-multi", "claude-sonnet-4-5").await;
    let res = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-multi".into(),
            focus: Some("  保留接口契约与未完成验证  ".into()),
        })
        .await
        .expect("多轮手动压缩应成功");
    assert_eq!(res.status, CompactSessionOutcomeDto::Compacted);
    let cmp = res.compaction.expect("compacted 必须返回 compaction");
    assert_eq!(cmp.trigger_kind, CompactionTriggerKindDto::Manual);
    assert_eq!(
        cmp.focus_prompt.as_deref(),
        Some("保留接口契约与未完成验证")
    );
    assert!(!res.detail.is_active);
    assert_eq!(res.detail.compactions.len(), 1);
    assert_eq!(res.detail.compactions[0].id, cmp.id);
    assert!(res.detail.context_status.is_some());
    assert!(hook.before_calls.load(Ordering::SeqCst) >= 2);
    assert_eq!(
        *hook.after_ids.lock().expect("after_ids 锁中毒"),
        vec![cmp.id]
    );

    // 4. Hook::before_compact 返回 Skip -> 短路返回 status: skipped。
    *hook.decision.lock().expect("decision 锁中毒") = Some(CompactionHookDecision::Skip {
        reason: "hook-skip".into(),
    });
    let hook_skipped = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-multi".into(),
            focus: None,
        })
        .await
        .expect("Hook Skip 应返回 Ok(skipped)");
    assert_eq!(hook_skipped.status, CompactSessionOutcomeDto::Skipped);
    assert!(hook_skipped.compaction.is_none());
    assert_eq!(hook_skipped.detail.compactions.len(), 1);
}

#[tokio::test]
async fn compact_session_rejects_missing_and_blank_api_keys_without_occupying_slot() {
    let tmp = temp_dir("compact-missing-key");
    let driver = Arc::new(MemoryDriver::default());
    let driver_trait: Arc<dyn super::common::MockCredDriver> =
        Arc::clone(&driver) as Arc<dyn super::common::MockCredDriver>;
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-t084-cmp-key",
        driver_trait,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");
    let mut nokey_input = custom_profile_input(
        "ant-nokey",
        ProtocolKindDto::AnthropicMessages,
        "https://api.anthropic.com".into(),
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    );
    nokey_input.api_key = None;
    nokey_input.clear_api_key = true;
    runtime
        .save_provider_profile(nokey_input)
        .await
        .expect("保存无密钥测试连接配置失败");
    let storage = runtime.storage();
    storage
        .create_session(SessionRecord {
            id: "s-nokey".into(),
            title: "无密钥单轮会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_100,
        })
        .await
        .expect("创建无密钥单轮会话不应失败");
    storage
        .append_messages(
            "s-nokey",
            &[
                StoredMessage {
                    id: "s-nokey:m0".into(),
                    session_id: "s-nokey".into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "你好".into(),
                        }],
                    },
                    created_at_ms: 1_010,
                },
                StoredMessage {
                    id: "s-nokey:m1".into(),
                    session_id: "s-nokey".into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "你好！".into(),
                        }],
                    },
                    created_at_ms: 1_020,
                },
            ],
        )
        .await
        .expect("写入单轮测试消息不应失败");

    // 1. 已选模型但无密钥 -> 预检直接失败返回 MISSING_API_KEY（不返回 skipped/compacted）。
    let err = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-nokey".into(),
            focus: None,
        })
        .await
        .expect_err("缺失 API 密钥必须返回 MissingApiKey");
    assert_eq!(err.code, IpcErrorCode::MissingApiKey);

    // 2. 凭据存储中写入全空白密钥 -> 同样快速返回 MISSING_API_KEY。
    save_custom_profile(
        &runtime,
        "ant-nokey",
        ProtocolKindDto::AnthropicMessages,
        "https://api.anthropic.com".into(),
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    )
    .await;
    for secret in driver.entries.lock().expect("entries 锁中毒").values_mut() {
        *secret = "   ".into();
    }
    let blank_err = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-nokey".into(),
            focus: None,
        })
        .await
        .expect_err("空白 API 密钥必须返回 MissingApiKey");
    assert_eq!(blank_err.code, IpcErrorCode::MissingApiKey);
}

#[tokio::test]
async fn compact_session_holds_slot_guard_through_detail_projection() {
    let tmp = temp_dir("compact-projection-guard");
    let (base_url, _reqs) = spawn_sse_server(vec![anthropic_sse_text(
        "<summary>投影期间仍须持有槽位锁</summary>",
    )])
    .await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-t084-proj-guard",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_context(Arc::new(BlockingPrepareContext {
                inner: ContextManagerPlugin::default(),
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            })),
    );
    save_custom_profile(
        &runtime,
        "ant-proj-guard",
        ProtocolKindDto::AnthropicMessages,
        base_url,
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    )
    .await;
    seed_two_turn_session(&runtime, "s-proj-guard", "claude-sonnet-4-5").await;

    let rt_handle = Arc::clone(&runtime);
    let compact_task = tokio::spawn(async move {
        rt_handle
            .compact_session(CompactSessionInput {
                session_id: "s-proj-guard".into(),
                focus: None,
            })
            .await
    });
    // `run_compaction` 已完成并进入 `load_and_project_session_detail` 阶段。
    entered.notified().await;

    let del_err = runtime
        .delete_session(SessionIdInput {
            session_id: "s-proj-guard".into(),
        })
        .await
        .expect_err("压缩投影阶段 delete_session 必须被 Compacting 槽位拒绝");
    assert_eq!(del_err.code, IpcErrorCode::RunAlreadyActive);

    let (sink, _cap) = capture_channel(None);
    let send_err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some("s-proj-guard".into()),
                content: "投影竞态消息".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect_err("压缩投影阶段 send_message 必须被 Compacting 槽位拒绝");
    assert_eq!(send_err.code, IpcErrorCode::RunAlreadyActive);

    let rw_err = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-proj-guard".into(),
            message_id: "s-proj-guard:msg:0".into(),
        })
        .await
        .expect_err("压缩投影阶段 rewind_session 必须被 Compacting 槽位拒绝");
    assert_eq!(rw_err.code, IpcErrorCode::RunAlreadyActive);

    let cmp_err = runtime
        .compact_session(CompactSessionInput {
            session_id: "s-proj-guard".into(),
            focus: None,
        })
        .await
        .expect_err("压缩投影阶段重入 compact_session 必须被互斥拒绝");
    assert_eq!(cmp_err.code, IpcErrorCode::RunAlreadyActive);

    release.notify_one();
    let result = compact_task
        .await
        .expect("compact_session task join 失败")
        .expect("释放投影阻断后 compact_session 应成功");
    assert_eq!(result.status, CompactSessionOutcomeDto::Compacted);
    assert!(!result.detail.is_active);
    assert_eq!(result.detail.compactions.len(), 1);
    assert!(result.detail.context_status.is_some());

    let deleted: DeleteSessionAck = runtime
        .delete_session(SessionIdInput {
            session_id: "s-proj-guard".into(),
        })
        .await
        .expect("compact_session 完全返回后 delete_session 应成功");
    assert!(deleted.deleted);
}

#[tokio::test]
async fn compact_session_enforces_slot_exclusion_and_returns_cancelled_without_persistence() {
    let tmp = temp_dir("compact-slot-cancel");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _reqs) = spawn_http_server(vec![MockReply::GatedSse {
        first_chunk: sse_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": { "id": "msg_cmp", "model": "claude-sonnet-4-5", "usage": { "input_tokens": 50, "output_tokens": 0 } }
            }),
        ),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        tail_chunk: sse_event("message_stop", &json!({ "type": "message_stop" })),
    }])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t084-slot", driver));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败"),
    );
    save_custom_profile(
        &runtime,
        "ant-slot",
        ProtocolKindDto::AnthropicMessages,
        base_url,
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    )
    .await;

    let sid = "s-slot-cmp".to_owned();
    seed_two_turn_session(&runtime, &sid, "claude-sonnet-4-5").await;

    let rt_task = Arc::clone(&runtime);
    let sid_task = sid.clone();
    let compact_handle = tokio::spawn(async move {
        rt_task
            .compact_session(CompactSessionInput {
                session_id: sid_task,
                focus: None,
            })
            .await
    });

    entered.notified().await;

    // Compacting 持锁期间，get_session_detail（非 Running，is_active 为 false）与 rename 不受阻；其余写/互斥操作均返回 RUN_ALREADY_ACTIVE。
    let during_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .expect("Compacting 期间应可只读查看详情");
    assert!(!during_detail.is_active);

    let (sink_busy, _cap_busy) = capture_channel(None);
    let send_err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.clone()),
                content: "互斥".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink_busy,
        )
        .await
        .expect_err("Compacting 期间 send_message 必须互斥");
    assert_eq!(send_err.code, IpcErrorCode::RunAlreadyActive);

    let del_err = runtime
        .delete_session(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .expect_err("Compacting 期间 delete_session 必须互斥");
    assert_eq!(del_err.code, IpcErrorCode::RunAlreadyActive);

    let ws_err = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: None,
        })
        .await
        .expect_err("Compacting 期间 set_session_workspace 必须互斥");
    assert_eq!(ws_err.code, IpcErrorCode::RunAlreadyActive);

    let prev_err = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.clone(),
            message_id: format!("{sid}:msg:0"),
        })
        .await
        .expect_err("Compacting 期间 preview_rewind 必须互斥");
    assert_eq!(prev_err.code, IpcErrorCode::RunAlreadyActive);

    let rw_err = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.clone(),
            message_id: format!("{sid}:msg:0"),
        })
        .await
        .expect_err("Compacting 期间 rewind_session 必须互斥");
    assert_eq!(rw_err.code, IpcErrorCode::RunAlreadyActive);

    let cmp2_err = runtime
        .compact_session(CompactSessionInput {
            session_id: sid.clone(),
            focus: None,
        })
        .await
        .expect_err("Compacting 期间重入 compact_session 必须互斥");
    assert_eq!(cmp2_err.code, IpcErrorCode::RunAlreadyActive);

    // 非互斥命令（如 rename_session）与只读查询不受 Compacting 阻塞。
    let renamed = runtime
        .rename_session(RenameSessionInput {
            session_id: sid.clone(),
            title: "压缩中改名".into(),
        })
        .await
        .expect("压缩中 rename_session 不应失败");
    assert!(!renamed.is_active);
    assert_eq!(renamed.title, "压缩中改名");

    // 经 cancel_run 取消压缩，返回 status: "cancelled"，不落盘任何检查点，且释放槽位。
    let cancel_ack = runtime
        .cancel_run(CancelRunInput {
            session_id: sid.clone(),
            run_id: None,
        })
        .expect("cancel_run 不应失败");
    assert!(cancel_ack.accepted);
    release.notify_one();

    let result = compact_handle
        .await
        .expect("后台压缩任务不应 panic")
        .expect("被取消的 compact_session 应返回 Ok(cancelled)");
    assert_eq!(result.status, CompactSessionOutcomeDto::Cancelled);
    assert!(result.compaction.is_none());
    assert!(!result.detail.is_active);
    assert!(result.detail.compactions.is_empty());

    // 槽位释放后 delete_session 正常成功。
    let deleted: DeleteSessionAck = runtime
        .delete_session(SessionIdInput { session_id: sid })
        .await
        .expect("释放槽位后删除会话应成功");
    assert!(deleted.deleted);
}

#[tokio::test]
async fn rewind_session_and_overflow_recovery_maintain_compaction_and_step_alignment() {
    let tmp = temp_dir("overflow-and-rewind");
    let (base_url, _reqs) = spawn_sse_server(vec![
        // 第 3 轮第 0 步模型返回上下文超限，触发 Path-2 OverflowRecovery 压缩。
        anthropic_sse_overflow("claude-sonnet-4-5"),
        // Path-2 调用压缩模型生成摘要。
        anthropic_sse_text("<summary>溢流恢复摘要（sk-ant-secret-99999 不得泄露）</summary>"),
        // Path-2 重试本步并携带 input_tokens > 0 完成回答。
        anthropic_sse_with_usage("claude-sonnet-4-5", "溢流恢复成功回答", 180, 42),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t084-ovf", driver));
    let hook = Arc::new(RecordingCompactHook::new(CompactionHookDecision::Continue));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_hooks(vec![Arc::clone(&hook) as Arc<dyn Hook>]);
    // 关闭步前自动压缩，确保由本轮第 0 步 StopReason::ContextWindowExceeded 触发 Path-2 恢复。
    runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: false,
            auto_compact_threshold_percent: 85,
        })
        .await
        .expect("关闭步前自动压缩失败");
    save_custom_profile(
        &runtime,
        "ant-ovf",
        ProtocolKindDto::AnthropicMessages,
        base_url,
        &["claude-sonnet-4-5"],
        "claude-sonnet-4-5",
        BTreeMap::new(),
    )
    .await;

    let sid = "s-overflow";
    seed_two_turn_session(&runtime, sid, "claude-sonnet-4-5").await;

    let (sink, cap) = capture_channel(None);
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.into()),
                content: "第 3 轮触发 Path-2 溢流恢复".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发起第 3 轮应成功");
    let events = cap.wait_finished().await;

    // 验证 4 类新事件已投影且检查点摘要已完成脱敏。
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ContextStatusUpdated { .. }))
    );
    assert!(events.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::ContextCompactionStarted {
            trigger_kind: CompactionTriggerKindDto::OverflowRecovery
        }
    )));
    let compacted_event = events
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ContextCompacted { compaction } => Some(compaction.clone()),
            _ => None,
        })
        .expect("必须收到 context_compacted 流事件");
    assert_eq!(
        compacted_event.trigger_kind,
        CompactionTriggerKindDto::OverflowRecovery
    );
    assert!(!compacted_event.summary_text.contains("sk-ant-secret-99999"));
    assert!(compacted_event.summary_text.contains("[REDACTED]"));
    assert_eq!(
        hook.before_calls.load(Ordering::SeqCst),
        1,
        "send_message 触发溢流压缩时必须透传 ChatRuntime::with_hooks"
    );
    assert_eq!(
        *hook.after_ids.lock().expect("after_ids 锁中毒"),
        vec![compacted_event.id.clone()]
    );
    assert!(events.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    // 回归校验：StopReason::ContextWindowExceeded 恢复后 get_session_detail 步骤对齐、检查点与水位恢复均正确。
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.into(),
        })
        .await
        .expect("溢流恢复后读取会话详情失败");
    assert_eq!(detail.compactions.len(), 1);
    assert_eq!(detail.compactions[0].id, compacted_event.id);
    assert!(
        !detail.compactions[0]
            .summary_text
            .contains("sk-ant-secret-99999")
    );
    assert!(detail.messages.len() >= 6);
    let last_assistant = detail.messages.last().expect("最后一条应为第 3 轮助手回复");
    assert_eq!(last_assistant.content, "溢流恢复成功回答");
    assert_eq!(
        last_assistant.status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(
        last_assistant.steps.len(),
        2,
        "Step 0 超窗步与 Step 1 恢复步均应按顺序保留"
    );
    assert_eq!(
        last_assistant.steps[0].status,
        TraceStepStatusDto::Completed
    );
    assert_eq!(
        last_assistant.steps[0].stop_reason,
        Some(StopReasonDto::ContextWindowExceeded)
    );
    assert_eq!(last_assistant.steps[0].text, None);
    assert_eq!(
        last_assistant.steps[1].status,
        TraceStepStatusDto::Completed
    );
    assert_eq!(
        last_assistant.steps[1].text.as_deref(),
        Some("溢流恢复成功回答")
    );
    let ctx_status = detail.context_status.expect("恢复后应有 contextStatus");
    assert_eq!(ctx_status.usage_source, ContextUsageSourceDto::Exact);

    // 验证回退至第 2 轮 user（seq 2）或第 1 轮 user（seq 0）后，detail.compactions 与库同步裁剪并重算 contextStatus。
    let rw = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:0"),
        })
        .await
        .expect("回退至首条消息应成功");
    assert!(rw.detail.messages.is_empty());
    assert!(rw.detail.compactions.is_empty());
    assert!(rw.detail.context_status.is_some());

    assert_compaction_failed_stream_event_redacts_secrets();
}

fn openai_chat_sse_with_reasoning(
    model: &str,
    text: &str,
    input: u64,
    output: u64,
    reasoning: u64,
) -> String {
    format!(
        concat!(
            "data: {{\"id\":\"chatcmpl-1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\n",
            "data: {{\"id\":\"chatcmpl-1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":{input},\"completion_tokens\":{output},\"total_tokens\":{total},\"completion_tokens_details\":{{\"reasoning_tokens\":{reasoning}}}}}}}\n\n",
            "data: [DONE]\n\n"
        ),
        model = model,
        text = text,
        input = input,
        output = output,
        total = input + output,
        reasoning = reasoning
    )
}

async fn send_and_wait_detail(
    runtime: &ChatRuntime,
    session_id: Option<String>,
    content: &str,
) -> (String, agent_runtime::ContextStatusDto) {
    let (sink, cap) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id,
                content: content.into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发起对话轮次失败");
    let _ = cap.wait_finished().await;
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取会话详情失败");
    let ctx = detail.context_status.expect("应返回 contextStatus");
    (ack.session_id, ctx)
}

#[tokio::test]
async fn dated_upstream_model_reasoning_deduction_workspace_invalidation_and_known_window() {
    let tmp = temp_dir("exact-telemetry-e2e");
    let ws_dir = tmp.path.join("bound-workspace");
    std::fs::create_dir_all(&ws_dir).expect("创建临时工作区失败");
    let ws_str = ws_dir.to_string_lossy().to_string();

    let (base_url, _reqs) = spawn_sse_server(vec![
        openai_chat_sse_with_reasoning("gpt-4o-2024-08-06", "第一轮完成", 1_200, 300, 200),
        openai_chat_sse_with_reasoning("gpt-4o-2024-08-06", "第二轮完成", 1_500, 250, 100),
        openai_chat_sse_with_reasoning("custom-local-v1", "本地模型回复", 800, 120, 20),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t119-exact", driver));
    let (ctx, calls) = InspectContext::new(false);
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(ctx));

    save_custom_profile(
        &runtime,
        "openai-exact",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url.clone(),
        &["gpt-4o", "custom-local-model"],
        "gpt-4o",
        BTreeMap::new(),
    )
    .await;

    // 1. 配置别名 gpt-4o，上游返回带日期名 gpt-4o-2024-08-06 且含 reasoning_tokens。
    let (sid, ctx1) = send_and_wait_detail(&runtime, None, "你好").await;
    let traces1 = runtime
        .storage()
        .load_traces(&sid)
        .await
        .expect("读取 Trace 失败");
    assert_eq!(traces1.len(), 1);
    assert_eq!(traces1[0].request_model.as_deref(), Some("gpt-4o"));
    assert_eq!(traces1[0].model.as_deref(), Some("gpt-4o-2024-08-06"));
    assert!(traces1[0].context_fingerprint.is_some());
    assert_eq!(ctx1.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(ctx1.used_tokens, 1_300, "1200 + (300 - 200) = 1300");
    assert!(ctx1.window_tokens_known, "目录模型 gpt-4o 窗口应标记为已知");

    // 2. 第 2 轮复用第 1 轮带日期模型名的锚点，并在完成后刷新为第 2 轮 Exact。
    let calls_before = calls.lock().expect("calls 锁中毒").len();
    let (_, ctx2) = send_and_wait_detail(&runtime, Some(sid.clone()), "继续").await;
    assert_eq!(
        calls.lock().expect("calls 锁中毒")[calls_before].last_usage,
        Some(LastStepUsage {
            through_seq: 1,
            input_tokens: 1_200,
            output_tokens: 300,
            reasoning_tokens: 200,
        })
    );
    assert_eq!(ctx2.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(ctx2.used_tokens, 1_650, "1500 + (250 - 100) = 1650");

    // 3. 绑定工作区后工具定义发生变化，context_fingerprint 不再匹配，立即退化为 Estimated。
    runtime
        .set_session_workspace(agent_runtime::SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: Some(ws_str),
        })
        .await
        .expect("绑定工作区失败");
    let detail_after_ws = runtime
        .get_session_detail(SessionIdInput { session_id: sid })
        .await
        .expect("读取绑定工作区后详情失败");
    assert_eq!(
        detail_after_ws
            .context_status
            .expect("应返回 contextStatus")
            .usage_source,
        ContextUsageSourceDto::Estimated
    );

    // 4. 切至未收录于内置目录且无窗口覆写的自定义模型，完成一轮后应为 Exact 且 window_tokens_known = false。
    save_custom_profile(
        &runtime,
        "openai-exact",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url,
        &["gpt-4o", "custom-local-model"],
        "custom-local-model",
        BTreeMap::new(),
    )
    .await;
    let (_, ctx3) = send_and_wait_detail(&runtime, None, "测试未知模型窗口").await;
    assert_eq!(ctx3.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(ctx3.used_tokens, 900, "800 + (120 - 20) = 900");
    assert!(
        !ctx3.window_tokens_known,
        "未命中目录且无覆写的兜底 200k 模型必须标记 window_tokens_known = false"
    );
}

#[tokio::test]
async fn switching_protocol_with_same_model_invalidates_last_usage_in_detail_and_turn_runner() {
    let tmp = temp_dir("protocol-switch-invalidates-fp");
    let (base_url, _reqs) = spawn_sse_server(vec![
        openai_chat_sse_with_reasoning("gpt-4o-2024-08-06", "Chat 首轮完成", 1_100, 120, 20),
        super::common::http_mock::openai_responses_sse_text("gpt-4o", "Responses 次轮完成"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t119-proto", driver));
    let (ctx, calls) = InspectContext::new(false);
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(ctx));

    save_custom_profile(
        &runtime,
        "proto-switch",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url.clone(),
        &["gpt-4o"],
        "gpt-4o",
        BTreeMap::new(),
    )
    .await;

    let (sid, ctx_before) = send_and_wait_detail(&runtime, None, "同模型首轮").await;
    assert_eq!(ctx_before.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(ctx_before.used_tokens, 1_200, "1100 + (120 - 20) = 1200");

    // 保持完全相同的模型名 gpt-4o，仅将连接协议从 OpenAiChatCompletions 切换至 OpenAiResponses。
    save_custom_profile(
        &runtime,
        "proto-switch",
        ProtocolKindDto::OpenAiResponses,
        base_url,
        &["gpt-4o"],
        "gpt-4o",
        BTreeMap::new(),
    )
    .await;

    let detail_after_switch = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .expect("读取切协议后详情失败");
    assert_eq!(
        detail_after_switch
            .context_status
            .expect("应返回 contextStatus")
            .usage_source,
        ContextUsageSourceDto::Estimated,
        "切协议后 context_fingerprint 不一致，get_session_detail 必须退化为 Estimated"
    );

    let calls_before = calls.lock().expect("calls 锁中毒").len();
    let _ = send_and_wait_detail(&runtime, Some(sid), "切协议后继续").await;
    assert_eq!(
        calls.lock().expect("calls 锁中毒")[calls_before].last_usage,
        None,
        "切协议后 turn_runner 传入 Context::prepare 的 last_usage 必须为 None"
    );
}

#[tokio::test]
async fn multi_step_tool_turn_streams_post_model_exact_context_per_step_matching_session_detail() {
    struct EchoTool;
    impl agent_core::Tool for EchoTool {
        fn definition(&self) -> agent_core::ToolDefinition {
            agent_core::ToolDefinition {
                name: "echo_probe".into(),
                description: "返回探测文本".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "text": { "type": "string" } },
                    "required": ["text"]
                }),
                strict: None,
            }
        }
        fn capability(&self) -> agent_core::ToolCapability {
            agent_core::ToolCapability::ReadOnly
        }
        fn execute(
            &self,
            call: agent_core::ToolCallContext,
            _cancel: agent_core::CancelToken,
            _progress: agent_core::ToolProgress,
        ) -> BoxFuture<'_, Result<agent_core::ToolOutput, CoreError>> {
            let text = call
                .arguments
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("ok")
                .to_owned();
            Box::pin(std::future::ready(Ok(agent_core::ToolOutput {
                content: vec![agent_core::ToolResultContent::Text(format!("probe:{text}"))],
                is_error: false,
                display_text: None,
            })))
        }
    }

    let tmp = temp_dir("post-model-exact-stream");
    let step0_sse = concat!(
        "data: {\"id\":\"chatcmpl-s0\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"tool_calls\":[{\"index\":0,\"id\":\"call_probe_1\",\"type\":\"function\",\"function\":{\"name\":\"echo_probe\",\"arguments\":\"{\\\"text\\\":\\\"hello\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-s0\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10000,\"completion_tokens\":1200,\"total_tokens\":11200,\"completion_tokens_details\":{\"reasoning_tokens\":400}}}\n\n",
        "data: [DONE]\n\n"
    )
    .to_owned();
    let step1_sse = openai_chat_sse_with_reasoning("gpt-4o", "两步探测已完成", 14_500, 300, 100);
    let (base_url, _reqs) = spawn_sse_server(vec![step0_sse, step1_sse]).await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-t128-stream", driver));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_tools(vec![Arc::new(EchoTool)]);

    save_custom_profile(
        &runtime,
        "openai-t128",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url,
        &["gpt-4o"],
        "gpt-4o",
        BTreeMap::new(),
    )
    .await;

    let (sink, cap) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "调用 echo_probe 然后总结".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发起多步工具会话失败");
    let events = cap.wait_finished().await;

    let status_events: Vec<(
        u32,
        ContextUsageSourceDto,
        u64,
        agent_runtime::ContextTokenBreakdownDto,
    )> = events
        .iter()
        .filter_map(|env| match &env.event {
            ChatStreamEvent::ContextStatusUpdated { step_index, status } => Some((
                *step_index,
                status.usage_source,
                status.used_tokens,
                status.breakdown,
            )),
            _ => None,
        })
        .collect();

    assert_eq!(
        status_events.len(),
        4,
        "两步工具轮次应依次产生 步0步前Estimated / 步0步末Exact / 步1步前ExactPlusDelta / 步1步末Exact：{status_events:?}"
    );
    assert_eq!(status_events[0].0, 0);
    assert_eq!(status_events[0].1, ContextUsageSourceDto::Estimated);

    let breakdown_sum = |b: agent_runtime::ContextTokenBreakdownDto| {
        b.system_tokens
            + b.tools_tokens
            + b.summary_tokens
            + b.conversation_tokens
            + b.tool_io_tokens
            + b.media_tokens
    };

    assert_eq!(status_events[1].0, 0);
    assert_eq!(status_events[1].1, ContextUsageSourceDto::Exact);
    assert_eq!(status_events[1].2, 10_800, "10_000 + (1_200 - 400)");
    assert_eq!(breakdown_sum(status_events[1].3), 10_800);
    assert!(status_events[1].3.tools_tokens > 0);
    assert!(status_events[1].3.tool_io_tokens > 0);

    assert_eq!(status_events[2].0, 1);
    assert_eq!(status_events[2].1, ContextUsageSourceDto::ExactPlusDelta);

    assert_eq!(status_events[3].0, 1);
    assert_eq!(status_events[3].1, ContextUsageSourceDto::Exact);
    assert_eq!(status_events[3].2, 14_700, "14_500 + (300 - 100)");
    assert_eq!(breakdown_sum(status_events[3].3), 14_700);
    assert!(status_events[3].3.tool_io_tokens > 0);
    assert!(status_events[3].3.conversation_tokens > 0);

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .expect("读取会话详情失败");
    let final_ctx = detail.context_status.expect("终态应含 contextStatus");
    assert_eq!(final_ctx.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(final_ctx.used_tokens, 14_700);
    assert_eq!(final_ctx.breakdown, status_events[3].3);
}

#[tokio::test]
async fn auto_compaction_turn_streams_post_model_exact_with_summary_breakdown_matching_detail() {
    let tmp = temp_dir("post-model-exact-auto-compact");
    // 请求 1：步前 Auto 压缩摘要调用；请求 2：压缩后正式模型答复。
    let summary_sse = openai_chat_sse_with_reasoning(
        "gpt-4o",
        "## 当前目标与约束\\n保留关键实现。\\n## 已完成进展与关键决策\\n已完成前置检查。",
        800,
        120,
        0,
    );
    let reply_sse = openai_chat_sse_with_reasoning("gpt-4o", "压缩后继续答复完成", 3_200, 260, 60);
    let (base_url, _reqs) = spawn_sse_server(vec![summary_sse, reply_sse]).await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-t128-auto-compact",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");

    // 为 gpt-4o 覆写较小上下文窗口（16_000）并开启 50% 自动压缩阈值，以便预置两轮历史后触发步前自动压缩。
    let mut overrides = BTreeMap::new();
    overrides.insert("gpt-4o".to_owned(), 16_000);
    save_custom_profile(
        &runtime,
        "openai-auto-t128",
        ProtocolKindDto::OpenAiChatCompletions,
        base_url,
        &["gpt-4o"],
        "gpt-4o",
        overrides,
    )
    .await;
    runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: true,
            auto_compact_threshold_percent: 50,
        })
        .await
        .expect("开启自动压缩阈值失败");

    let sid = "sess-auto-t128";
    let storage = runtime.storage();
    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: "自动压缩步末精确测试".into(),
            model: Some("gpt-4o".into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::AutoEdit,
            preset_id: None,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        })
        .await
        .expect("创建预置会话失败");
    let long_chunk = "历史上下文细节说明，用于跨越小窗自动压缩阈值。".repeat(100);
    let recent_chunk = "近期保留轮次正文，确保尾部保留区满足安全切分下限。".repeat(60);
    let make_msg = |seq: u64, role: Role, text: String, created_at_ms: i64| StoredMessage {
        id: format!("{sid}:msg:{seq}"),
        session_id: sid.into(),
        seq,
        message: Message {
            role,
            content: vec![ContentBlock::Text { text }],
        },
        created_at_ms,
    };
    storage
        .append_messages(
            sid,
            &[
                make_msg(0, Role::User, format!("第一轮：{long_chunk}"), 1_100),
                make_msg(
                    1,
                    Role::Assistant,
                    format!("第一轮答复：{long_chunk}"),
                    1_200,
                ),
                make_msg(2, Role::User, format!("第二轮：{recent_chunk}"), 1_300),
                make_msg(
                    3,
                    Role::Assistant,
                    format!("第二轮答复：{recent_chunk}"),
                    1_400,
                ),
            ],
        )
        .await
        .expect("写入预置历史失败");

    let (sink, cap) = capture_channel(None);
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(sid.into()),
                content: "触发步前自动压缩并继续".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            sink,
        )
        .await
        .expect("发起自动压缩轮次失败");
    let events = cap.wait_finished().await;

    let compacted_idx = events
        .iter()
        .position(|env| matches!(env.event, ChatStreamEvent::ContextCompacted { .. }))
        .unwrap_or_else(|| panic!("应先触发步前自动压缩 ContextCompacted，实际事件：{events:?}"));

    let post_compact_exact = events[compacted_idx + 1..]
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ContextStatusUpdated { status, .. }
                if status.usage_source == ContextUsageSourceDto::Exact =>
            {
                Some(status)
            }
            _ => None,
        })
        .expect("自动压缩后模型完成必须流式补发 Exact ContextStatusUpdated");

    assert_eq!(post_compact_exact.used_tokens, 3_400, "3200 + (260 - 60)");
    assert!(
        post_compact_exact.breakdown.summary_tokens > 0,
        "自动压缩后的步末 Exact 必须携带 latest_compaction 摘要占比：{:?}",
        post_compact_exact.breakdown
    );
    let breakdown_sum = post_compact_exact.breakdown.system_tokens
        + post_compact_exact.breakdown.tools_tokens
        + post_compact_exact.breakdown.summary_tokens
        + post_compact_exact.breakdown.conversation_tokens
        + post_compact_exact.breakdown.tool_io_tokens
        + post_compact_exact.breakdown.media_tokens;
    assert_eq!(breakdown_sum, 3_400);

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.into(),
        })
        .await
        .expect("读取自动压缩后会话详情失败");
    let final_ctx = detail.context_status.expect("终态应含 contextStatus");
    assert_eq!(final_ctx.usage_source, ContextUsageSourceDto::Exact);
    assert_eq!(final_ctx.used_tokens, 3_400);
    assert_eq!(final_ctx.breakdown, post_compact_exact.breakdown);
}

fn assert_compaction_failed_stream_event_redacts_secrets() {
    // 验证 ContextCompactionFailed 流事件脱敏（不泄露 Bearer / sk- 密钥）。
    let failed_proj = project_agent_event(&AgentEvent::ContextCompactionFailed {
        session_id: "s".into(),
        trigger_kind: CompactionTriggerKind::Manual,
        error: "上游失败 Authorization: Bearer secret_tok_999 与 sk-ant-failkey-888".into(),
    })
    .expect("ContextCompactionFailed 必须投影");
    match failed_proj {
        ChatStreamEvent::ContextCompactionFailed {
            trigger_kind,
            error,
        } => {
            assert_eq!(trigger_kind, CompactionTriggerKindDto::Manual);
            assert!(!error.contains("secret_tok_999"));
            assert!(!error.contains("sk-ant-failkey-888"));
            assert!(error.contains("[REDACTED]"));
        }
        other => panic!("预期 ContextCompactionFailed，实际 {other:?}"),
    }
}
