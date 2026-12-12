//! 将 `ApprovalPolicyEngine`（`Hook`）与 `agent_core::ApprovalBroker`（`ApprovalHandler`）
//! 挂载到 `AgentRuntime` 的端到端集成测试。
//!
//! 仅使用纯 `std::task::Wake` 异步驱动，覆盖 T-020 行为规格全部 5 个端到端场景：
//! 1. 白名单工作区内只读工具直接执行；
//! 2. 默认 `Deny` 高危命令直拒，不触及 `ApprovalBroker`；
//! 3. 工作区外路径写入触发 `RequireApproval(High)`，分别验证外部 `Approve` 与 `Deny { reason }`；
//! 4. 未配置 `ApprovalHandler` 时严格失败关闭；
//! 5. 挂起等待审批期间触发 `CancelSource::cancel()` 立即中止并清理等待槽位。

use std::collections::VecDeque;
use std::fs;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use agent_core::{
    AgentEvent, AgentRuntime, ApprovalBroker, ApprovalDecision, BoxFuture, CancelSource,
    CancelToken, ContentBlock, CoreError, Message, ModelProvider, ModelRequest, ModelStream,
    ModelStreamEvent, PartialUsage, ProtocolKind, RiskLevel, Role, RunOutcome, StopReason,
    StreamBlockDelta, StreamBlockKind, Tool, ToolCallContext, ToolDefinition, ToolOutput,
    ToolResultContent, TurnRequest,
};
use approval_policy::{
    ApprovalPolicyEngine, PolicyConfig, PolicyEffect, PolicyRule, RuleMatcher, WorkspaceBoundary,
};
use futures_core::Stream;
use serde_json::{Value, json};
use tempfile::TempDir;

// --- 纯 std::task::Wake 异步驱动辅助 ---

struct ThreadUnparkWake {
    thread: thread::Thread,
}

impl Wake for ThreadUnparkWake {
    fn wake(self: Arc<Self>) {
        self.thread.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.thread.unpark();
    }
}

fn block_on_with_timeout<F: Future>(fut: F, timeout: Duration) -> F::Output {
    let mut fut = Box::pin(fut);
    let wake = Arc::new(ThreadUnparkWake {
        thread: thread::current(),
    });
    let waker = Waker::from(wake);
    let mut cx = TaskContext::from_waker(&waker);
    let deadline = Instant::now() + timeout;

    loop {
        if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
            return value;
        }
        let now = Instant::now();
        assert!(now < deadline, "等待 Future 就绪超时（可能丢失唤醒或死锁）");
        thread::park_timeout(deadline - now);
    }
}

// --- 轻量 Mock Provider 与 Mock Tool ---

struct VecModelStream {
    events: VecDeque<Result<ModelStreamEvent, CoreError>>,
}

impl Stream for VecModelStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.events.pop_front())
    }
}

struct ScriptedProvider {
    turns: Mutex<VecDeque<Vec<Result<ModelStreamEvent, CoreError>>>>,
    seen_requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    fn new(turns: Vec<Vec<Result<ModelStreamEvent, CoreError>>>) -> Arc<Self> {
        Arc::new(Self {
            turns: Mutex::new(turns.into()),
            seen_requests: Mutex::new(Vec::new()),
        })
    }

    fn seen_requests(&self) -> Vec<ModelRequest> {
        self.seen_requests
            .lock()
            .expect("seen_requests lock")
            .clone()
    }
}

impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted-mock"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        self.seen_requests
            .lock()
            .expect("seen_requests lock")
            .push(request);
        let events = self
            .turns
            .lock()
            .expect("turns lock")
            .pop_front()
            .expect("脚本响应步数不足");
        let stream: ModelStream = Box::pin(VecModelStream {
            events: events.into(),
        });
        Box::pin(std::future::ready(Ok(stream)))
    }
}

fn tool_use_turn(
    tool_use_id: &str,
    tool_name: &str,
    arguments: &Value,
) -> Vec<Result<ModelStreamEvent, CoreError>> {
    vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some(format!("resp_{tool_use_id}")),
            model: Some("mock-model".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                ..Default::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: tool_use_id.into(),
                name: tool_name.into(),
            },
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(arguments.to_string()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ]
}

fn final_text_turn(text: &str) -> Vec<Result<ModelStreamEvent, CoreError>> {
    vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("resp_final".into()),
            model: Some("mock-model".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(20),
                output_tokens: Some(8),
                ..Default::default()
            }),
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
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ]
}

struct RecordingTool {
    name: String,
    output_text: String,
    calls: AtomicUsize,
}

impl RecordingTool {
    fn new(name: &str, output_text: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.into(),
            output_text: output_text.into(),
            calls: AtomicUsize::new(0),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Tool for RecordingTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.clone(),
            description: format!("mock tool {}", self.name),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = self.output_text.clone();
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text(text)],
            is_error: false,
            display_text: None,
        })))
    }
}

fn user_message(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text { text: text.into() }],
    }
}

fn build_policy_engine(workspace: &std::path::Path) -> Arc<ApprovalPolicyEngine> {
    use agent_core::{
        CommandArgSpec, PathArgAccess, PathArgSpec, SessionAlwaysScope, ToolPolicyMetadata,
    };

    let config = PolicyConfig::new(workspace)
        .with_tool_metadata(
            "read_file",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Read)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        )
        .with_tool_metadata(
            "write_file",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        )
        .with_tool_metadata(
            "exec_command",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::optional("cwd", PathArgAccess::Read)],
                vec![CommandArgSpec::required("command").with_optional_cwd("cwd")],
                SessionAlwaysScope::CommandPrefix,
            ),
        )
        .with_rule(PolicyRule {
            id: "allow-workspace-read".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some("read_file".into()),
                workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "工作区内只读文件自动放行".into(),
        })
        .with_rule(PolicyRule {
            id: "allow-workspace-write".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some("write_file".into()),
                workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "工作区内写入自动放行（越界仍强制高风险审批）".into(),
        })
        .with_rule(PolicyRule {
            id: "allow-echo".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some("exec_command".into()),
                workspace_boundary: WorkspaceBoundary::Any,
                path_pattern: None,
                command_pattern: Some("echo *".into()),
            },
            reason: "安全 echo 命令放行".into(),
        });
    Arc::new(ApprovalPolicyEngine::new(config).expect("策略引擎初始化应成功"))
}

fn event_labels(events: &[AgentEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|ev| match ev {
            AgentEvent::RunStarted { .. } => "RunStarted",
            AgentEvent::UserMessagePersisted { .. } => "UserMessagePersisted",
            AgentEvent::StepStarted { .. } => "StepStarted",
            AgentEvent::ModelStream { .. } => "ModelStream",
            AgentEvent::ModelCompleted { .. } => "ModelCompleted",
            AgentEvent::ToolCallStarted { .. } => "ToolCallStarted",
            AgentEvent::ApprovalRequested { .. } => "ApprovalRequested",
            AgentEvent::ApprovalResolved { .. } => "ApprovalResolved",
            AgentEvent::ToolOutputDelta { .. } => "ToolOutputDelta",
            AgentEvent::ToolCallFinished { .. } => "ToolCallFinished",
            AgentEvent::StepFinished { .. } => "StepFinished",
            AgentEvent::ContextStatusUpdated { .. } => "ContextStatusUpdated",
            AgentEvent::ContextCompactionStarted { .. } => "ContextCompactionStarted",
            AgentEvent::ContextCompacted { .. } => "ContextCompacted",
            AgentEvent::ContextCompactionFailed { .. } => "ContextCompactionFailed",
            AgentEvent::RunFinished { .. } => "RunFinished",
        })
        .collect()
}

fn extract_tool_results(messages: &[Message]) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for msg in messages {
        if msg.role != Role::Tool {
            continue;
        }
        for block in &msg.content {
            if let ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = block
            {
                let text = content
                    .iter()
                    .filter_map(|c| match c {
                        ToolResultContent::Text(s) => Some(s.as_str()),
                        ToolResultContent::Image(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push((tool_use_id.clone(), text, *is_error));
            }
        }
    }
    out
}

#[test]
fn runtime_allows_whitelisted_inside_workspace_read_directly() {
    let temp = TempDir::new().expect("创建临时目录失败");
    fs::create_dir_all(temp.path().join("src")).expect("创建 src 目录失败");
    fs::write(temp.path().join("src").join("lib.rs"), "pub fn ok() {}").expect("写入样例文件失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn("call_read_1", "read_file", &json!({ "path": "src/lib.rs" })),
        final_text_turn("读取完成"),
    ]);
    let read_tool = RecordingTool::new("read_file", "pub fn ok() {}");
    let broker = Arc::new(ApprovalBroker::new());
    let engine = build_policy_engine(temp.path());

    let runtime = AgentRuntime::new(provider.clone())
        .with_tools(vec![read_tool.clone()])
        .with_hooks(vec![engine])
        .with_approval_handler(broker.clone());

    let cancel = CancelSource::new();
    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(
                "sess_allow",
                "mock-model",
                vec![user_message("读 src/lib.rs")],
            ),
            cancel.token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(5),
    )
    .expect("run_turn 应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(read_tool.call_count(), 1);
    assert!(broker.pending_requests().is_empty());

    let labels: Vec<&str> = event_labels(&events)
        .into_iter()
        .filter(|l| *l != "ModelStream")
        .collect();
    assert_eq!(
        labels,
        vec![
            "RunStarted",
            "UserMessagePersisted",
            "StepStarted",
            "ContextStatusUpdated",
            "ModelCompleted",
            "ToolCallStarted",
            "ToolCallFinished",
            "StepFinished",
            "StepStarted",
            "ContextStatusUpdated",
            "ModelCompleted",
            "StepFinished",
            "RunFinished",
        ]
    );
}

#[test]
fn runtime_denies_high_risk_command_without_touching_approval_broker() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_danger_1",
            "exec_command",
            &json!({ "command": "echo ok && rm -rf /" }),
        ),
        final_text_turn("命令被安全策略拒绝"),
    ]);
    let exec_tool = RecordingTool::new("exec_command", "should-never-run");
    let broker = Arc::new(ApprovalBroker::new());
    let engine = build_policy_engine(temp.path());

    let runtime = AgentRuntime::new(provider.clone())
        .with_tools(vec![exec_tool.clone()])
        .with_hooks(vec![engine])
        .with_approval_handler(broker.clone());

    let cancel = CancelSource::new();
    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(
                "sess_deny",
                "mock-model",
                vec![user_message("执行危险命令")],
            ),
            cancel.token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(5),
    )
    .expect("run_turn 应正常收敛");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(exec_tool.call_count(), 0, "高危命令绝不能真正执行");
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ApprovalRequested { .. })),
        "高危策略直拒绝不能触发 ApprovalRequested"
    );

    let second_req = &provider.seen_requests()[1];
    let results = extract_tool_results(&second_req.messages);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, "call_danger_1");
    assert!(results[0].2, "拒绝原因必须标记 is_error = true 回喂模型");
}

#[test]
fn runtime_suspends_on_outside_workspace_write_and_resumes_on_approve() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_write_approve",
            "write_file",
            &json!({ "path": "../outside_target.txt", "content": "hi" }),
        ),
        final_text_turn("审批通过并已写入"),
    ]);
    let write_tool = RecordingTool::new("write_file", "written-ok");
    let broker = Arc::new(ApprovalBroker::new());
    let engine = build_policy_engine(&workspace);

    let runtime = AgentRuntime::new(provider.clone())
        .with_tools(vec![write_tool.clone()])
        .with_hooks(vec![engine])
        .with_approval_handler(broker.clone());

    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let ready_worker = Arc::clone(&ready);
    let broker_worker = Arc::clone(&broker);

    let resolver = thread::spawn(move || {
        let (lock, cv) = &*ready_worker;
        let mut arrived = lock.lock().expect("ready lock");
        while !*arrived {
            let (guard, timeout) = cv
                .wait_timeout(arrived, Duration::from_secs(3))
                .expect("condvar wait");
            arrived = guard;
            assert!(!timeout.timed_out(), "等待 ApprovalRequested 事件超时");
        }
        let pending = broker_worker.pending_requests();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].tool_use_id, "call_write_approve");
        assert_eq!(pending[0].risk_level, RiskLevel::High);
        assert!(broker_worker.resolve("call_write_approve", ApprovalDecision::Approve));
    });

    let cancel = CancelSource::new();
    let mut events = Vec::new();
    let ready_cb = Arc::clone(&ready);
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(
                "sess_approve",
                "mock-model",
                vec![user_message("写区外文件")],
            ),
            cancel.token(),
            |ev| {
                if matches!(ev, AgentEvent::ApprovalRequested { .. }) {
                    let (lock, cv) = &*ready_cb;
                    let mut arrived = lock.lock().expect("ready lock");
                    *arrived = true;
                    cv.notify_all();
                }
                events.push(ev.clone());
            },
        ),
        Duration::from_secs(5),
    )
    .expect("批准后 run_turn 应成功");

    resolver.join().expect("审批线程应正常退出");
    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(write_tool.call_count(), 1);

    let labels: Vec<&str> = event_labels(&events)
        .into_iter()
        .filter(|l| *l != "ModelStream")
        .collect();
    assert_eq!(
        labels,
        vec![
            "RunStarted",
            "UserMessagePersisted",
            "StepStarted",
            "ContextStatusUpdated",
            "ModelCompleted",
            "ToolCallStarted",
            "ApprovalRequested",
            "ApprovalResolved",
            "ToolCallFinished",
            "StepFinished",
            "StepStarted",
            "ContextStatusUpdated",
            "ModelCompleted",
            "StepFinished",
            "RunFinished",
        ]
    );

    let second_req = &provider.seen_requests()[1];
    let results = extract_tool_results(&second_req.messages);
    assert_eq!(
        results,
        vec![("call_write_approve".into(), "written-ok".into(), false)]
    );
}

#[test]
fn runtime_skips_tool_and_feeds_denial_reason_when_user_denies_approval() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_write_deny",
            "write_file",
            &json!({ "path": "../outside_denied.txt", "content": "hi" }),
        ),
        final_text_turn("已按用户拒绝跳过写入"),
    ]);
    let write_tool = RecordingTool::new("write_file", "must-not-execute");
    let broker = Arc::new(ApprovalBroker::new());
    let engine = build_policy_engine(&workspace);

    let runtime = AgentRuntime::new(provider.clone())
        .with_tools(vec![write_tool.clone()])
        .with_hooks(vec![engine])
        .with_approval_handler(broker.clone());

    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let ready_worker = Arc::clone(&ready);
    let broker_worker = Arc::clone(&broker);

    let resolver = thread::spawn(move || {
        let (lock, cv) = &*ready_worker;
        let mut arrived = lock.lock().expect("ready lock");
        while !*arrived {
            let (guard, timeout) = cv
                .wait_timeout(arrived, Duration::from_secs(3))
                .expect("condvar wait");
            arrived = guard;
            assert!(!timeout.timed_out(), "等待 ApprovalRequested 事件超时");
        }
        assert!(broker_worker.resolve(
            "call_write_deny",
            ApprovalDecision::Deny {
                reason: "用户拒绝写入工作区外目录".into(),
            },
        ));
    });

    let cancel = CancelSource::new();
    let mut events = Vec::new();
    let ready_cb = Arc::clone(&ready);
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(
                "sess_user_deny",
                "mock-model",
                vec![user_message("写区外文件")],
            ),
            cancel.token(),
            |ev| {
                if matches!(ev, AgentEvent::ApprovalRequested { .. }) {
                    let (lock, cv) = &*ready_cb;
                    let mut arrived = lock.lock().expect("ready lock");
                    *arrived = true;
                    cv.notify_all();
                }
                events.push(ev.clone());
            },
        ),
        Duration::from_secs(5),
    )
    .expect("用户拒绝后 run_turn 应正常完成");

    resolver.join().expect("审批线程应正常退出");
    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(write_tool.call_count(), 0);

    let resolved = events.iter().find_map(|ev| match ev {
        AgentEvent::ApprovalResolved {
            approved, reason, ..
        } => Some((*approved, reason.clone())),
        _ => None,
    });
    assert_eq!(
        resolved,
        Some((false, Some("用户拒绝写入工作区外目录".into())))
    );

    let second_req = &provider.seen_requests()[1];
    let results = extract_tool_results(&second_req.messages);
    assert_eq!(
        results,
        vec![(
            "call_write_deny".into(),
            "用户拒绝写入工作区外目录".into(),
            true
        )]
    );
}

#[test]
fn runtime_fails_closed_when_approval_handler_is_missing() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_no_handler",
            "write_file",
            &json!({ "path": "../outside_no_handler.txt" }),
        ),
        final_text_turn("无法获得审批，已中止写入"),
    ]);
    let write_tool = RecordingTool::new("write_file", "must-not-execute");
    let engine = build_policy_engine(&workspace);

    // 刻意不调用 .with_approval_handler(...)
    let runtime = AgentRuntime::new(provider.clone())
        .with_tools(vec![write_tool.clone()])
        .with_hooks(vec![engine]);

    let cancel = CancelSource::new();
    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(
                "sess_fail_closed",
                "mock-model",
                vec![user_message("写区外")],
            ),
            cancel.token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(5),
    )
    .expect("无处理器失败关闭时 run_turn 应正常回喂模型");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(write_tool.call_count(), 0);
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ApprovalRequested { .. }))
    );

    let second_req = &provider.seen_requests()[1];
    let results = extract_tool_results(&second_req.messages);
    assert_eq!(results.len(), 1);
    assert!(results[0].2);
    assert!(results[0].1.contains("未配置审批处理器"));
}

#[test]
fn runtime_aborts_immediately_when_cancelled_while_waiting_for_approval() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");

    let provider = ScriptedProvider::new(vec![tool_use_turn(
        "call_wait_cancel",
        "write_file",
        &json!({ "path": "../outside_cancel.txt" }),
    )]);
    let write_tool = RecordingTool::new("write_file", "must-not-execute");
    let broker = Arc::new(ApprovalBroker::new());
    let engine = build_policy_engine(&workspace);

    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![write_tool.clone()])
        .with_hooks(vec![engine])
        .with_approval_handler(broker.clone());

    let cancel = CancelSource::new();
    let cancel_worker = cancel.clone();
    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let ready_worker = Arc::clone(&ready);

    let canceller = thread::spawn(move || {
        let (lock, cv) = &*ready_worker;
        let mut arrived = lock.lock().expect("ready lock");
        while !*arrived {
            let (guard, timeout) = cv
                .wait_timeout(arrived, Duration::from_secs(3))
                .expect("condvar wait");
            arrived = guard;
            assert!(!timeout.timed_out(), "等待 ApprovalRequested 事件超时");
        }
        cancel_worker.cancel();
    });

    let mut events = Vec::new();
    let ready_cb = Arc::clone(&ready);
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_cancel", "mock-model", vec![user_message("取消审批")]),
            cancel.token(),
            |ev| {
                if matches!(ev, AgentEvent::ApprovalRequested { .. }) {
                    let (lock, cv) = &*ready_cb;
                    let mut arrived = lock.lock().expect("ready lock");
                    *arrived = true;
                    cv.notify_all();
                }
                events.push(ev.clone());
            },
        ),
        Duration::from_secs(5),
    )
    .expect("取消后 run_turn 应返回 Cancelled 结果");

    canceller.join().expect("取消线程应正常退出");
    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert_eq!(write_tool.call_count(), 0);
    assert!(
        !broker.is_pending("call_wait_cancel"),
        "取消后审批等待槽位必须被清理"
    );

    let labels: Vec<&str> = event_labels(&events)
        .into_iter()
        .filter(|l| *l != "ModelStream")
        .collect();
    assert_eq!(
        labels,
        vec![
            "RunStarted",
            "UserMessagePersisted",
            "StepStarted",
            "ContextStatusUpdated",
            "ModelCompleted",
            "ToolCallStarted",
            "ApprovalRequested",
            "RunFinished",
        ]
    );
}
