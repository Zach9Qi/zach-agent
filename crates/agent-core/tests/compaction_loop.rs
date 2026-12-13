//! `AgentRuntime` 检查点式压缩编排、步前 `Auto`、双路径超窗恢复、熔断与真实用量纪律测试（T-083 A3）。

use std::collections::VecDeque;
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use agent_core::{
    AgentEvent, AgentRuntime, ApprovalMode, BoxFuture, CancelSource, CancelToken,
    CompactionDetails, CompactionExecutionOutcome, CompactionHookContext, CompactionHookDecision,
    CompactionRecord, CompactionRequest, CompactionRunEnv, CompactionTriggerKind, ContentBlock,
    Context, ContextInput, ContextTelemetry, ContextTokenBreakdown, ContextUsageSource, CoreError,
    CostCalculator, FileSnapshotRecord, Hook, LastStepUsage, Message, ModelProvider, ModelRequest,
    ModelStream, ModelStreamEvent, NoopStorage, PartialUsage, PostModelContextInput,
    PreparedContext, ProtocolKind, Role, RunOutcome, SessionRecord, StopReason, Storage,
    StoredMessage, StreamBlockDelta, StreamBlockKind, TokenUsage, Tool, ToolCallContext,
    ToolDefinition, ToolOutput, ToolProgress, ToolResultContent, TraceEntry, TurnOutcomeRecord,
    TurnRequest, lock_unpoisoned, run_compaction,
};
use futures_core::Stream;
use serde_json::json;

struct ThreadUnparkWake(thread::Thread);

impl Wake for ThreadUnparkWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on_timeout<F: Future>(fut: F) -> F::Output {
    let mut fut = Box::pin(fut);
    let waker = Waker::from(Arc::new(ThreadUnparkWake(thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        let now = Instant::now();
        assert!(now < deadline, "测试异步等待超时");
        thread::park_timeout(deadline - now);
    }
}

struct VecEventStream(VecDeque<Result<ModelStreamEvent, CoreError>>);

impl Stream for VecEventStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.pop_front())
    }
}

fn user_msg(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn sample_record(id: &str, session_id: &str) -> CompactionRecord {
    CompactionRecord {
        id: id.into(),
        session_id: session_id.into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "## Goal\n完成验证".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 10_000,
            tokens_after: 1_500,
            usage: None,
            read_files: Vec::new(),
            modified_files: Vec::new(),
            focus_prompt: None,
            cost_micro_usd: None,
        },
        created_at_ms: 1_700_000_000_000,
    }
}

enum ScriptStep {
    Text(String, TokenUsage),
    ToolCall {
        id: String,
        name: String,
        usage: TokenUsage,
    },
    PreStreamError(CoreError),
    PreBlockSseError {
        err: CoreError,
    },
    MidStreamError {
        partial_text: String,
        err: CoreError,
    },
    StopReasonOverflow {
        partial_text: String,
    },
}

struct QueueProvider {
    steps: Mutex<VecDeque<ScriptStep>>,
    seen_requests: Mutex<Vec<ModelRequest>>,
}

impl QueueProvider {
    fn new(steps: Vec<ScriptStep>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            seen_requests: Mutex::new(Vec::new()),
        })
    }

    fn call_count(&self) -> usize {
        lock_unpoisoned(&self.seen_requests).len()
    }
}

impl ModelProvider for QueueProvider {
    fn id(&self) -> &str {
        "queue-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        lock_unpoisoned(&self.seen_requests).push(request);
        let next = lock_unpoisoned(&self.steps)
            .pop_front()
            .unwrap_or_else(|| ScriptStep::Text("fallback".into(), TokenUsage::default()));
        Box::pin(async move {
            let events: Vec<Result<ModelStreamEvent, CoreError>> = match next {
                ScriptStep::PreStreamError(err) => return Err(err),
                ScriptStep::PreBlockSseError { err } => vec![
                    Ok(ModelStreamEvent::MessageStart {
                        response_id: Some("m".into()),
                        model: Some("claude-sonnet-4-5".into()),
                        usage: None,
                    }),
                    Err(err),
                ],
                ScriptStep::MidStreamError { partial_text, err } => vec![
                    Ok(ModelStreamEvent::MessageStart {
                        response_id: Some("m".into()),
                        model: Some("claude-sonnet-4-5".into()),
                        usage: None,
                    }),
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::Text,
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::Text(partial_text),
                    }),
                    Err(err),
                ],
                ScriptStep::StopReasonOverflow { partial_text } => vec![
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::Text,
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::Text(partial_text),
                    }),
                    Ok(ModelStreamEvent::BlockStop { index: 0 }),
                    Ok(ModelStreamEvent::MessageDelta {
                        stop_reason: Some(StopReason::ContextWindowExceeded),
                        usage: Some(PartialUsage {
                            input_tokens: Some(250_000),
                            output_tokens: Some(12),
                            ..Default::default()
                        }),
                    }),
                    Ok(ModelStreamEvent::MessageStop),
                ],
                ScriptStep::Text(text, usage) => vec![
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::Text,
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::Text(text),
                    }),
                    Ok(ModelStreamEvent::BlockStop { index: 0 }),
                    Ok(ModelStreamEvent::MessageDelta {
                        stop_reason: Some(StopReason::EndTurn),
                        usage: Some(PartialUsage {
                            input_tokens: Some(usage.input_tokens),
                            output_tokens: Some(usage.output_tokens),
                            cache_read_tokens: usage.cache_read_tokens,
                            cache_creation_tokens: usage.cache_creation_tokens,
                            reasoning_tokens: usage.reasoning_tokens,
                            ..Default::default()
                        }),
                    }),
                    Ok(ModelStreamEvent::MessageStop),
                ],
                ScriptStep::ToolCall { id, name, usage } => vec![
                    Ok(ModelStreamEvent::BlockStart {
                        index: 0,
                        kind: StreamBlockKind::ToolUse { id, name },
                    }),
                    Ok(ModelStreamEvent::BlockDelta {
                        index: 0,
                        delta: StreamBlockDelta::ToolInputJson("{}".into()),
                    }),
                    Ok(ModelStreamEvent::BlockStop { index: 0 }),
                    Ok(ModelStreamEvent::MessageDelta {
                        stop_reason: Some(StopReason::ToolUse),
                        usage: Some(PartialUsage {
                            input_tokens: Some(usage.input_tokens),
                            output_tokens: Some(usage.output_tokens),
                            reasoning_tokens: usage.reasoning_tokens,
                            ..Default::default()
                        }),
                    }),
                    Ok(ModelStreamEvent::MessageStop),
                ],
            };
            Ok(Box::pin(VecEventStream(events.into())) as ModelStream)
        })
    }
}

struct MemoryTestStorage {
    messages: Mutex<Vec<StoredMessage>>,
    traces: Mutex<Vec<TraceEntry>>,
    compactions: Mutex<Vec<CompactionRecord>>,
    outcomes: Mutex<Vec<TurnOutcomeRecord>>,
}

impl MemoryTestStorage {
    fn new(initial: Vec<StoredMessage>) -> Arc<Self> {
        Arc::new(Self {
            messages: Mutex::new(initial),
            traces: Mutex::new(Vec::new()),
            compactions: Mutex::new(Vec::new()),
            outcomes: Mutex::new(Vec::new()),
        })
    }

    fn messages(&self) -> Vec<StoredMessage> {
        lock_unpoisoned(&self.messages).clone()
    }

    fn traces(&self) -> Vec<TraceEntry> {
        lock_unpoisoned(&self.traces).clone()
    }

    fn compactions(&self) -> Vec<CompactionRecord> {
        lock_unpoisoned(&self.compactions).clone()
    }

    fn outcomes(&self) -> Vec<TurnOutcomeRecord> {
        lock_unpoisoned(&self.outcomes).clone()
    }
}

impl Storage for MemoryTestStorage {
    fn create_session(&self, _: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn get_session<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn append_messages<'a>(
        &'a self,
        _: &'a str,
        batch: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        lock_unpoisoned(&self.messages).extend_from_slice(batch);
        Box::pin(std::future::ready(Ok(())))
    }
    fn load_messages<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        let msgs = lock_unpoisoned(&self.messages).clone();
        Box::pin(std::future::ready(Ok(msgs)))
    }
    fn append_traces<'a>(
        &'a self,
        _: &'a str,
        traces: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        lock_unpoisoned(&self.traces).extend_from_slice(traces);
        Box::pin(std::future::ready(Ok(())))
    }
    fn load_traces<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        let out = lock_unpoisoned(&self.traces).clone();
        Box::pin(std::future::ready(Ok(out)))
    }
    fn rename_session<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn update_session_workspace<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        _: &'a str,
        _: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn delete_session<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(std::future::ready(Ok(false)))
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        lock_unpoisoned(&self.outcomes).push(record.clone());
        Box::pin(std::future::ready(Ok(())))
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        let out = lock_unpoisoned(&self.outcomes).clone();
        Box::pin(std::future::ready(Ok(out)))
    }
    fn append_file_snapshots<'a>(
        &'a self,
        _: &'a str,
        _: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        _: &'a str,
        _: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let res = record.validate().map(|()| {
            lock_unpoisoned(&self.compactions).push(record.clone());
        });
        Box::pin(std::future::ready(res))
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        let out = lock_unpoisoned(&self.compactions)
            .iter()
            .filter(|c| c.session_id == session_id)
            .cloned()
            .collect();
        Box::pin(std::future::ready(Ok(out)))
    }
    fn rewind_session_to<'a>(
        &'a self,
        _: &'a str,
        _: u64,
        _: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::InvalidInput {
            message: "unused".into(),
        })))
    }
}

struct StubTool {
    name: &'static str,
}

impl Tool for StubTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.into(),
            description: "测试工具".into(),
            input_schema: json!({"type": "object"}),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ok".into())],
            is_error: false,
            display_text: None,
        })))
    }
}

struct MockContext {
    prepare_inputs: Mutex<Vec<ContextInput>>,
    prepare_telemetries: Mutex<VecDeque<ContextTelemetry>>,
    compact_calls: AtomicUsize,
    compact_outcomes: Mutex<VecDeque<Result<Option<CompactionRecord>, CoreError>>>,
    cancel_inside_compact: Option<CancelSource>,
}

impl MockContext {
    fn new(
        telemetries: Vec<ContextTelemetry>,
        compact_outcomes: Vec<Result<Option<CompactionRecord>, CoreError>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            prepare_inputs: Mutex::new(Vec::new()),
            prepare_telemetries: Mutex::new(telemetries.into()),
            compact_calls: AtomicUsize::new(0),
            compact_outcomes: Mutex::new(compact_outcomes.into()),
            cancel_inside_compact: None,
        })
    }

    fn inputs(&self) -> Vec<ContextInput> {
        lock_unpoisoned(&self.prepare_inputs).clone()
    }
}

impl Context for MockContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        lock_unpoisoned(&self.prepare_inputs).push(input.clone());
        let telemetry = lock_unpoisoned(&self.prepare_telemetries)
            .pop_front()
            .unwrap_or_default();
        let messages = input.history.into_iter().map(|m| m.message).collect();
        Box::pin(std::future::ready(Ok(PreparedContext {
            system: input.system,
            messages,
            telemetry,
        })))
    }

    fn compact<'a>(
        &'a self,
        req: CompactionRequest,
        _provider: &'a dyn ModelProvider,
        _cancel: CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        self.compact_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = &self.cancel_inside_compact {
            cancel.cancel();
            return Box::pin(std::future::ready(Err(CoreError::Cancelled)));
        }
        let next = lock_unpoisoned(&self.compact_outcomes)
            .pop_front()
            .unwrap_or(Ok(None))
            .map(|opt| {
                opt.map(|mut record| {
                    record.details.trigger_kind = req.trigger_kind;
                    record
                })
            });
        Box::pin(std::future::ready(next))
    }
}

fn overflow_err() -> CoreError {
    CoreError::Provider {
        message: "prompt is too long".into(),
        status_code: Some(400),
        retryable: false,
        code: Some("context_length_exceeded".into()),
    }
}

#[test]
fn compaction_helper_handles_skip_override_validation_after_hook_and_cancel() {
    struct SkipHook {
        after_calls: AtomicUsize,
    }
    impl Hook for SkipHook {
        fn before_compact<'a>(
            &'a self,
            _ctx: &'a mut CompactionHookContext,
        ) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>> {
            Box::pin(std::future::ready(Ok(CompactionHookDecision::Skip {
                reason: "hook skipped".into(),
            })))
        }
        fn after_compact<'a>(&'a self, _record: &'a CompactionRecord) -> BoxFuture<'a, ()> {
            self.after_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(()))
        }
    }

    struct OverrideHook {
        record: CompactionRecord,
        after_calls: Arc<AtomicUsize>,
    }
    impl Hook for OverrideHook {
        fn before_compact<'a>(
            &'a self,
            _ctx: &'a mut CompactionHookContext,
        ) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>> {
            Box::pin(std::future::ready(Ok(CompactionHookDecision::Override {
                record: Box::new(self.record.clone()),
            })))
        }
        fn after_compact<'a>(&'a self, _record: &'a CompactionRecord) -> BoxFuture<'a, ()> {
            self.after_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(()))
        }
    }

    let make_req = || CompactionRequest {
        session_id: "s-hook".into(),
        protocol: ProtocolKind::AnthropicMessages,
        model: "claude-sonnet-4-5".into(),
        system: None,
        history: Vec::new(),
        tools: Vec::new(),
        latest_compaction: None,
        max_context_tokens: Some(200_000),
        max_output_tokens: None,
        trigger_kind: CompactionTriggerKind::Manual,
        focus_prompt: None,
        extra_instructions: None,
    };

    // 1. Skip 短路：不调用 Context::compact，不发事件，不落库
    let skip_ctx = MockContext::new(Vec::new(), Vec::new());
    let storage = MemoryTestStorage::new(Vec::new());
    let provider = QueueProvider::new(Vec::new());
    let skip_hook = Arc::new(SkipHook {
        after_calls: AtomicUsize::new(0),
    });
    let mut events = Vec::new();
    let run_once = |store: &dyn Storage,
                    hooks: &[Arc<dyn Hook>],
                    cancel: &CancelToken,
                    out: &mut Vec<AgentEvent>| {
        block_on_timeout(run_compaction(
            CompactionRunEnv {
                context: skip_ctx.as_ref(),
                provider: provider.as_ref(),
                storage: store,
                hooks,
                cost_calculator: None,
            },
            make_req(),
            cancel,
            &mut |ev| out.push(ev.clone()),
        ))
    };
    let outcome = run_once(
        storage.as_ref(),
        &[skip_hook],
        &CancelSource::new().token(),
        &mut events,
    )
    .expect("Skip 应正常短路");
    assert_eq!(outcome, CompactionExecutionOutcome::NoChange);
    assert_eq!(skip_ctx.compact_calls.load(Ordering::SeqCst), 0);
    assert!(storage.compactions().is_empty());
    assert!(events.is_empty());

    // 2. Override 不变量失败：拦截并触发 ContextCompactionFailed，不落库
    let mut bad_record = sample_record("cmp-bad", "s-hook");
    bad_record.first_kept_seq = bad_record.source_max_seq;
    let after_calls = Arc::new(AtomicUsize::new(0));
    let hooks: Vec<Arc<dyn Hook>> = vec![Arc::new(OverrideHook {
        record: bad_record,
        after_calls: Arc::clone(&after_calls),
    })];
    let mut events = Vec::new();
    let err = run_once(
        storage.as_ref(),
        &hooks,
        &CancelSource::new().token(),
        &mut events,
    )
    .expect_err("非法 Override 必须拒绝落库");
    assert!(matches!(err, CoreError::InvalidInput { .. }));
    assert!(storage.compactions().is_empty());
    assert_eq!(after_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        events.last(),
        Some(AgentEvent::ContextCompactionFailed { .. })
    ));

    // 3. Valid Override：跳过 Context::compact，校验后落库并调用 after_compact
    let good_record = sample_record("cmp-good", "s-hook");
    let after_calls = Arc::new(AtomicUsize::new(0));
    let hooks: Vec<Arc<dyn Hook>> = vec![Arc::new(OverrideHook {
        record: good_record.clone(),
        after_calls: Arc::clone(&after_calls),
    })];
    let mut events = Vec::new();
    let outcome = run_once(
        storage.as_ref(),
        &hooks,
        &CancelSource::new().token(),
        &mut events,
    )
    .expect("合法 Override 应落库");
    assert_eq!(
        outcome,
        CompactionExecutionOutcome::Compacted(Box::new(good_record.clone()))
    );
    assert_eq!(storage.compactions(), vec![good_record]);
    assert_eq!(after_calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        events.as_slice(),
        [
            AgentEvent::ContextCompactionStarted { .. },
            AgentEvent::ContextCompacted { .. }
        ]
    ));

    // 4. 预取消返回 Cancelled 且不发失败事件
    let precancel = CancelSource::new();
    precancel.cancel();
    let mut events = Vec::new();
    let err = run_once(&NoopStorage, &[], &precancel.token(), &mut events)
        .expect_err("预取消返回 Cancelled");
    assert!(matches!(err, CoreError::Cancelled));
    assert!(events.is_empty());
}

#[test]
fn auto_compaction_reprepares_resets_last_usage_and_records_trace_columns() {
    let mut record = sample_record("cmp-auto", "s-auto");
    record.details.trigger_kind = CompactionTriggerKind::Auto;
    let ctx = MockContext::new(
        vec![
            ContextTelemetry {
                used_tokens: 180_000,
                breakdown: ContextTokenBreakdown {
                    system_tokens: 1_000,
                    tools_tokens: 2_000,
                    summary_tokens: 0,
                    conversation_tokens: 100_000,
                    tool_io_tokens: 77_000,
                    media_tokens: 0,
                },
                window_tokens: 200_000,
                window_tokens_known: true,
                input_budget_tokens: 194_880,
                auto_compact_threshold_tokens: 165_648,
                usage_source: ContextUsageSource::ExactPlusDelta,
                compaction_recommended: true,
                applied_micro_prune: false,
                applied_hard_truncate: false,
            },
            ContextTelemetry {
                used_tokens: 12_000,
                breakdown: ContextTokenBreakdown {
                    system_tokens: 1_000,
                    tools_tokens: 2_000,
                    summary_tokens: 6_000,
                    conversation_tokens: 3_000,
                    tool_io_tokens: 0,
                    media_tokens: 0,
                },
                window_tokens: 200_000,
                window_tokens_known: true,
                input_budget_tokens: 194_880,
                auto_compact_threshold_tokens: 165_648,
                usage_source: ContextUsageSource::Estimated,
                compaction_recommended: false,
                applied_micro_prune: false,
                applied_hard_truncate: false,
            },
        ],
        vec![Ok(Some(record.clone()))],
    );
    let storage = MemoryTestStorage::new(vec![
        StoredMessage {
            id: "u0".into(),
            session_id: "s-auto".into(),
            seq: 0,
            message: user_msg("old user"),
            created_at_ms: 1,
        },
        StoredMessage {
            id: "a1".into(),
            session_id: "s-auto".into(),
            seq: 1,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text { text: "old".into() }],
            },
            created_at_ms: 2,
        },
        StoredMessage {
            id: "u2".into(),
            session_id: "s-auto".into(),
            seq: 2,
            message: user_msg("kept"),
            created_at_ms: 3,
        },
    ]);
    let provider = QueueProvider::new(vec![ScriptStep::Text(
        "完成".into(),
        TokenUsage {
            input_tokens: 12_500,
            output_tokens: 40,
            ..Default::default()
        },
    )]);
    let runtime = AgentRuntime::new(provider)
        .with_storage(storage.clone())
        .with_context(ctx.clone());

    let mut req = TurnRequest::new("s-auto", "claude-sonnet-4-5", vec![user_msg("继续")]);
    req.auto_compact_enabled = Some(true);
    req.initial_last_usage = Some(LastStepUsage {
        through_seq: 1,
        input_tokens: 170_000,
        output_tokens: 200,
        reasoning_tokens: 0,
    });

    let mut events = Vec::new();
    let res = block_on_timeout(
        runtime.run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
    )
    .expect("Auto 压缩后应正常完成");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let inputs = ctx.inputs();
    assert_eq!(inputs.len(), 2, "Auto 压缩前后各调用一次 Context::prepare");
    assert_eq!(inputs[0].latest_compaction, None);
    assert!(inputs[0].last_usage.is_some());
    assert_eq!(inputs[1].latest_compaction, Some(record));
    assert_eq!(inputs[1].last_usage, None, "压缩成功后必须重置 last_usage");

    let status_count = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::ContextStatusUpdated { step_index: 0, .. }))
        .count();
    assert_eq!(status_count, 2);

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].context_through_seq, Some(4));
    assert!(!traces[0].context_hard_truncated);
    assert_eq!(traces[0].context_compaction_id.as_deref(), Some("cmp-auto"));
}

#[test]
fn path1_pre_output_overflow_http_and_sse_error_retry_same_step_without_duplicating_step_started() {
    for first_step in [
        ScriptStep::PreStreamError(overflow_err()),
        ScriptStep::PreBlockSseError {
            err: overflow_err(),
        },
    ] {
        let record = sample_record("cmp-p1", "s-p1");
        let ctx = MockContext::new(Vec::new(), vec![Ok(Some(record))]);
        let storage = MemoryTestStorage::new(Vec::new());
        let provider = QueueProvider::new(vec![
            first_step,
            ScriptStep::Text(
                "恢复成功".into(),
                TokenUsage {
                    input_tokens: 800,
                    output_tokens: 20,
                    ..Default::default()
                },
            ),
        ]);
        let runtime = AgentRuntime::new(provider.clone())
            .with_storage(storage)
            .with_context(ctx);
        let mut events = Vec::new();
        let res = block_on_timeout(runtime.run_turn_with_sink(
            TurnRequest::new("s-p1", "claude-sonnet-4-5", vec![user_msg("hi")]),
            CancelSource::new().token(),
            |e| events.push(e.clone()),
        ))
        .expect("Path 1 恢复应成功");
        assert_eq!(res.outcome, RunOutcome::Completed);
        assert_eq!(provider.call_count(), 2);
        let step_started_count = events
            .iter()
            .filter(|e| matches!(e, AgentEvent::StepStarted { step_index: 0, .. }))
            .count();
        assert_eq!(step_started_count, 1, "同步号重试不得重复发出 StepStarted");
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ContextCompacted {
                record,
                ..
            } if record.details.trigger_kind == CompactionTriggerKind::OverflowRecovery
        )));
    }

    // 同一步再次超窗（第 2 次）：不得无限恢复，直接失败中止
    let ctx = MockContext::new(
        Vec::new(),
        vec![Ok(Some(sample_record("cmp-1", "s-p1-lim")))],
    );
    let provider = QueueProvider::new(vec![
        ScriptStep::PreStreamError(overflow_err()),
        ScriptStep::PreStreamError(overflow_err()),
    ]);
    let runtime = AgentRuntime::new(provider.clone()).with_context(ctx);
    let err = block_on_timeout(runtime.run_turn(
        TurnRequest::new("s-p1-lim", "claude-sonnet-4-5", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect_err("同步二次超窗必须失败");
    assert!(err.is_context_window_exceeded());
    assert_eq!(provider.call_count(), 2);
}

#[test]
fn path2_stop_reason_overflow_skips_message_persists_trace_and_advances_step_index() {
    let record = sample_record("cmp-p2", "s-p2");
    let ctx = MockContext::new(Vec::new(), vec![Ok(Some(record))]);
    let storage = MemoryTestStorage::new(Vec::new());
    let provider = QueueProvider::new(vec![
        ScriptStep::StopReasonOverflow {
            partial_text: "半截输出".into(),
        },
        ScriptStep::Text(
            "真正回复".into(),
            TokenUsage {
                input_tokens: 900,
                output_tokens: 30,
                ..Default::default()
            },
        ),
    ]);
    let runtime = AgentRuntime::new(provider.clone())
        .with_storage(storage.clone())
        .with_context(ctx);
    let mut req = TurnRequest::new("s-p2", "claude-sonnet-4-5", vec![user_msg("hi")]);
    // 故意设 max_steps = 1，验证 Path 2 步号推进但仅统计正常完结步数
    req.max_steps = Some(NonZeroU32::new(1).expect("非 0"));
    let mut events = Vec::new();
    let res = block_on_timeout(
        runtime.run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
    )
    .expect("Path 2 恢复后第 1 步应完成");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert_eq!(res.steps_completed, 1);
    assert_eq!(provider.call_count(), 2);

    // 数据库中只保留 user(0) + recovery assistant(1)，绝无半截溢出消息
    let msgs = storage.messages();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].message.role, Role::Assistant);
    assert_eq!(
        msgs[1].message.content,
        vec![ContentBlock::Text {
            text: "真正回复".into()
        }]
    );

    let traces = storage.traces();
    assert_eq!(traces.len(), 2);
    assert_eq!(traces[0].step_index, 0);
    assert_eq!(
        traces[0].stop_reason,
        Some(StopReason::ContextWindowExceeded)
    );
    assert_eq!(traces[0].context_through_seq, None);
    assert_eq!(traces[1].step_index, 1);
    assert_eq!(traces[1].context_through_seq, Some(1));

    assert!(matches!(
        events[2],
        AgentEvent::StepStarted { step_index: 0, .. }
    ));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::StepFinished {
            step_index: 0,
            stop_reason: Some(StopReason::ContextWindowExceeded),
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::StepStarted { step_index: 1, .. }))
    );
}

#[test]
fn mid_stream_overflow_after_block_output_does_not_replay() {
    let ctx = MockContext::new(Vec::new(), vec![Ok(Some(sample_record("c", "s-mid")))]);
    let provider = QueueProvider::new(vec![ScriptStep::MidStreamError {
        partial_text: "已流出文本".into(),
        err: overflow_err(),
    }]);
    let runtime = AgentRuntime::new(provider.clone()).with_context(ctx.clone());
    let err = block_on_timeout(runtime.run_turn(
        TurnRequest::new("s-mid", "claude-sonnet-4-5", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect_err("流中输出后报错不得重放恢复");
    assert!(err.is_context_window_exceeded());
    assert_eq!(provider.call_count(), 1);
    assert_eq!(ctx.compact_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn compaction_cancel_returns_cancelled_without_falling_back_to_layer3() {
    let cancel = CancelSource::new();
    let ctx = Arc::new(MockContext {
        prepare_inputs: Mutex::new(Vec::new()),
        prepare_telemetries: Mutex::new(
            vec![ContextTelemetry {
                compaction_recommended: true,
                applied_hard_truncate: true,
                ..Default::default()
            }]
            .into(),
        ),
        compact_calls: AtomicUsize::new(0),
        compact_outcomes: Mutex::new(VecDeque::new()),
        cancel_inside_compact: Some(cancel.clone()),
    });
    let provider = QueueProvider::new(vec![ScriptStep::Text(
        "不应到达".into(),
        TokenUsage::default(),
    )]);
    let runtime = AgentRuntime::new(provider.clone()).with_context(ctx);
    let mut req = TurnRequest::new("s-cancel", "claude-sonnet-4-5", vec![user_msg("hi")]);
    req.auto_compact_enabled = Some(true);
    let res =
        block_on_timeout(runtime.run_turn(req, cancel.token())).expect("取消返回 Ok(Cancelled)");
    assert_eq!(res.outcome, RunOutcome::Cancelled);
    assert_eq!(provider.call_count(), 0, "取消压缩后绝不可回落继续调用模型");
}

#[test]
fn two_consecutive_compaction_failures_trip_circuit_breaker_for_rest_of_turn() {
    let ctx = MockContext::new(
        vec![
            ContextTelemetry {
                compaction_recommended: true,
                applied_hard_truncate: true,
                ..Default::default()
            },
            ContextTelemetry {
                compaction_recommended: true,
                applied_hard_truncate: true,
                ..Default::default()
            },
            ContextTelemetry {
                compaction_recommended: true,
                applied_hard_truncate: true,
                ..Default::default()
            },
        ],
        vec![
            Err(CoreError::Context {
                message: "fail 1".into(),
            }),
            Err(CoreError::Context {
                message: "fail 2".into(),
            }),
        ],
    );
    let provider = QueueProvider::new(vec![
        ScriptStep::ToolCall {
            id: "t1".into(),
            name: "stub".into(),
            usage: TokenUsage {
                input_tokens: 1_000,
                output_tokens: 10,
                ..Default::default()
            },
        },
        ScriptStep::ToolCall {
            id: "t2".into(),
            name: "stub".into(),
            usage: TokenUsage {
                input_tokens: 1_200,
                output_tokens: 10,
                ..Default::default()
            },
        },
        ScriptStep::Text("第3步靠Layer3完成".into(), TokenUsage::default()),
    ]);
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::new(StubTool { name: "stub" })])
        .with_context(ctx.clone());
    let mut req = TurnRequest::new("s-cb", "claude-sonnet-4-5", vec![user_msg("hi")]);
    req.auto_compact_enabled = Some(true);
    let mut events = Vec::new();
    let res = block_on_timeout(
        runtime.run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
    )
    .expect("熔断后靠 Layer 3 兜底仍可完成");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert_eq!(
        ctx.compact_calls.load(Ordering::SeqCst),
        2,
        "第 3 步必须触发 2 次连续失败熔断不再调 compact"
    );
    let failed_events = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::ContextCompactionFailed { .. }))
        .count();
    assert_eq!(failed_events, 2);
}

#[test]
fn last_usage_discipline_updates_on_normal_step_and_resets_on_hard_truncate_or_zero_usage() {
    let ctx = MockContext::new(
        vec![
            // step 0: 正常未硬裁剪 -> step 1 收到 Some(LastStepUsage)
            ContextTelemetry {
                applied_hard_truncate: false,
                ..Default::default()
            },
            // step 1: 触发硬裁剪 -> step 2 重置为 None
            ContextTelemetry {
                applied_hard_truncate: true,
                ..Default::default()
            },
            // step 2: 未硬裁剪但返回零 input_tokens -> step 3 仍为 None
            ContextTelemetry {
                applied_hard_truncate: false,
                ..Default::default()
            },
            // step 3: 结束
            ContextTelemetry {
                applied_hard_truncate: false,
                ..Default::default()
            },
        ],
        Vec::new(),
    );
    let provider = QueueProvider::new(vec![
        ScriptStep::ToolCall {
            id: "t0".into(),
            name: "stub".into(),
            usage: TokenUsage {
                input_tokens: 1_500,
                output_tokens: 50,
                reasoning_tokens: Some(12),
                ..Default::default()
            },
        },
        ScriptStep::ToolCall {
            id: "t1".into(),
            name: "stub".into(),
            usage: TokenUsage {
                input_tokens: 2_000,
                output_tokens: 60,
                ..Default::default()
            },
        },
        ScriptStep::ToolCall {
            id: "t2".into(),
            name: "stub".into(),
            usage: TokenUsage {
                input_tokens: 0,
                output_tokens: 25,
                ..Default::default()
            },
        },
        ScriptStep::Text(
            "完成".into(),
            TokenUsage {
                input_tokens: 3_000,
                output_tokens: 10,
                ..Default::default()
            },
        ),
    ]);
    let storage = MemoryTestStorage::new(Vec::new());
    let runtime = AgentRuntime::new(provider)
        .with_storage(storage.clone())
        .with_tools(vec![Arc::new(StubTool { name: "stub" })])
        .with_context(ctx.clone());
    let res = block_on_timeout(runtime.run_turn(
        TurnRequest::new("s-lu", "claude-sonnet-4-5", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect("多步执行成功");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let inputs = ctx.inputs();
    assert_eq!(inputs[0].last_usage, None);
    assert_eq!(
        inputs[1].last_usage,
        Some(LastStepUsage {
            through_seq: 1,
            input_tokens: 1_500,
            output_tokens: 50,
            reasoning_tokens: 12,
        })
    );
    assert_eq!(
        inputs[2].last_usage, None,
        "硬裁剪步骤后必须清空 last_usage"
    );
    assert_eq!(
        inputs[3].last_usage, None,
        "零 input_tokens 后不得更新 last_usage"
    );

    let traces = storage.traces();
    assert_eq!(traces.len(), 4);
    assert_eq!(
        traces[0].request_model.as_deref(),
        Some("claude-sonnet-4-5")
    );
    assert!(traces[0].context_fingerprint.is_some());
    assert_eq!(traces[0].context_through_seq, Some(1));
    assert!(!traces[0].context_hard_truncated);
    assert_eq!(traces[1].context_through_seq, Some(3));
    assert!(traces[1].context_hard_truncated);
    assert_eq!(traces[3].context_through_seq, Some(7));
}

#[test]
fn path2_overflow_guards_against_repeated_overflow_and_respects_cancel_during_recovery() {
    // 1. Step 0 Path 2 恢复推进至 step 1 后再次遇到 StopReason::ContextWindowExceeded（与 PreOutputOverflow）必须立即失败，compact 仅调用 1 次。
    for second_step in [
        ScriptStep::StopReasonOverflow {
            partial_text: "二次溢出".into(),
        },
        ScriptStep::PreStreamError(overflow_err()),
    ] {
        let ctx = MockContext::new(
            Vec::new(),
            vec![Ok(Some(sample_record("cmp-once", "s-reovf")))],
        );
        let storage = MemoryTestStorage::new(Vec::new());
        let provider = QueueProvider::new(vec![
            ScriptStep::StopReasonOverflow {
                partial_text: "首次溢出".into(),
            },
            second_step,
        ]);
        let runtime = AgentRuntime::new(provider.clone())
            .with_storage(storage.clone())
            .with_context(ctx.clone());
        let err = block_on_timeout(runtime.run_turn(
            TurnRequest::new("s-reovf", "claude-sonnet-4-5", vec![user_msg("hi")]),
            CancelSource::new().token(),
        ))
        .expect_err("Path 2 恢复后二次超窗必须直接失败防死循环");
        assert!(err.is_context_window_exceeded());
        assert_eq!(provider.call_count(), 2);
        assert_eq!(
            ctx.compact_calls.load(Ordering::SeqCst),
            1,
            "awaiting_overflow_retry 必须阻止二次调用 compact"
        );
        assert_eq!(storage.messages().len(), 1, "仅保留初始 User 消息");
    }

    // 2. Path 2 进入 OverflowRecovery 压缩期间收到 CancelToken 取消：立即返回 Cancelled 且仅保留 Step 0 Trace。
    let cancel = CancelSource::new();
    let ctx = Arc::new(MockContext {
        prepare_inputs: Mutex::new(Vec::new()),
        prepare_telemetries: Mutex::new(VecDeque::new()),
        compact_calls: AtomicUsize::new(0),
        compact_outcomes: Mutex::new(VecDeque::new()),
        cancel_inside_compact: Some(cancel.clone()),
    });
    let storage = MemoryTestStorage::new(Vec::new());
    let provider = QueueProvider::new(vec![
        ScriptStep::StopReasonOverflow {
            partial_text: "溢出半截".into(),
        },
        ScriptStep::Text("不应继续".into(), TokenUsage::default()),
    ]);
    let runtime = AgentRuntime::new(provider.clone())
        .with_storage(storage.clone())
        .with_context(ctx);
    let res = block_on_timeout(runtime.run_turn(
        TurnRequest::new("s-p2-cancel", "claude-sonnet-4-5", vec![user_msg("hi")]),
        cancel.token(),
    ))
    .expect("Path 2 压缩取消应返回 Ok(Cancelled)");
    assert_eq!(res.outcome, RunOutcome::Cancelled);
    assert_eq!(provider.call_count(), 1);
    let traces = storage.traces();
    assert_eq!(
        traces.len(),
        1,
        "仅保留 Step 0 已提交的 ContextWindowExceeded Trace"
    );
    assert_eq!(
        traces[0].stop_reason,
        Some(StopReason::ContextWindowExceeded)
    );
    assert_eq!(traces[0].context_through_seq, None);
    let outcomes = storage.outcomes();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].outcome, RunOutcome::Cancelled);
}

#[test]
fn circuit_breaker_after_two_auto_failures_also_blocks_overflow_recovery() {
    for final_step in [
        ScriptStep::PreStreamError(overflow_err()),
        ScriptStep::StopReasonOverflow {
            partial_text: "熔断后超窗".into(),
        },
    ] {
        let ctx = MockContext::new(
            vec![
                ContextTelemetry {
                    compaction_recommended: true,
                    applied_hard_truncate: true,
                    ..Default::default()
                },
                ContextTelemetry {
                    compaction_recommended: true,
                    applied_hard_truncate: true,
                    ..Default::default()
                },
                // 第 3 步先令 Auto 不推荐（测试仅由超窗路径直入 OverflowRecovery 时的熔断判断）
                ContextTelemetry {
                    compaction_recommended: false,
                    applied_hard_truncate: false,
                    ..Default::default()
                },
            ],
            vec![
                Err(CoreError::Context {
                    message: "fail 1".into(),
                }),
                Err(CoreError::Context {
                    message: "fail 2".into(),
                }),
            ],
        );
        let provider = QueueProvider::new(vec![
            ScriptStep::ToolCall {
                id: "t1".into(),
                name: "stub".into(),
                usage: TokenUsage::default(),
            },
            ScriptStep::ToolCall {
                id: "t2".into(),
                name: "stub".into(),
                usage: TokenUsage::default(),
            },
            final_step,
        ]);
        let runtime = AgentRuntime::new(provider.clone())
            .with_tools(vec![Arc::new(StubTool { name: "stub" })])
            .with_context(ctx.clone());
        let mut req = TurnRequest::new("s-cb-ovf", "claude-sonnet-4-5", vec![user_msg("hi")]);
        req.auto_compact_enabled = Some(true);
        let err = block_on_timeout(runtime.run_turn(req, CancelSource::new().token()))
            .expect_err("熔断后超窗必须直接失败");
        assert!(err.is_context_window_exceeded());
        assert_eq!(
            ctx.compact_calls.load(Ordering::SeqCst),
            2,
            "consecutive_compaction_failures >= 2 必须同步阻止 Path 1 与 Path 2 OverflowRecovery"
        );
    }
}

struct BillingTestCostCalculator {
    seen: Mutex<Vec<(String, Option<String>, TokenUsage)>>,
}

impl BillingTestCostCalculator {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
        })
    }
}

impl CostCalculator for BillingTestCostCalculator {
    fn calculate_cost_micro_usd(
        &self,
        request_model: &str,
        effective_model: Option<&str>,
        usage: &TokenUsage,
    ) -> Option<u64> {
        lock_unpoisoned(&self.seen).push((
            request_model.to_owned(),
            effective_model.map(str::to_owned),
            *usage,
        ));
        match effective_model.unwrap_or(request_model) {
            "rewritten-model" => Some(usage.input_tokens * 2 + usage.output_tokens * 5),
            "free-model" => Some(0),
            _ => None,
        }
    }
}

#[test]
fn cost_calculator_persists_step_and_compaction_costs_across_completion_and_tool_abort() {
    struct RewriteModelAndFailToolHook;

    impl Hook for RewriteModelAndFailToolHook {
        fn before_model<'a>(
            &'a self,
            step: u32,
            request: &'a mut ModelRequest,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            if step == 0 {
                request.model = "rewritten-model".into();
            }
            Box::pin(std::future::ready(Ok(())))
        }
    }

    struct FailTool;

    impl Tool for FailTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "fail_tool".into(),
                description: "fail".into(),
                input_schema: json!({ "type": "object" }),
                strict: None,
            }
        }
        fn execute(
            &self,
            _call: ToolCallContext,
            _cancel: CancelToken,
            _progress: ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(std::future::ready(Err(CoreError::Internal {
                message: "tool boom".into(),
            })))
        }
    }

    // 1. Auto-compaction + Path-1 overflow retry + tool completion + tool-phase abort
    let mut cmp_record = sample_record("cmp-billed", "s-bill");
    cmp_record.details.trigger_kind = CompactionTriggerKind::Auto;
    cmp_record.details.model = Some("rewritten-model".into());
    cmp_record.details.usage = Some(TokenUsage {
        input_tokens: 100,
        output_tokens: 20,
        ..Default::default()
    });
    let ctx = MockContext::new(
        vec![
            ContextTelemetry {
                compaction_recommended: true,
                ..Default::default()
            },
            ContextTelemetry::default(),
            ContextTelemetry::default(),
        ],
        vec![Ok(Some(cmp_record))],
    );
    let storage = MemoryTestStorage::new(vec![StoredMessage {
        id: "u0".into(),
        session_id: "s-bill".into(),
        seq: 0,
        message: user_msg("old"),
        created_at_ms: 1,
    }]);
    let calc = BillingTestCostCalculator::new();
    let provider = QueueProvider::new(vec![
        // Step 0 先遇到 PreStreamError(overflow) 触发 Path-1? 改为先测 Auto + ToolCall 后 Step 1 FailTool
        ScriptStep::ToolCall {
            id: "tc-1".into(),
            name: "fail_tool".into(),
            usage: TokenUsage {
                input_tokens: 300,
                output_tokens: 40,
                ..Default::default()
            },
        },
    ]);
    let runtime = AgentRuntime::new(provider)
        .with_storage(storage.clone())
        .with_context(ctx)
        .with_tools(vec![Arc::new(FailTool)])
        .with_hooks(vec![Arc::new(RewriteModelAndFailToolHook)])
        .with_cost_calculator(Arc::clone(&calc) as Arc<dyn CostCalculator>);

    let mut req = TurnRequest::new("s-bill", "original-model", vec![user_msg("go")]);
    req.auto_compact_enabled = Some(true);
    let mut events = Vec::new();
    let _ = block_on_timeout(
        runtime.run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
    )
    .expect_err("FailTool 应终止运行");

    // 压缩记录必须已落盘带费用（100*2 + 20*5 = 300），且 ContextCompacted 流事件携带同值
    let compactions = storage.compactions();
    assert_eq!(compactions.len(), 1);
    assert_eq!(compactions[0].details.cost_micro_usd, Some(300));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ContextCompacted { record, .. } if record.details.cost_micro_usd == Some(300)
    )));

    // ModelCompleted 后 FailTool 报错中止，aborted TraceEntry 仍须锁存本步已产生的费用（300*2 + 40*5 = 800）
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].cost_micro_usd, Some(800));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ModelCompleted {
            cost_micro_usd: Some(800),
            ..
        }
    )));
    let seen = lock_unpoisoned(&calc.seen);
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "original-model");
    assert_eq!(seen[0].1.as_deref(), Some("rewritten-model"));
    assert_eq!(seen[1].0, "rewritten-model");
    assert_eq!(seen[1].1.as_deref(), Some("rewritten-model"));
    drop(seen);
}

#[test]
fn cost_calculator_handles_pre_stream_error_free_model_and_retry() {
    let calc = BillingTestCostCalculator::new();

    // 1. 流式中断于 ModelCompleted 之前：TraceEntry.cost_micro_usd 必须保持 None
    let storage2 = MemoryTestStorage::new(Vec::new());
    let runtime2 = AgentRuntime::new(QueueProvider::new(vec![ScriptStep::PreStreamError(
        CoreError::Provider {
            message: "auth failed".into(),
            status_code: Some(401),
            retryable: false,
            code: None,
        },
    )]))
    .with_storage(storage2.clone())
    .with_cost_calculator(Arc::clone(&calc) as Arc<dyn CostCalculator>);
    let _ = block_on_timeout(runtime2.run_turn(
        TurnRequest::new("s-pre-err", "free-model", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect_err("401 应失败");
    assert_eq!(storage2.traces()[0].cost_micro_usd, None);

    // 2. 免费模型（Some(0)）在 StepFinished 与 TraceEntry 中均严格保留 Some(0)
    let storage3 = MemoryTestStorage::new(Vec::new());
    let runtime3 = AgentRuntime::new(QueueProvider::new(vec![ScriptStep::Text(
        "free".into(),
        TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            ..Default::default()
        },
    )]))
    .with_storage(storage3.clone())
    .with_cost_calculator(calc);
    let mut events3 = Vec::new();
    block_on_timeout(runtime3.run_turn_with_sink(
        TurnRequest::new("s-free", "free-model", vec![user_msg("hi")]),
        CancelSource::new().token(),
        |e| events3.push(e.clone()),
    ))
    .expect("免费模型应完成");
    assert_eq!(storage3.traces()[0].cost_micro_usd, Some(0));
    assert!(events3.iter().any(|e| matches!(
        e,
        AgentEvent::StepFinished {
            cost_micro_usd: Some(0),
            ..
        }
    )));

    // 3. PreOutputOverflow 自动压缩并同步重试：Path-1 无实质输出重试后，StepFinished 与 Trace 须锁存重试步费用
    let storage4 = MemoryTestStorage::new(Vec::new());
    let ctx4 = MockContext::new(
        Vec::new(),
        vec![Ok(Some(sample_record("c-retry", "s-retry")))],
    );
    let calc4 = BillingTestCostCalculator::new();
    let runtime4 = AgentRuntime::new(QueueProvider::new(vec![
        ScriptStep::PreStreamError(overflow_err()),
        ScriptStep::Text(
            "retried-ok".into(),
            TokenUsage {
                input_tokens: 15,
                output_tokens: 20,
                ..Default::default()
            },
        ),
    ]))
    .with_storage(storage4.clone())
    .with_context(ctx4)
    .with_cost_calculator(calc4);
    let mut events4 = Vec::new();
    block_on_timeout(runtime4.run_turn_with_sink(
        TurnRequest::new("s-retry", "rewritten-model", vec![user_msg("hi")]),
        CancelSource::new().token(),
        |e| events4.push(e.clone()),
    ))
    .expect("PreOutputOverflow 同步重试应完成");
    // 预期费用：15*2 + 20*5 = 130
    assert_eq!(storage4.traces().len(), 1);
    assert_eq!(storage4.traces()[0].cost_micro_usd, Some(130));
    assert!(events4.iter().any(|e| matches!(
        e,
        AgentEvent::StepFinished {
            step_index: 0,
            cost_micro_usd: Some(130),
            ..
        }
    )));
}

#[test]
fn step_trace_records_rewritten_request_model_and_context_fingerprint_after_before_model_hook() {
    struct RewriteModelAndContextHook {
        extra_tool: ToolDefinition,
    }
    impl Hook for RewriteModelAndContextHook {
        fn before_model<'a>(
            &'a self,
            _step_index: u32,
            request: &'a mut ModelRequest,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            request.model = "rewritten-alias".into();
            request.system = Some("hook-injected-system".into());
            request.tools.push(self.extra_tool.clone());
            Box::pin(std::future::ready(Ok(())))
        }
    }

    struct DatedModelProvider;
    impl ModelProvider for DatedModelProvider {
        fn id(&self) -> &str {
            "dated-model"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            _request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            let events = vec![
                Ok(ModelStreamEvent::MessageStart {
                    response_id: Some("resp-dated".into()),
                    model: Some("rewritten-alias-2026-05-01".into()),
                    usage: None,
                }),
                Ok(ModelStreamEvent::BlockStart {
                    index: 0,
                    kind: StreamBlockKind::Text,
                }),
                Ok(ModelStreamEvent::BlockDelta {
                    index: 0,
                    delta: StreamBlockDelta::Text("ok".into()),
                }),
                Ok(ModelStreamEvent::BlockStop { index: 0 }),
                Ok(ModelStreamEvent::MessageDelta {
                    stop_reason: Some(StopReason::EndTurn),
                    usage: Some(PartialUsage {
                        input_tokens: Some(420),
                        output_tokens: Some(30),
                        ..Default::default()
                    }),
                }),
                Ok(ModelStreamEvent::MessageStop),
            ];
            Box::pin(std::future::ready(Ok(
                Box::pin(VecEventStream(events.into())) as ModelStream,
            )))
        }
    }

    let base_tool = StubTool { name: "base_tool" };
    let extra_tool = ToolDefinition {
        name: "hook_tool".into(),
        description: "injected by before_model".into(),
        input_schema: serde_json::json!({"type": "object"}),
        strict: Some(true),
    };
    let expected_tools = vec![base_tool.definition(), extra_tool.clone()];
    let expected_fp = agent_core::compute_context_fingerprint(
        ProtocolKind::AnthropicMessages,
        Some("hook-injected-system"),
        &expected_tools,
    );

    let storage = MemoryTestStorage::new(Vec::new());
    let runtime = AgentRuntime::new(Arc::new(DatedModelProvider))
        .with_storage(storage.clone())
        .with_tools(vec![Arc::new(base_tool)])
        .with_hooks(vec![Arc::new(RewriteModelAndContextHook { extra_tool })]);

    let res = block_on_timeout(runtime.run_turn(
        TurnRequest::new("s-hook-fp", "initial-model", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect("钩子改写模型与上下文后应正常完成");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(
        traces[0].request_model.as_deref(),
        Some("rewritten-alias"),
        "request_model 须锁定 before_model 改写后的请求名，不得被上游带日期模型名覆盖"
    );
    assert_eq!(
        traces[0].model.as_deref(),
        Some("rewritten-alias-2026-05-01"),
        "model 应保留上游返回的实际模型名"
    );
    assert_eq!(
        traces[0].context_fingerprint.as_deref(),
        Some(expected_fp.as_str()),
        "context_fingerprint 必须基于 before_model 钩子改写后的 protocol/system/tools 计算"
    );
}

struct ObservingContext {
    hard_truncate_prepare: bool,
    observed: Arc<Mutex<Vec<PostModelContextInput>>>,
}

impl Context for ObservingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let hard = self.hard_truncate_prepare;
        Box::pin(std::future::ready(Ok(PreparedContext {
            system: input.system,
            messages: input.history.into_iter().map(|m| m.message).collect(),
            telemetry: ContextTelemetry {
                used_tokens: 1_000,
                breakdown: ContextTokenBreakdown {
                    conversation_tokens: 1_000,
                    ..Default::default()
                },
                window_tokens: 100_000,
                window_tokens_known: true,
                input_budget_tokens: 90_000,
                auto_compact_threshold_tokens: 76_500,
                usage_source: if input.last_usage.is_some() && !hard {
                    ContextUsageSource::ExactPlusDelta
                } else {
                    ContextUsageSource::Estimated
                },
                compaction_recommended: false,
                applied_micro_prune: false,
                applied_hard_truncate: hard,
            },
        })))
    }

    fn observe_step_usage(&self, input: PostModelContextInput) -> Option<ContextTelemetry> {
        let carried = input
            .usage
            .output_tokens
            .saturating_sub(input.usage.reasoning_tokens.unwrap_or(0));
        let used = input.usage.input_tokens.saturating_add(carried);
        lock_unpoisoned(&self.observed).push(input);
        Some(ContextTelemetry {
            used_tokens: used,
            breakdown: ContextTokenBreakdown {
                conversation_tokens: used,
                ..Default::default()
            },
            window_tokens: 100_000,
            window_tokens_known: true,
            input_budget_tokens: 90_000,
            auto_compact_threshold_tokens: 76_500,
            usage_source: ContextUsageSource::Exact,
            compaction_recommended: false,
            applied_micro_prune: false,
            applied_hard_truncate: false,
        })
    }
}

#[test]
fn post_model_exact_context_emitted_in_order_and_forwards_before_model_rewrites() {
    struct RewriteBeforeModelHook {
        extra_tool: ToolDefinition,
    }
    impl Hook for RewriteBeforeModelHook {
        fn before_model<'a>(
            &'a self,
            _step: u32,
            request: &'a mut ModelRequest,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            request.model = "rewritten-model".into();
            request.system = Some("hook-system".into());
            request.max_tokens = Some(2_048);
            request.tools.push(self.extra_tool.clone());
            Box::pin(std::future::ready(Ok(())))
        }
    }

    let extra_tool = ToolDefinition {
        name: "hook_extra".into(),
        description: "hook injected".into(),
        input_schema: json!({"type": "object"}),
        strict: None,
    };
    let observed = Arc::new(Mutex::new(Vec::new()));
    let ctx = Arc::new(ObservingContext {
        hard_truncate_prepare: false,
        observed: Arc::clone(&observed),
    });
    let storage = MemoryTestStorage::new(Vec::new());
    block_on_timeout(storage.append_compaction(&sample_record("cmp-post", "s-post-order")))
        .expect("写入前序压缩检查点应成功");
    let provider = QueueProvider::new(vec![
        ScriptStep::ToolCall {
            id: "tu-post-1".into(),
            name: "echo".into(),
            usage: TokenUsage {
                input_tokens: 10_000,
                output_tokens: 1_200,
                reasoning_tokens: Some(400),
                ..Default::default()
            },
        },
        ScriptStep::Text(
            "完成两步".into(),
            TokenUsage {
                input_tokens: 14_500,
                output_tokens: 300,
                ..Default::default()
            },
        ),
    ]);
    let runtime = AgentRuntime::new(provider)
        .with_storage(storage)
        .with_context(ctx)
        .with_tools(vec![Arc::new(StubTool { name: "echo" })])
        .with_hooks(vec![Arc::new(RewriteBeforeModelHook {
            extra_tool: extra_tool.clone(),
        })]);

    let mut events = Vec::new();
    let res = block_on_timeout(runtime.run_turn_with_sink(
        TurnRequest::new("s-post-order", "orig-model", vec![user_msg("执行两步")]),
        CancelSource::new().token(),
        |ev| events.push(ev.clone()),
    ))
    .expect("多步工具流应成功");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let timeline: Vec<String> = events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::ContextStatusUpdated {
                step_index,
                telemetry,
                ..
            } => Some(format!(
                "ContextStatus({step_index},{:?},{})",
                telemetry.usage_source, telemetry.used_tokens
            )),
            AgentEvent::ModelCompleted { step_index, .. } => {
                Some(format!("ModelCompleted({step_index})"))
            }
            AgentEvent::ToolCallStarted { step_index, .. } => {
                Some(format!("ToolCallStarted({step_index})"))
            }
            AgentEvent::StepFinished { step_index, .. } => {
                Some(format!("StepFinished({step_index})"))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        timeline,
        vec![
            "ContextStatus(0,Estimated,1000)",
            "ModelCompleted(0)",
            "ContextStatus(0,Exact,10800)",
            "ToolCallStarted(0)",
            "StepFinished(0)",
            "ContextStatus(1,ExactPlusDelta,1000)",
            "ModelCompleted(1)",
            "ContextStatus(1,Exact,14800)",
            "StepFinished(1)",
        ]
    );
    let captured = lock_unpoisoned(&observed);
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].model, "rewritten-model");
    assert_eq!(captured[0].system.as_deref(), Some("hook-system"));
    assert_eq!(captured[0].max_output_tokens, Some(2_048));
    assert!(
        captured[0].tools.iter().any(|t| t.name == extra_tool.name),
        "PostModelContextInput.tools 必须透传 before_model 改写后的工具清单"
    );
    assert_eq!(
        captured[0]
            .latest_compaction
            .as_ref()
            .map(|c| c.id.as_str()),
        Some("cmp-post"),
        "PostModelContextInput.latest_compaction 必须透传当前最新压缩检查点"
    );
}

#[test]
fn post_model_exact_context_skips_hard_truncate_zero_usage_overflow_unmatched_and_cancel() {
    let skipped_observed = Arc::new(Mutex::new(Vec::new()));

    // 1. 硬裁剪步不得补发步末 Exact 遥测。
    let hard_runtime = AgentRuntime::new(QueueProvider::new(vec![ScriptStep::Text(
        "硬裁剪后回复".into(),
        TokenUsage {
            input_tokens: 9_000,
            output_tokens: 100,
            ..Default::default()
        },
    )]))
    .with_storage(MemoryTestStorage::new(Vec::new()))
    .with_context(Arc::new(ObservingContext {
        hard_truncate_prepare: true,
        observed: Arc::clone(&skipped_observed),
    }));
    let _ = block_on_timeout(hard_runtime.run_turn(
        TurnRequest::new("s-hard-skip", "m", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect("硬裁剪步应完成");
    assert!(lock_unpoisoned(&skipped_observed).is_empty());

    // 2. input_tokens == 0 不得补发步末 Exact 遥测。
    let zero_runtime = AgentRuntime::new(QueueProvider::new(vec![ScriptStep::Text(
        "零用量回复".into(),
        TokenUsage::default(),
    )]))
    .with_storage(MemoryTestStorage::new(Vec::new()))
    .with_context(Arc::new(ObservingContext {
        hard_truncate_prepare: false,
        observed: Arc::clone(&skipped_observed),
    }));
    let _ = block_on_timeout(zero_runtime.run_turn(
        TurnRequest::new("s-zero-skip", "m", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect("零用量步应完成");
    assert!(lock_unpoisoned(&skipped_observed).is_empty());

    // 3. 非 ToolUse 终步（MaxTokens）含未执行 ToolUse 不得补发 Exact。
    struct MaxTokensWithToolUseProvider;
    impl ModelProvider for MaxTokensWithToolUseProvider {
        fn id(&self) -> &'static str {
            "max-tokens-tool"
        }
        fn protocol(&self) -> ProtocolKind {
            ProtocolKind::AnthropicMessages
        }
        fn stream(
            &self,
            _request: ModelRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
            let events = vec![
                Ok(ModelStreamEvent::BlockStart {
                    index: 0,
                    kind: StreamBlockKind::ToolUse {
                        id: "tu-unmatched".into(),
                        name: "echo".into(),
                    },
                }),
                Ok(ModelStreamEvent::BlockDelta {
                    index: 0,
                    delta: StreamBlockDelta::ToolInputJson("{}".into()),
                }),
                Ok(ModelStreamEvent::BlockStop { index: 0 }),
                Ok(ModelStreamEvent::MessageDelta {
                    stop_reason: Some(StopReason::MaxTokens),
                    usage: Some(PartialUsage {
                        input_tokens: Some(8_000),
                        output_tokens: Some(400),
                        ..Default::default()
                    }),
                }),
                Ok(ModelStreamEvent::MessageStop),
            ];
            Box::pin(std::future::ready(Ok(
                Box::pin(VecEventStream(events.into())) as ModelStream,
            )))
        }
    }
    let unmatched_runtime = AgentRuntime::new(Arc::new(MaxTokensWithToolUseProvider))
        .with_storage(MemoryTestStorage::new(Vec::new()))
        .with_context(Arc::new(ObservingContext {
            hard_truncate_prepare: false,
            observed: Arc::clone(&skipped_observed),
        }));
    let _ = block_on_timeout(unmatched_runtime.run_turn(
        TurnRequest::new("s-unmatched-skip", "m", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ))
    .expect("MaxTokens 未配对工具步应完成");
    assert!(lock_unpoisoned(&skipped_observed).is_empty());

    // 4. StopReason::ContextWindowExceeded（Path 2 超窗）不得补发 Exact。
    let overflow_runtime =
        AgentRuntime::new(QueueProvider::new(vec![ScriptStep::StopReasonOverflow {
            partial_text: "半截".into(),
        }]))
        .with_storage(MemoryTestStorage::new(Vec::new()))
        .with_context(Arc::new(ObservingContext {
            hard_truncate_prepare: false,
            observed: Arc::clone(&skipped_observed),
        }));
    let _ = block_on_timeout(overflow_runtime.run_turn(
        TurnRequest::new("s-overflow-skip", "m", vec![user_msg("hi")]),
        CancelSource::new().token(),
    ));
    assert!(lock_unpoisoned(&skipped_observed).is_empty());
}

#[test]
fn post_model_exact_context_skips_when_cancelled_on_model_completed_for_text_and_tool_steps() {
    let skipped_observed = Arc::new(Mutex::new(Vec::new()));
    struct CancelOnModelCompletedHook(CancelSource);
    impl Hook for CancelOnModelCompletedHook {
        fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
            if matches!(event, AgentEvent::ModelCompleted { .. }) {
                self.0.cancel();
            }
            Box::pin(std::future::ready(()))
        }
    }
    for (sid, step) in [
        (
            "s-cancel-text",
            ScriptStep::Text(
                "刚完即取消".into(),
                TokenUsage {
                    input_tokens: 6_000,
                    output_tokens: 120,
                    ..Default::default()
                },
            ),
        ),
        (
            "s-cancel-tool",
            ScriptStep::ToolCall {
                id: "tu-cancel-post".into(),
                name: "echo".into(),
                usage: TokenUsage {
                    input_tokens: 6_500,
                    output_tokens: 180,
                    ..Default::default()
                },
            },
        ),
    ] {
        let cancel_source = CancelSource::new();
        let cancel_token = cancel_source.token();
        let mut events = Vec::new();
        let cancel_runtime = AgentRuntime::new(QueueProvider::new(vec![step]))
            .with_storage(MemoryTestStorage::new(Vec::new()))
            .with_context(Arc::new(ObservingContext {
                hard_truncate_prepare: false,
                observed: Arc::clone(&skipped_observed),
            }))
            .with_tools(vec![Arc::new(StubTool { name: "echo" })])
            .with_hooks(vec![Arc::new(CancelOnModelCompletedHook(cancel_source))]);
        let _ = block_on_timeout(cancel_runtime.run_turn_with_sink(
            TurnRequest::new(sid, "m", vec![user_msg("hi")]),
            cancel_token,
            |ev| events.push(ev.clone()),
        ));
        assert!(lock_unpoisoned(&skipped_observed).is_empty());
        assert!(
            !events.iter().any(|ev| matches!(
                ev,
                AgentEvent::ContextStatusUpdated { telemetry, .. }
                    if telemetry.usage_source == ContextUsageSource::Exact
            )),
            "{sid} 取消分支不得发射步末 Exact ContextStatusUpdated"
        );
    }
}
