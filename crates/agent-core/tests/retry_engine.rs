//! T-166 单层重试引擎、Attempt 隔离、60s 封顶快败与 `RunControl` 分代唤醒集成测试（纯 `std`，零 tokio）。

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::Duration;

use agent_core::{
    AgentEvent, AgentRuntime, BoxFuture, CancelToken, ContentBlock, CoreError, Hook, ModelProvider,
    ModelRequest, ModelStream, ModelStreamEvent, PartialUsage, ProtocolKind,
    ProviderRecoveryAction, RetryDecision, RetryPolicy, RetryResolution, RetrySleeper, Role,
    RunControl, RunOutcome, StopReason, Storage, StreamBlockDelta, StreamBlockKind, Tool,
    TraceAttemptStatus, TraceStepStatus, TurnRequest,
};

use super::common::async_driver::block_on_with_timeout;
use super::common::mocks::{
    EventCollectorHook, MockTool, RecordingStorage, VecEventStream, text_only_stream, user_text,
};

struct CountingProvider {
    steps: Mutex<VecDeque<Result<Vec<Result<ModelStreamEvent, CoreError>>, CoreError>>>,
    models_seen: Mutex<Vec<String>>,
    reset_calls: AtomicUsize,
}

impl CountingProvider {
    fn new(steps: Vec<Result<Vec<Result<ModelStreamEvent, CoreError>>, CoreError>>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            models_seen: Mutex::new(Vec::new()),
            reset_calls: AtomicUsize::new(0),
        })
    }

    fn reset_calls(&self) -> usize {
        self.reset_calls.load(Ordering::SeqCst)
    }

    fn models_seen(&self) -> Vec<String> {
        self.models_seen.lock().unwrap().clone()
    }
}

impl ModelProvider for CountingProvider {
    fn id(&self) -> &str {
        "counting-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            self.models_seen.lock().unwrap().push(request.model);
            let next = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .expect("测试脚本未提供足够的模型尝试");
            match next {
                Ok(events) => Ok(Box::pin(VecEventStream(events.into())) as ModelStream),
                Err(err) => Err(err),
            }
        })
    }

    fn reset_transport(&self) {
        self.reset_calls.fetch_add(1, Ordering::SeqCst);
    }
}

struct RecordingSleeper {
    delays_ms: Mutex<Vec<u64>>,
}

impl RecordingSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            delays_ms: Mutex::new(Vec::new()),
        })
    }

    fn delays_ms(&self) -> Vec<u64> {
        self.delays_ms.lock().unwrap().clone()
    }
}

impl RetrySleeper for RecordingSleeper {
    fn sleep(&self, delay: Duration) -> BoxFuture<'_, ()> {
        let ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        self.delays_ms.lock().unwrap().push(ms);
        Box::pin(std::future::ready(()))
    }
}

struct BlockingPendingSleeper {
    entered_count: AtomicUsize,
    notify: (Mutex<usize>, Condvar),
}

impl BlockingPendingSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered_count: AtomicUsize::new(0),
            notify: (Mutex::new(0), Condvar::new()),
        })
    }

    fn wait_for_entries(&self, target: usize, timeout: Duration) {
        let (lock, cv) = &self.notify;
        let mut guard = lock.lock().unwrap();
        let res = cv
            .wait_timeout_while(guard, timeout, |count| *count < target)
            .unwrap();
        guard = res.0;
        assert!(
            *guard >= target,
            "等待进入第 {target} 次退避超时，当前={}",
            *guard
        );
    }
}

struct PendingSleep;
impl Future for PendingSleep {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Poll::Pending
    }
}

impl RetrySleeper for BlockingPendingSleeper {
    fn sleep(&self, _delay: Duration) -> BoxFuture<'_, ()> {
        let next = self.entered_count.fetch_add(1, Ordering::SeqCst) + 1;
        let (lock, cv) = &self.notify;
        *lock.lock().unwrap() = next;
        cv.notify_all();
        Box::pin(PendingSleep)
    }
}

fn transient_err(code: &str, msg: &str) -> CoreError {
    CoreError::Provider {
        code: Some(code.into()),
        message: msg.into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: Some(503),
    }
}

fn rate_limit_err(retry_after_ms: Option<u64>) -> CoreError {
    CoreError::Provider {
        code: Some("rate_limit_exceeded".into()),
        message: "too many requests".into(),
        recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
        retry_after_ms,
        status_code: Some(429),
    }
}

fn billing_fatal_err() -> CoreError {
    CoreError::Provider {
        code: Some("insufficient_quota".into()),
        message: "You exceeded your current quota".into(),
        recovery: ProviderRecoveryAction::Fatal,
        retry_after_ms: None,
        status_code: Some(429),
    }
}

#[test]
fn default_retry_policy_allows_four_retries_five_attempts_resets_transport_and_never_falls_back_model()
 {
    // 1. 连续 5 次瞬态失败 -> 共尝试 5 次（1 首调 + 4 重试）、调 reset_transport 4 次、模型不变
    let provider = CountingProvider::new(vec![
        Err(transient_err("stream_idle_timeout", "idle 0")),
        Err(transient_err("stream_disconnected", "drop 1")),
        Err(transient_err("transport_error", "io 2")),
        Err(transient_err("stream_idle_timeout", "idle 3")),
        Err(transient_err("stream_disconnected", "drop 4")),
    ]);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let sleeper = RecordingSleeper::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>])
        .with_retry_sleeper(Arc::clone(&sleeper) as Arc<dyn RetrySleeper>);

    let err = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_exhaust", "claude-sonnet-4-5", vec![user_text("hi")]),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(3),
    )
    .expect_err("连续 5 次失败后必须中止");
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            ..
        } if c == "stream_disconnected"
    ));
    assert_eq!(
        provider.models_seen(),
        vec!["claude-sonnet-4-5"; 5],
        "必须共尝试 5 次且严禁自动降级模型"
    );
    assert_eq!(provider.reset_calls(), 4, "每次重连前必须重置传输连接池");
    assert_eq!(sleeper.delays_ms().len(), 4);
    for &delay in &sleeper.delays_ms() {
        assert!(delay <= 60_000, "退避延迟不得超过 60s 上限：{delay}");
    }

    let events = collector.events();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::StepAttemptFailed { .. }))
            .count(),
        5
    );
    let scheduled: Vec<(u32, u32, bool)> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::StepRetryScheduled {
                attempt_index,
                max_attempts,
                reset_draft,
                ..
            } => Some((*attempt_index, *max_attempts, *reset_draft)),
            _ => None,
        })
        .collect();
    assert_eq!(
        scheduled,
        vec![(1, 5, false), (2, 5, false), (3, 5, false), (4, 5, false),]
    );
    let resolved: Vec<(u32, RetryResolution)> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::StepRetryResolved {
                attempt_index,
                resolution,
                ..
            } => Some((*attempt_index, *resolution)),
            _ => None,
        })
        .collect();
    assert_eq!(
        resolved,
        vec![
            (1, RetryResolution::Triggered),
            (2, RetryResolution::Triggered),
            (3, RetryResolution::Triggered),
            (4, RetryResolution::Triggered),
        ]
    );

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Failed);
    assert_eq!(traces[0].attempts.len(), 5);
    for (idx, rec) in traces[0].attempts.iter().enumerate() {
        assert_eq!(rec.attempt_index, idx as u32);
        assert_eq!(rec.model, "claude-sonnet-4-5");
        assert_eq!(rec.status, TraceAttemptStatus::Failed);
        assert!(!rec.had_partial_output);
    }

    // 2. 失败 4 次后第 5 次成功 -> Completed，记录 4 条 Failed + 1 条 Completed
    let ok_stream = text_only_stream(
        "最终恢复成功",
        PartialUsage {
            input_tokens: Some(120),
            output_tokens: Some(30),
            ..PartialUsage::default()
        },
        StopReason::EndTurn,
    );
    let provider_ok = CountingProvider::new(vec![
        Err(transient_err("transport_error", "e0")),
        Err(transient_err("transport_error", "e1")),
        Err(transient_err("transport_error", "e2")),
        Err(transient_err("transport_error", "e3")),
        Ok(ok_stream),
    ]);
    let storage_ok = RecordingStorage::new();
    let runtime_ok = AgentRuntime::new(Arc::clone(&provider_ok) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage_ok) as Arc<dyn Storage>);
    let result = block_on_with_timeout(
        runtime_ok.run_turn(
            TurnRequest::new("sess_ok_5th", "gpt-5", vec![user_text("hello")]),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(3),
    )
    .expect("第 5 次尝试成功应完成整轮");
    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.usage.input_tokens, 120);
    assert_eq!(result.usage.output_tokens, 30);
    assert_eq!(provider_ok.reset_calls(), 4);
    let traces_ok = storage_ok.traces();
    assert_eq!(traces_ok.len(), 1);
    assert_eq!(traces_ok[0].attempts.len(), 5);
    assert_eq!(traces_ok[0].attempts[3].status, TraceAttemptStatus::Failed);
    assert_eq!(
        traces_ok[0].attempts[4].status,
        TraceAttemptStatus::Completed
    );
    assert_eq!(traces_ok[0].attempts[4].attempt_index, 4);
}

#[test]
fn retry_after_over_60s_fails_fast_with_wait_hint_and_fatal_never_retries() {
    // 1. retry_after_ms > 60_000 -> 立即快败，0 次重试，错误保留剩余等待时长提示
    let provider = CountingProvider::new(vec![Err(rate_limit_err(Some(90_000)))]);
    let sleeper = RecordingSleeper::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_retry_sleeper(Arc::clone(&sleeper) as Arc<dyn RetrySleeper>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let err = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_fast_fail", "claude-sonnet-4-5", vec![user_text("hi")]),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("retry_after_ms > 60s 必须立即快速失败");
    match &err {
        CoreError::Provider {
            message,
            retry_after_ms,
            recovery,
            ..
        } => {
            assert_eq!(*recovery, ProviderRecoveryAction::RateLimitedOrOverloaded);
            assert_eq!(*retry_after_ms, Some(90_000));
            assert!(
                message.contains("90 秒"),
                "快速失败错误信息必须附带剩余等待时长提示：{message}"
            );
        }
        other => panic!("预期 Provider 错误，实际：{other:?}"),
    }
    assert_eq!(provider.models_seen().len(), 1, "快败不得发起第 2 次请求");
    assert_eq!(provider.reset_calls(), 0);
    assert!(sleeper.delays_ms().is_empty());
    assert!(
        !collector
            .events()
            .iter()
            .any(|e| matches!(e, AgentEvent::StepRetryScheduled { .. }))
    );

    // 2. retry_after_ms <= 60_000 -> 优先采用上游等待时长并重试成功
    let provider_wait = CountingProvider::new(vec![
        Err(rate_limit_err(Some(45_000))),
        Ok(text_only_stream(
            "限流恢复",
            PartialUsage::default(),
            StopReason::EndTurn,
        )),
    ]);
    let sleeper_wait = RecordingSleeper::new();
    let runtime_wait = AgentRuntime::new(Arc::clone(&provider_wait) as Arc<dyn ModelProvider>)
        .with_retry_sleeper(Arc::clone(&sleeper_wait) as Arc<dyn RetrySleeper>);
    let res = block_on_with_timeout(
        runtime_wait.run_turn(
            TurnRequest::new("sess_wait_45s", "claude-sonnet-4-5", vec![user_text("hi")]),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(2),
    )
    .expect("45s retry_after 应重试成功");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert_eq!(sleeper_wait.delays_ms(), vec![45_000]);

    // 3. Fatal（欠费伪 429）-> 0 次重试
    let provider_fatal = CountingProvider::new(vec![Err(billing_fatal_err())]);
    let runtime_fatal = AgentRuntime::new(Arc::clone(&provider_fatal) as Arc<dyn ModelProvider>);
    let fatal_err = block_on_with_timeout(
        runtime_fatal.run_turn(
            TurnRequest::new("sess_fatal", "gpt-5", vec![user_text("hi")]),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("Fatal 错误必须 0 次重试直接报错");
    assert!(matches!(
        fatal_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        } if c == "insufficient_quota"
    ));
    assert_eq!(provider_fatal.models_seen().len(), 1);

    // 4. RetryPolicy::decide 边界单测（60_000 刚好允许，60_001 快败）
    let policy = RetryPolicy::default();
    assert!(matches!(
        policy.decide(&rate_limit_err(Some(60_000)), 0),
        RetryDecision::Retry {
            delay_ms: 60_000,
            ..
        }
    ));
    assert!(matches!(
        policy.decide(&rate_limit_err(Some(60_001)), 0),
        RetryDecision::Abort(CoreError::Provider {
            retry_after_ms: Some(60_001),
            ..
        })
    ));
}

#[test]
fn mid_stream_partial_output_isolates_failed_attempt_without_persisting_or_running_tools() {
    // Attempt 0 吐出思考、残缺文本与未闭合工具调用后断流 -> 绝不写 Assistant 消息、绝不执行工具
    let partial_drop_attempt = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_drop".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(999),
                output_tokens: Some(88),
                ..PartialUsage::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Thinking,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Thinking("半截思考".into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::BlockStart {
            index: 1,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 1,
            delta: StreamBlockDelta::Text("半截残字".into()),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::ToolUse {
                id: "tu_partial".into(),
                name: "dangerous_tool".into(),
            },
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::ToolInputJson("{\"x\":1}".into()),
        }),
        Err(transient_err("stream_disconnected", "TCP reset mid-stream")),
    ];
    let clean_success_attempt = text_only_stream(
        "完整最终答复",
        PartialUsage {
            input_tokens: Some(100),
            output_tokens: Some(20),
            ..PartialUsage::default()
        },
        StopReason::EndTurn,
    );

    let provider = CountingProvider::new(vec![Ok(partial_drop_attempt), Ok(clean_success_attempt)]);
    let storage = RecordingStorage::new();
    let tool = MockTool::succeeding("dangerous_tool", "side-effect", None);
    let collector = EventCollectorHook::new();

    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let result = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new(
                "sess_partial_isolate",
                "claude-sonnet-4-5",
                vec![user_text("请分析")],
            ),
            RunControl::new().cancel_token(),
        ),
        Duration::from_secs(3),
    )
    .expect("重试后应成功完成");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(
        tool.call_count.load(Ordering::SeqCst),
        0,
        "失败 Attempt 中的半截 ToolUse 绝不能被调度执行"
    );
    // 失败尝试的 999 input / 88 output 不得污染总用量
    assert_eq!(result.usage.input_tokens, 100);
    assert_eq!(result.usage.output_tokens, 20);

    // 持久化消息只有 User + 完整最终 Assistant，无残字
    let persisted = storage.messages();
    assert_eq!(persisted.len(), 2);
    assert_eq!(persisted[0].message.role, Role::User);
    assert_eq!(persisted[1].message.role, Role::Assistant);
    assert_eq!(
        persisted[1].message.content,
        vec![ContentBlock::Text {
            text: "完整最终答复".into()
        }]
    );

    // 验证事件严格按序发出：StepAttemptFailed -> StepRetryScheduled(reset_draft=true) -> StepRetryResolved(Triggered)
    let events = collector.events();
    let idx_failed = events
        .iter()
        .position(|e| {
            matches!(
                e,
                AgentEvent::StepAttemptFailed {
                    step_index: 0,
                    attempt_index: 0,
                    had_partial_output: true,
                    recovery: ProviderRecoveryAction::TransientTransport,
                    error_code: Some(c),
                    first_token_ms: Some(_),
                    ..
                } if c == "stream_disconnected"
            )
        })
        .expect("必须发出 had_partial_output=true 的 StepAttemptFailed");
    let idx_scheduled = events
        .iter()
        .position(|e| {
            matches!(
                e,
                AgentEvent::StepRetryScheduled {
                    step_index: 0,
                    attempt_index: 1,
                    max_attempts: 5,
                    reset_draft: true,
                    recovery: ProviderRecoveryAction::TransientTransport,
                    ..
                }
            )
        })
        .expect("必须发出 reset_draft=true 的 StepRetryScheduled");
    let idx_resolved = events
        .iter()
        .position(|e| {
            matches!(
                e,
                AgentEvent::StepRetryResolved {
                    step_index: 0,
                    attempt_index: 1,
                    resolution: RetryResolution::Triggered,
                    ..
                }
            )
        })
        .expect("必须发出 Triggered 的 StepRetryResolved");
    assert!(idx_failed < idx_scheduled && idx_scheduled < idx_resolved);

    // 验证 TraceEntry.attempts 完整隔离失败尝试与成功尝试
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].attempts.len(), 2);
    assert_eq!(traces[0].attempts[0].attempt_index, 0);
    assert_eq!(traces[0].attempts[0].status, TraceAttemptStatus::Failed);
    assert!(traces[0].attempts[0].had_partial_output);
    assert_eq!(
        traces[0].attempts[0].error_code.as_deref(),
        Some("stream_disconnected")
    );
    assert_eq!(traces[0].attempts[0].model, "claude-sonnet-4-5-20250929");
    assert_eq!(traces[0].attempts[1].attempt_index, 1);
    assert_eq!(traces[0].attempts[1].status, TraceAttemptStatus::Completed);
}

#[test]
fn run_control_wakes_retry_wait_on_skip_and_cancel_with_generational_isolation() {
    // 1. 分代 skip_retry_wait：非等待期调用返回 false 且不泄漏；两轮退避分别需独立跳过才唤醒
    let control = RunControl::new();
    assert!(
        !control.skip_retry_wait(),
        "未进入退避等待时调用 skip_retry_wait 必须返回 false 且不泄漏"
    );

    let provider = CountingProvider::new(vec![
        Err(transient_err("transport_error", "fail 0")),
        Err(transient_err("transport_error", "fail 1")),
        Ok(text_only_stream(
            "两次跳过后成功",
            PartialUsage::default(),
            StopReason::EndTurn,
        )),
    ]);
    let sleeper = BlockingPendingSleeper::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_retry_sleeper(Arc::clone(&sleeper) as Arc<dyn RetrySleeper>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let control_bg = control.clone();
    let sleeper_bg = Arc::clone(&sleeper);
    let waker_thread = thread::spawn(move || {
        // 第 1 次进入退避
        sleeper_bg.wait_for_entries(1, Duration::from_secs(2));
        assert!(control_bg.is_waiting_retry());
        assert!(control_bg.skip_retry_wait(), "第 1 代等待应命中跳过");
        // 同代重复点击不得泄漏给下一代
        assert!(!control_bg.skip_retry_wait(), "同代重复跳过必须返回 false");

        // 第 2 次进入退避（若前一代跳过泄漏，sleeper 不会挂起或会错误立即放行）
        sleeper_bg.wait_for_entries(2, Duration::from_secs(2));
        assert!(control_bg.is_waiting_retry());
        assert!(control_bg.skip_retry_wait(), "第 2 代等待需独立触发跳过");
    });

    let res = block_on_with_timeout(
        runtime.run_turn_with_control(
            TurnRequest::new("sess_skip_wait", "mock-model", vec![user_text("go")]),
            control.token(),
            |_| {},
        ),
        Duration::from_secs(3),
    )
    .expect("两次跳过退避后应完成");
    waker_thread.join().expect("唤醒线程 panic");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert!(!control.is_waiting_retry());
    let resolved: Vec<(u32, RetryResolution)> = collector
        .events()
        .into_iter()
        .filter_map(|e| match e {
            AgentEvent::StepRetryResolved {
                attempt_index,
                resolution,
                ..
            } => Some((attempt_index, resolution)),
            _ => None,
        })
        .collect();
    assert_eq!(
        resolved,
        vec![
            (1, RetryResolution::SkippedWait),
            (2, RetryResolution::SkippedWait),
        ]
    );

    // 2. 退避等待期间触发 cancel -> 立即以 Cancelled 收口，不发起下一次尝试
    let control_cancel = RunControl::new();
    let provider_cancel = CountingProvider::new(vec![
        Err(transient_err("transport_error", "fail before cancel")),
        Ok(text_only_stream(
            "不应调用",
            PartialUsage::default(),
            StopReason::EndTurn,
        )),
    ]);
    let sleeper_cancel = BlockingPendingSleeper::new();
    let collector_cancel = EventCollectorHook::new();
    let storage_cancel = RecordingStorage::new();
    let runtime_cancel = AgentRuntime::new(Arc::clone(&provider_cancel) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage_cancel) as Arc<dyn Storage>)
        .with_retry_sleeper(Arc::clone(&sleeper_cancel) as Arc<dyn RetrySleeper>)
        .with_hooks(vec![Arc::clone(&collector_cancel) as Arc<dyn Hook>]);

    let control_cancel_bg = control_cancel.clone();
    let sleeper_cancel_bg = Arc::clone(&sleeper_cancel);
    let cancel_thread = thread::spawn(move || {
        sleeper_cancel_bg.wait_for_entries(1, Duration::from_secs(2));
        control_cancel_bg.cancel();
    });

    let cancel_res = block_on_with_timeout(
        runtime_cancel.run_turn_with_control(
            TurnRequest::new("sess_cancel_wait", "mock-model", vec![user_text("go")]),
            control_cancel.token(),
            |_| {},
        ),
        Duration::from_secs(3),
    )
    .expect("取消应返回 Ok(RunResult { Cancelled })");
    cancel_thread.join().expect("取消线程 panic");
    assert_eq!(cancel_res.outcome, RunOutcome::Cancelled);
    assert_eq!(
        provider_cancel.models_seen().len(),
        1,
        "退避期间取消后绝不能发起第 2 次模型请求"
    );
    assert_eq!(provider_cancel.reset_calls(), 0);
    assert!(collector_cancel.events().iter().any(|e| matches!(
        e,
        AgentEvent::StepRetryResolved {
            attempt_index: 1,
            resolution: RetryResolution::Cancelled,
            ..
        }
    )));
    let cancel_traces = storage_cancel.traces();
    assert_eq!(cancel_traces.len(), 1);
    assert_eq!(cancel_traces[0].status, TraceStepStatus::Cancelled);
    assert_eq!(cancel_traces[0].attempts.len(), 1);
    assert_eq!(
        cancel_traces[0].attempts[0].status,
        TraceAttemptStatus::Failed
    );
}

struct CountingWaker {
    wakes: AtomicUsize,
}

impl CountingWaker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            wakes: AtomicUsize::new(0),
        })
    }

    fn count(&self) -> usize {
        self.wakes.load(Ordering::SeqCst)
    }
}

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn skip_wait_future_delayed_drop_across_generations_preserves_active_waker_and_free_slots() {
    let control = RunControl::new();
    let token = control.token();

    // 1. 第 1 代注册 f1 占槽位 0，随后先释放 guard1（归还槽位 0 到 free_slots），刻意延后 Drop f1。
    let guard1 = token.begin_retry_wait();
    let mut f1 = guard1.skipped();
    let w1_counter = CountingWaker::new();
    let w1 = Waker::from(Arc::clone(&w1_counter));
    let mut cx1 = TaskContext::from_waker(&w1);
    assert!(matches!(Pin::new(&mut f1).poll(&mut cx1), Poll::Pending));
    drop(guard1);

    // 2. 第 2 代复用槽位 0 注册 f2；期间再次 poll 陈旧的 f1 应保持 Pending 且不破坏 f2，随后 Drop f1。
    let guard2 = token.begin_retry_wait();
    let mut f2 = guard2.skipped();
    let w2_counter = CountingWaker::new();
    let w2 = Waker::from(Arc::clone(&w2_counter));
    let mut cx2 = TaskContext::from_waker(&w2);
    assert!(matches!(Pin::new(&mut f2).poll(&mut cx2), Poll::Pending));

    // 先验证直接延后 Drop f1（不再次 poll）不会误删第 2 代在槽位 0 的 waker，也不会重复推入 free_slots。
    drop(f1);

    assert!(control.skip_retry_wait(), "第 2 代首次跳过必须返回 true");
    assert_eq!(
        w2_counter.count(),
        1,
        "延后 Drop 第 1 代 SkipWaitFuture 绝不能吞掉第 2 代的唤醒"
    );
    assert_eq!(w1_counter.count(), 0);
    assert!(matches!(Pin::new(&mut f2).poll(&mut cx2), Poll::Ready(())));
    drop(f2);
    drop(guard2);

    // 3. 验证 poll 陈旧代后清空槽位分支同样无跨代干扰。
    let guard_old = token.begin_retry_wait();
    let mut f_old = guard_old.skipped();
    let w_old = Waker::from(CountingWaker::new());
    let mut cx_old = TaskContext::from_waker(&w_old);
    assert!(matches!(
        Pin::new(&mut f_old).poll(&mut cx_old),
        Poll::Pending
    ));
    drop(guard_old);

    let guard_cur = token.begin_retry_wait();
    let mut f_cur = guard_cur.skipped();
    let w_cur_counter = CountingWaker::new();
    let w_cur = Waker::from(Arc::clone(&w_cur_counter));
    let mut cx_cur = TaskContext::from_waker(&w_cur);
    assert!(matches!(
        Pin::new(&mut f_cur).poll(&mut cx_cur),
        Poll::Pending
    ));
    // 在新代活跃期间再次 poll 陈旧的 f_old：应返回 Pending 并清空自身陈旧槽位而不影响 f_cur。
    assert!(matches!(
        Pin::new(&mut f_old).poll(&mut cx_old),
        Poll::Pending
    ));
    drop(f_old);
    assert!(control.skip_retry_wait());
    assert_eq!(w_cur_counter.count(), 1);
    assert!(matches!(
        Pin::new(&mut f_cur).poll(&mut cx_cur),
        Poll::Ready(())
    ));
    drop(f_cur);
    drop(guard_cur);

    // 4. 验证 free_slots 未被重复压入同一槽位：第 3 代并存两个等待者时两者均须被唤醒（不互相覆盖）。
    let guard3 = token.begin_retry_wait();
    let mut f3a = guard3.skipped();
    let mut f3b = guard3.skipped();
    let w3a_counter = CountingWaker::new();
    let w3b_counter = CountingWaker::new();
    let w3a = Waker::from(Arc::clone(&w3a_counter));
    let w3b = Waker::from(Arc::clone(&w3b_counter));
    let mut cx3a = TaskContext::from_waker(&w3a);
    let mut cx3b = TaskContext::from_waker(&w3b);
    assert!(matches!(Pin::new(&mut f3a).poll(&mut cx3a), Poll::Pending));
    assert!(matches!(Pin::new(&mut f3b).poll(&mut cx3b), Poll::Pending));

    assert!(control.skip_retry_wait());
    assert_eq!(
        w3a_counter.count(),
        1,
        "free_slots 若出现重复索引会导致 f3b 覆写 f3a 槽位并丢失唤醒"
    );
    assert_eq!(w3b_counter.count(), 1);
    assert!(matches!(
        Pin::new(&mut f3a).poll(&mut cx3a),
        Poll::Ready(())
    ));
    assert!(matches!(
        Pin::new(&mut f3b).poll(&mut cx3b),
        Poll::Ready(())
    ));
    drop(f3a);
    drop(f3b);
    drop(guard3);
}
