//! T-009 可中断 ReAct 循环集成测试：
//! 覆盖 `ResponseAccumulator`、`ApprovalBroker`、`AgentRuntime::run_turn` 的全部正常、边界与异常路径，
//! 仅使用纯 `std::task::Wake` 异步驱动，不引入 `tokio` 或其他运行时依赖。

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use agent_core::{
    AgentEvent, AgentRuntime, ApprovalBroker, ApprovalDecision, ApprovalHandler, ApprovalMode,
    ApprovalPrompt, ApprovalRequest, BeforeToolCall, BoxFuture, CancelSource, CancelToken,
    ContentBlock, Context as ContextPlugin, ContextInput, CoreError, Hook, ImageSource, Message,
    ModelProvider, ModelRequest, ModelResponse, ModelStream, ModelStreamEvent, NewAttachment,
    PartialUsage, PreparedContext, ProtocolKind, ReasoningOpaque, RememberOption, RememberPayload,
    ResponseAccumulator, Role, RunOutcome, SessionAttachmentRecord, SessionRecord, StopReason,
    Storage, StoredMessage, StreamBlockDelta, StreamBlockKind, TokenUsage, Tool, ToolCallContext,
    ToolDefinition, ToolHookDecision, ToolImageRef, ToolOutput, ToolOutputChannel, ToolOutputDelta,
    ToolProgress, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolStatus,
    TurnOutcomeRecord, TurnRequest, inspect_image_bytes, message_contains_inline_base64,
    tool_output_contains_inline_base64,
};
use futures_core::Stream;
use serde_json::json;

// --- 纯 std::task::Wake 异步驱动辅助 ---

struct CountingWake {
    wakes: AtomicUsize,
}

impl CountingWake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            wakes: AtomicUsize::new(0),
        })
    }

    fn count(&self) -> usize {
        self.wakes.load(Ordering::SeqCst)
    }
}

impl Wake for CountingWake {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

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

fn user_text(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn text_only_stream(
    text: &str,
    usage: PartialUsage,
    stop_reason: StopReason,
) -> Vec<Result<ModelStreamEvent, CoreError>> {
    vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_text".into()),
            model: Some("mock-model".into()),
            usage: Some(usage),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(text.to_owned()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(stop_reason),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ]
}

fn tool_use_stream(
    calls: &[(&str, &str, &str)],
    usage: PartialUsage,
) -> Vec<Result<ModelStreamEvent, CoreError>> {
    let mut events = vec![Ok(ModelStreamEvent::MessageStart {
        response_id: Some("msg_tool".into()),
        model: Some("mock-model".into()),
        usage: Some(usage),
    })];
    for (idx, (id, name, json_args)) in calls.iter().enumerate() {
        let index = u32::try_from(idx).expect("工具索引不超 u32");
        events.push(Ok(ModelStreamEvent::BlockStart {
            index,
            kind: StreamBlockKind::ToolUse {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
            },
        }));
        if !json_args.is_empty() {
            events.push(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::ToolInputJson((*json_args).to_owned()),
            }));
        }
        events.push(Ok(ModelStreamEvent::BlockStop { index }));
    }
    events.push(Ok(ModelStreamEvent::MessageDelta {
        stop_reason: Some(StopReason::ToolUse),
        usage: None,
    }));
    events.push(Ok(ModelStreamEvent::MessageStop));
    events
}

// --- Mock 插件与流 ---

enum StreamAction {
    Emit(Result<ModelStreamEvent, CoreError>),
    /// 模拟远端流挂起（永远返回 Pending，由取消竞速唤醒退出）。
    HangForever,
}

struct ScriptedStream {
    actions: VecDeque<StreamAction>,
}

impl Stream for ScriptedStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        match self.actions.pop_front() {
            Some(StreamAction::Emit(item)) => Poll::Ready(Some(item)),
            Some(StreamAction::HangForever) => {
                // 保持挂起，检验外层取消机制而不依赖底层自行轮询 CancelToken。
                self.actions.push_front(StreamAction::HangForever);
                Poll::Pending
            }
            None => Poll::Ready(None),
        }
    }
}

enum ProviderStep {
    Stream(Vec<StreamAction>),
    Error(CoreError),
}

struct ScriptedProvider {
    steps: Mutex<VecDeque<ProviderStep>>,
    recorded_requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    fn from_event_batches(batches: Vec<Vec<Result<ModelStreamEvent, CoreError>>>) -> Arc<Self> {
        let steps = batches
            .into_iter()
            .map(|batch| ProviderStep::Stream(batch.into_iter().map(StreamAction::Emit).collect()))
            .collect();
        Arc::new(Self {
            steps: Mutex::new(steps),
            recorded_requests: Mutex::new(Vec::new()),
        })
    }

    fn from_steps(steps: Vec<ProviderStep>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            recorded_requests: Mutex::new(Vec::new()),
        })
    }

    fn recorded_requests(&self) -> Vec<ModelRequest> {
        self.recorded_requests
            .lock()
            .expect("provider requests lock")
            .clone()
    }
}

impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(async move {
            self.recorded_requests
                .lock()
                .expect("provider requests lock")
                .push(request);
            let step = self
                .steps
                .lock()
                .expect("provider steps lock")
                .pop_front()
                .expect("测试脚本未提供足够模型步骤");
            match step {
                ProviderStep::Stream(actions) => {
                    let stream: ModelStream = Box::pin(ScriptedStream {
                        actions: actions.into(),
                    });
                    Ok(stream)
                }
                ProviderStep::Error(err) => Err(err),
            }
        })
    }
}

/// 永远挂起的 Future，用于测试工具执行中触发取消。
struct PendingForever;

impl Future for PendingForever {
    type Output = Result<ToolOutput, CoreError>;

    fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Poll::Pending
    }
}

enum ToolBehavior {
    Ok(ToolOutput),
    Err(CoreError),
    HangForever,
    /// 同步阻塞指定时长后返回，用于校验 `Tool::execute` 计时。
    SleepThen(Duration, ToolOutput),
}

struct MockTool {
    name: String,
    behavior: ToolBehavior,
    call_count: AtomicUsize,
    order_log: Option<Arc<Mutex<Vec<String>>>>,
}

impl MockTool {
    fn succeeding(name: &str, text: &str, order_log: Option<Arc<Mutex<Vec<String>>>>) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::Ok(ToolOutput {
                content: vec![ToolResultContent::Text(text.to_owned())],
                is_error: false,
                display_text: None,
            }),
            call_count: AtomicUsize::new(0),
            order_log,
        })
    }

    fn biz_error(name: &str, text: &str, order_log: Option<Arc<Mutex<Vec<String>>>>) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::Ok(ToolOutput {
                content: vec![ToolResultContent::Text(text.to_owned())],
                is_error: true,
                display_text: None,
            }),
            call_count: AtomicUsize::new(0),
            order_log,
        })
    }

    fn host_error(name: &str, message: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::Err(CoreError::Tool {
                tool_name: name.to_owned(),
                message: message.to_owned(),
            }),
            call_count: AtomicUsize::new(0),
            order_log: None,
        })
    }

    fn hanging(name: &str, order_log: Option<Arc<Mutex<Vec<String>>>>) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::HangForever,
            call_count: AtomicUsize::new(0),
            order_log,
        })
    }

    fn sleeping(name: &str, delay: Duration, text: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::SleepThen(
                delay,
                ToolOutput {
                    content: vec![ToolResultContent::Text(text.to_owned())],
                    is_error: false,
                    display_text: None,
                },
            ),
            call_count: AtomicUsize::new(0),
            order_log: None,
        })
    }

    fn calls(&self) -> usize {
        self.call_count.load(Ordering::SeqCst)
    }
}

impl Tool for MockTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.clone(),
            description: format!("测试工具 {}", self.name),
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
        self.call_count.fetch_add(1, Ordering::SeqCst);
        if let Some(log) = &self.order_log {
            log.lock().expect("order log lock").push(self.name.clone());
        }
        match &self.behavior {
            ToolBehavior::Ok(output) => Box::pin(std::future::ready(Ok(output.clone()))),
            ToolBehavior::Err(err) => Box::pin(std::future::ready(Err(err.clone()))),
            ToolBehavior::HangForever => Box::pin(PendingForever),
            ToolBehavior::SleepThen(delay, output) => {
                let delay = *delay;
                let output = output.clone();
                Box::pin(async move {
                    thread::sleep(delay);
                    Ok(output)
                })
            }
        }
    }
}

#[derive(Default)]
struct RecordingStorage {
    sessions: Mutex<HashMap<String, SessionRecord>>,
    messages: Mutex<HashMap<String, Vec<StoredMessage>>>,
    append_batches: Mutex<Vec<Vec<StoredMessage>>>,
    fail_load: AtomicBool,
    cancel_load: AtomicBool,
    fail_append_on_call: Mutex<Option<usize>>,
    cancel_append_on_call: Mutex<Option<usize>>,
    append_call_count: AtomicUsize,
    traces: Mutex<Vec<TraceEntry>>,
    trace_call_count: AtomicUsize,
    fail_append_traces: AtomicBool,
    fail_trace_on_call: Mutex<Option<usize>>,
    cancel_trace_on_call: Mutex<Option<usize>>,
    delay_before_trace_fail: Mutex<Option<Duration>>,
    turn_outcomes: Mutex<Vec<TurnOutcomeRecord>>,
    turn_outcome_call_count: AtomicUsize,
    fail_record_turn_outcome: AtomicBool,
    tool_attachments: Mutex<Vec<(u64, SessionAttachmentRecord)>>,
    fail_persist_tool_attachment: AtomicBool,
}

impl RecordingStorage {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn all_messages(&self, session_id: &str) -> Vec<StoredMessage> {
        self.messages
            .lock()
            .expect("storage messages lock")
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }

    fn traces(&self) -> Vec<TraceEntry> {
        self.traces.lock().expect("storage traces lock").clone()
    }

    fn trace_calls(&self) -> usize {
        self.trace_call_count.load(Ordering::SeqCst)
    }

    fn append_batches(&self) -> Vec<Vec<StoredMessage>> {
        self.append_batches
            .lock()
            .expect("storage batches lock")
            .clone()
    }

    fn turn_outcomes(&self, session_id: &str) -> Vec<TurnOutcomeRecord> {
        let mut items: Vec<TurnOutcomeRecord> = self
            .turn_outcomes
            .lock()
            .expect("storage turn_outcomes lock")
            .iter()
            .filter(|record| record.session_id == session_id)
            .cloned()
            .collect();
        items.sort_by_key(|record| record.turn_seq);
        items
    }

    fn turn_outcome_calls(&self) -> usize {
        self.turn_outcome_call_count.load(Ordering::SeqCst)
    }

    fn recorded_tool_attachments(&self) -> Vec<(u64, SessionAttachmentRecord)> {
        self.tool_attachments
            .lock()
            .expect("storage tool_attachments lock")
            .clone()
    }
}

impl Storage for RecordingStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            self.sessions
                .lock()
                .expect("storage sessions lock")
                .insert(session.id.clone(), session);
            Ok(())
        })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            Ok(self
                .sessions
                .lock()
                .expect("storage sessions lock")
                .get(session_id)
                .cloned())
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            Ok(self
                .sessions
                .lock()
                .expect("storage sessions lock")
                .values()
                .cloned()
                .collect())
        })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let call_index = self.append_call_count.fetch_add(1, Ordering::SeqCst);
            let fail_at = *self
                .fail_append_on_call
                .lock()
                .expect("storage fail_append lock");
            if fail_at == Some(call_index) {
                return Err(CoreError::Storage {
                    message: "disk full".into(),
                });
            }
            let cancel_at = *self
                .cancel_append_on_call
                .lock()
                .expect("storage cancel_append lock");
            if cancel_at == Some(call_index) {
                return Err(CoreError::Cancelled);
            }
            self.append_batches
                .lock()
                .expect("storage batches lock")
                .push(messages.to_vec());
            self.messages
                .lock()
                .expect("storage messages lock")
                .entry(session_id.to_owned())
                .or_default()
                .extend_from_slice(messages);
            Ok(())
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            if self.cancel_load.load(Ordering::SeqCst) {
                return Err(CoreError::Cancelled);
            }
            if self.fail_load.load(Ordering::SeqCst) {
                return Err(CoreError::Storage {
                    message: "db corrupted".into(),
                });
            }
            Ok(self
                .messages
                .lock()
                .expect("storage messages lock")
                .get(session_id)
                .cloned()
                .unwrap_or_default())
        })
    }

    fn append_traces<'a>(
        &'a self,
        _session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let call_index = self.trace_call_count.fetch_add(1, Ordering::SeqCst);
            let cancel_at = *self
                .cancel_trace_on_call
                .lock()
                .expect("storage cancel_trace lock");
            if cancel_at == Some(call_index) {
                return Err(CoreError::Cancelled);
            }
            let fail_at = *self
                .fail_trace_on_call
                .lock()
                .expect("storage fail_trace lock");
            if self.fail_append_traces.load(Ordering::SeqCst) || fail_at == Some(call_index) {
                if let Some(delay) = *self
                    .delay_before_trace_fail
                    .lock()
                    .expect("storage trace delay lock")
                {
                    thread::sleep(delay);
                }
                return Err(CoreError::Storage {
                    message: "trace disk full".into(),
                });
            }
            let mut guard = self.traces.lock().expect("storage traces lock");
            for entry in entries {
                // 模拟 SQLite 主键约束：重复 id 视为写入失败。
                if guard.iter().any(|existing| existing.id == entry.id) {
                    return Err(CoreError::Storage {
                        message: format!("UNIQUE constraint failed: traces.id = {}", entry.id),
                    });
                }
            }
            guard.extend_from_slice(entries);
            Ok(())
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            Ok(self
                .traces
                .lock()
                .expect("storage traces lock")
                .iter()
                .filter(|entry| entry.session_id == session_id)
                .cloned()
                .collect())
        })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() || title.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 与 title 不能为空".into(),
                });
            }
            let mut guard = self.sessions.lock().expect("storage sessions lock");
            let Some(record) = guard.get_mut(session_id) else {
                return Ok(None);
            };
            record.title = title.to_owned();
            Ok(Some(record.clone()))
        })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 不能为空".into(),
                });
            }
            if let Some(ws) = workspace_root
                && (ws.trim().is_empty() || ws.contains('\0'))
            {
                return Err(CoreError::InvalidInput {
                    message: "workspace_root 不能为空或包含空字符".into(),
                });
            }
            let mut guard = self.sessions.lock().expect("storage sessions lock");
            let Some(record) = guard.get_mut(session_id) else {
                return Ok(None);
            };
            record.workspace_root = workspace_root.map(str::to_owned);
            Ok(Some(record.clone()))
        })
    }

    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            let mut guard = self.sessions.lock().expect("storage sessions lock");
            let Some(record) = guard.get_mut(session_id) else {
                return Ok(None);
            };
            record.approval_mode = mode;
            Ok(Some(record.clone()))
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 不能为空".into(),
                });
            }
            let removed = self
                .sessions
                .lock()
                .expect("storage sessions lock")
                .remove(session_id)
                .is_some();
            self.messages
                .lock()
                .expect("storage messages lock")
                .remove(session_id);
            self.turn_outcomes
                .lock()
                .expect("storage turn_outcomes lock")
                .retain(|record| record.session_id != session_id);
            Ok(removed)
        })
    }

    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.turn_outcome_call_count.fetch_add(1, Ordering::SeqCst);
            if self.fail_record_turn_outcome.load(Ordering::SeqCst) {
                return Err(CoreError::Storage {
                    message: "turn_outcomes disk full".into(),
                });
            }
            let mut guard = self
                .turn_outcomes
                .lock()
                .expect("storage turn_outcomes lock");
            if let Some(existing) = guard.iter_mut().find(|item| {
                item.session_id == record.session_id && item.turn_seq == record.turn_seq
            }) {
                *existing = record.clone();
            } else {
                guard.push(record.clone());
            }
            Ok(())
        })
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        Box::pin(async move { Ok(self.turn_outcomes(session_id)) })
    }

    fn append_file_snapshots<'a>(
        &'a self,
        _session_id: &'a str,
        _snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { Ok(()) })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        _session_id: &'a str,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn append_compaction<'a>(
        &'a self,
        _record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { Ok(()) })
    }

    fn load_compactions<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        Box::pin(async move {
            let mut guard = self.sessions.lock().expect("storage sessions lock");
            let Some(record) = guard.get_mut(session_id) else {
                return Err(CoreError::InvalidInput {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            };
            if let Some(msgs) = self
                .messages
                .lock()
                .expect("storage messages lock")
                .get_mut(session_id)
            {
                msgs.retain(|m| m.seq < from_seq);
            }
            self.traces
                .lock()
                .expect("storage traces lock")
                .retain(|t| t.session_id != session_id || t.turn_seq < from_turn_seq);
            Ok(record.clone())
        })
    }

    fn persist_tool_attachment<'a>(
        &'a self,
        session_id: &'a str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        Box::pin(async move {
            if self.fail_persist_tool_attachment.load(Ordering::SeqCst) {
                return Err(CoreError::Storage {
                    message: "simulated attachment persist failure".into(),
                });
            }
            let meta = inspect_image_bytes(&attachment.bytes)?;
            let mut list = self
                .tool_attachments
                .lock()
                .expect("storage tool_attachments lock");
            let id = format!("tool-att-{}", list.len() + 1);
            let record = SessionAttachmentRecord {
                id,
                session_id: session_id.to_owned(),
                origin: agent_core::AttachmentOrigin::Tool,
                seq_no: None,
                message_seq,
                sha256: "0".repeat(64),
                filename: attachment.filename,
                media_type: meta.format.media_type().to_owned(),
                byte_size: u64::try_from(attachment.bytes.len()).unwrap_or(u64::MAX),
                width: meta.width,
                height: meta.height,
                created_at_ms,
            };
            list.push((message_seq, record.clone()));
            Ok(record)
        })
    }
}

struct RecordingContext {
    inputs: Mutex<Vec<ContextInput>>,
    override_system: Option<String>,
    tag_prefix: Option<String>,
    fail_error: Option<CoreError>,
}

impl RecordingContext {
    fn new(override_system: Option<&str>, tag_prefix: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            inputs: Mutex::new(Vec::new()),
            override_system: override_system.map(str::to_owned),
            tag_prefix: tag_prefix.map(str::to_owned),
            fail_error: None,
        })
    }

    fn failing(message: &str) -> Arc<Self> {
        Arc::new(Self {
            inputs: Mutex::new(Vec::new()),
            override_system: None,
            tag_prefix: None,
            fail_error: Some(CoreError::Context {
                message: message.to_owned(),
            }),
        })
    }

    fn recorded_inputs(&self) -> Vec<ContextInput> {
        self.inputs.lock().expect("context inputs lock").clone()
    }
}

impl ContextPlugin for RecordingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        Box::pin(async move {
            self.inputs
                .lock()
                .expect("context inputs lock")
                .push(input.clone());
            if let Some(err) = &self.fail_error {
                return Err(err.clone());
            }
            let mut messages: Vec<Message> = input.history.into_iter().map(|m| m.message).collect();
            if let Some(prefix) = &self.tag_prefix {
                messages.insert(
                    0,
                    Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: prefix.clone(),
                        }],
                    },
                );
            }
            Ok(PreparedContext {
                system: self.override_system.clone().or(input.system),
                messages,
                telemetry: agent_core::ContextTelemetry::default(),
            })
        })
    }
}

struct EventCollectorHook {
    events: Mutex<Vec<AgentEvent>>,
}

impl EventCollectorHook {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
        })
    }

    fn events(&self) -> Vec<AgentEvent> {
        self.events.lock().expect("hook events lock").clone()
    }
}

impl Hook for EventCollectorHook {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        self.events
            .lock()
            .expect("hook events lock")
            .push(event.clone());
        Box::pin(std::future::ready(()))
    }
}

struct PolicyHook {
    target_tool: Option<String>,
    decision: ToolHookDecision,
}

impl PolicyHook {
    fn for_all(decision: ToolHookDecision) -> Arc<Self> {
        Arc::new(Self {
            target_tool: None,
            decision,
        })
    }

    fn for_tool(tool_name: &str, decision: ToolHookDecision) -> Arc<Self> {
        Arc::new(Self {
            target_tool: Some(tool_name.to_owned()),
            decision,
        })
    }
}

fn approval_decision(reason: &str, remember_options: Vec<RememberOption>) -> ToolHookDecision {
    ToolHookDecision::RequireApproval(ApprovalPrompt {
        tool_use_id: String::new(),
        tool_name: String::new(),
        reason: reason.to_owned(),
        remember_options,
    })
}

impl Hook for PolicyHook {
    fn before_tool<'a>(
        &'a self,
        call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        let matched = self
            .target_tool
            .as_deref()
            .is_none_or(|name| name == call.tool_name);
        let decision = if matched {
            self.decision.clone()
        } else {
            ToolHookDecision::Allow
        };
        Box::pin(std::future::ready(Ok(decision)))
    }
}

struct MutatingHook {
    append_system: Option<String>,
    abort_before_model: Option<CoreError>,
    after_tool_replacement: Option<ToolOutput>,
}

impl Hook for MutatingHook {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if let Some(err) = &self.abort_before_model {
            return Box::pin(std::future::ready(Err(err.clone())));
        }
        if let Some(sys) = &self.append_system {
            request.system = Some(sys.clone());
        }
        Box::pin(std::future::ready(Ok(())))
    }

    fn after_tool<'a>(
        &'a self,
        _call: &'a ToolCallContext,
        output: &'a mut ToolOutput,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if let Some(replacement) = &self.after_tool_replacement {
            *output = replacement.clone();
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

fn event_kind_label(event: &AgentEvent) -> String {
    match event {
        AgentEvent::RunStarted { .. } => "RunStarted".into(),
        AgentEvent::UserMessagePersisted { turn_seq, .. } => {
            format!("UserMessagePersisted({turn_seq})")
        }
        AgentEvent::StepStarted { step_index, .. } => format!("StepStarted({step_index})"),
        AgentEvent::ModelStream { step_index, .. } => format!("ModelStream({step_index})"),
        AgentEvent::ModelCompleted { step_index, .. } => format!("ModelCompleted({step_index})"),
        AgentEvent::ToolCallStarted {
            step_index,
            tool_use_id,
            ..
        } => format!("ToolCallStarted({step_index},{tool_use_id})"),
        AgentEvent::ApprovalRequested { request } => {
            format!(
                "ApprovalRequested({},{})",
                request.step_index, request.prompt.tool_use_id
            )
        }
        AgentEvent::ApprovalResolved {
            step_index,
            tool_use_id,
            approved,
            ..
        } => format!("ApprovalResolved({step_index},{tool_use_id},{approved})"),
        AgentEvent::ToolOutputDelta {
            step_index,
            tool_use_id,
            channel,
            text,
            ..
        } => format!("ToolOutputDelta({step_index},{tool_use_id},{channel:?},{text})"),
        AgentEvent::ToolCallFinished {
            step_index,
            tool_use_id,
            ..
        } => format!("ToolCallFinished({step_index},{tool_use_id})"),
        AgentEvent::StepFinished { step_index, .. } => format!("StepFinished({step_index})"),
        AgentEvent::ContextStatusUpdated { step_index, .. } => {
            format!("ContextStatusUpdated({step_index})")
        }
        AgentEvent::ContextCompactionStarted { .. } => "ContextCompactionStarted".into(),
        AgentEvent::ContextCompacted { .. } => "ContextCompacted".into(),
        AgentEvent::ContextCompactionFailed { .. } => "ContextCompactionFailed".into(),
        AgentEvent::RunFinished { outcome, .. } => match outcome {
            RunOutcome::Completed => "RunFinished(Completed)".into(),
            RunOutcome::Cancelled => "RunFinished(Cancelled)".into(),
            RunOutcome::MaxStepsExceeded => "RunFinished(MaxStepsExceeded)".into(),
            RunOutcome::Failed { .. } => "RunFinished(Failed)".into(),
        },
    }
}

// --- 测试用例（12 组，覆盖 T-009 全部行为规格与边界） ---

#[test]
fn streams_text_and_thinking_blocks_and_merges_partial_usage_without_clobbering() {
    let stream_events = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_anthropic_01".into()),
            model: Some("claude-sonnet-4-5".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(1500),
                output_tokens: Some(1),
                cache_read_tokens: Some(800),
                cache_creation_tokens: Some(200),
                reasoning_tokens: None,
                total_tokens: None,
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Thinking,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Thinking("先分析".into()),
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Thinking("再回答".into()),
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                protocol: ProtocolKind::AnthropicMessages,
                payload: "sig_01".into(),
                item_id: None,
            }),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::BlockStart {
            index: 1,
            kind: StreamBlockKind::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "redacted_01".into(),
                    item_id: None,
                },
            },
        }),
        Ok(ModelStreamEvent::BlockStop { index: 1 }),
        Ok(ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::Text("你好，".into()),
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::Text("世界".into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 2 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                output_tokens: Some(42),
                ..PartialUsage::default()
            }),
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];

    let provider = ScriptedProvider::from_event_batches(vec![stream_events]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    assert!(format!("{runtime:?}").contains("scripted-provider"));

    let mut sink_events = Vec::new();
    let cancel = CancelSource::new().token();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_stream", "claude-sonnet-4-5", vec![user_text("hi")]),
            cancel,
            |ev| sink_events.push(ev.clone()),
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 1);
    assert_eq!(
        result.usage,
        TokenUsage {
            input_tokens: 1500,
            output_tokens: 42,
            cache_read_tokens: Some(800),
            cache_creation_tokens: Some(200),
            reasoning_tokens: None,
            total_tokens: None,
        }
    );

    let streamed_count = sink_events
        .iter()
        .filter(|ev| matches!(ev, AgentEvent::ModelStream { .. }))
        .count();
    assert_eq!(streamed_count, 14);

    let completed_resp = sink_events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::ModelCompleted { response, .. } => Some(response.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        completed_resp,
        ModelResponse {
            id: Some("msg_anthropic_01".into()),
            model: Some("claude-sonnet-4-5".into()),
            content: vec![
                ContentBlock::Thinking {
                    text: "先分析再回答".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_01".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_01".into(),
                        item_id: None,
                    },
                },
                ContentBlock::Text {
                    text: "你好，世界".into(),
                },
            ],
            stop_reason: StopReason::EndTurn,
            usage: result.usage,
        }
    );

    // 验证 Storage 写入 User 与 Assistant 两条记录且序号连续
    let stored = storage.all_messages("sess_stream");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].seq, 0);
    assert_eq!(stored[0].message.role, Role::User);
    assert_eq!(stored[1].seq, 1);
    assert_eq!(stored[1].message.role, Role::Assistant);
    assert_eq!(stored[1].message.content, completed_resp.content);
}

#[test]
fn merges_split_stop_reason_and_usage_across_consecutive_message_deltas() {
    let stream_events = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("chatcmpl_01".into()),
            model: Some("gpt-4o".into()),
            usage: None,
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("done".into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::StopSequence),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: None,
            usage: Some(PartialUsage {
                input_tokens: Some(120),
                output_tokens: Some(30),
                cache_read_tokens: Some(64),
                cache_creation_tokens: None,
                reasoning_tokens: Some(12),
                total_tokens: Some(150),
            }),
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];

    let provider = ScriptedProvider::from_event_batches(vec![stream_events]);
    let runtime = AgentRuntime::new(provider);
    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_split", "gpt-4o", vec![user_text("ping")]),
            CancelSource::new().token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(
        result.usage,
        TokenUsage {
            input_tokens: 120,
            output_tokens: 30,
            cache_read_tokens: Some(64),
            cache_creation_tokens: None,
            reasoning_tokens: Some(12),
            total_tokens: Some(150),
        }
    );
    let resp = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::ModelCompleted { response, .. } => Some(response.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(resp.stop_reason, StopReason::StopSequence);
}

#[test]
fn accumulator_handles_empty_tool_json_malformed_json_and_truncated_streams() {
    // 1. 空 ToolInputJson("") 与零增量工具块均按空对象 {} 解析，稀疏/交错 index 按升序收敛
    let mut acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::ToolUse {
                id: "call_zero".into(),
                name: "no_delta_tool".into(),
            },
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "call_empty".into(),
                name: "empty_str_tool".into(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(String::new()),
        },
        ModelStreamEvent::BlockStop { index: 2 },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ] {
        acc.push(&ev).unwrap();
    }
    let resp = acc.finish().unwrap();
    assert_eq!(
        resp.content,
        vec![
            ContentBlock::ToolUse {
                id: "call_empty".into(),
                name: "empty_str_tool".into(),
                input: json!({}),
            },
            ContentBlock::ToolUse {
                id: "call_zero".into(),
                name: "no_delta_tool".into(),
                input: json!({}),
            },
        ]
    );

    // 2. 非空畸形 JSON 返回 retryable: false
    let mut bad_json_acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "call_bad".into(),
                name: "read_file".into(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson("{bad".into()),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ] {
        bad_json_acc.push(&ev).unwrap();
    }
    let bad_err = bad_json_acc.finish().unwrap_err();
    assert!(
        matches!(
            bad_err,
            CoreError::Provider {
                retryable: false,
                ..
            }
        ),
        "畸形工具 JSON 应为不可重试 Provider 错误，实际：{bad_err:?}"
    );

    // 3. 未收到 MessageStop 提前断流（即使半截 JSON）归类为 retryable: true
    let mut truncated_acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "call_cut".into(),
                name: "read_file".into(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson("{\"path\":".into()),
        },
    ] {
        truncated_acc.push(&ev).unwrap();
    }
    let trunc_err = truncated_acc.finish().unwrap_err();
    assert!(
        matches!(
            trunc_err,
            CoreError::Provider {
                retryable: true,
                ..
            }
        ),
        "提前断流应为可重试 Provider 错误，实际：{trunc_err:?}"
    );

    // 4. 收到 MessageStop 但有块未收到 BlockStop 归类为 retryable: true
    let mut unclosed_acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("half".into()),
        },
        ModelStreamEvent::MessageStop,
    ] {
        unclosed_acc.push(&ev).unwrap();
    }
    let unclosed_err = unclosed_acc.finish().unwrap_err();
    assert!(
        matches!(
            unclosed_err,
            CoreError::Provider {
                retryable: true,
                ..
            }
        ),
        "块未闭合应为可重试 Provider 错误，实际：{unclosed_err:?}"
    );
}

#[test]
fn accumulator_derives_default_stop_reason_when_message_delta_omitted() {
    // 省略 MessageDelta 时缺省 stop_reason 推导：含 ToolUse 块推为 ToolUse，否则 EndTurn
    let mut default_text_acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageStop,
    ] {
        default_text_acc.push(&ev).unwrap();
    }
    assert_eq!(
        default_text_acc.finish().unwrap().stop_reason,
        StopReason::EndTurn
    );

    let mut default_tool_acc = ResponseAccumulator::new();
    for ev in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "call_def".into(),
                name: "ping".into(),
            },
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageStop,
    ] {
        default_tool_acc.push(&ev).unwrap();
    }
    assert_eq!(
        default_tool_acc.finish().unwrap().stop_reason,
        StopReason::ToolUse
    );
}

#[test]
fn accumulator_rejects_protocol_frame_violations_as_non_retryable() {
    // 1. 协议帧违规（重复 BlockStart、增量类型错配、MessageStop 后多余事件）归类为 retryable: false
    let mut dup_acc = ResponseAccumulator::new();
    dup_acc
        .push(&ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })
        .unwrap();
    let dup_err = dup_acc
        .push(&ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })
        .unwrap_err();
    assert!(matches!(
        dup_err,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));

    let mut mismatch_acc = ResponseAccumulator::new();
    mismatch_acc
        .push(&ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "tu".into(),
                name: "x".into(),
            },
        })
        .unwrap();
    let mismatch_err = mismatch_acc
        .push(&ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("wrong".into()),
        })
        .unwrap_err();
    assert!(matches!(
        mismatch_err,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));

    let mut post_stop_acc = ResponseAccumulator::new();
    post_stop_acc.push(&ModelStreamEvent::MessageStop).unwrap();
    let post_stop_err = post_stop_acc
        .push(&ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })
        .unwrap_err();
    assert!(matches!(
        post_stop_err,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));

    // 2. 未开启块的增量/闭合、已闭合后的增量与重复闭合均返回 retryable: false
    let mut frame_acc = ResponseAccumulator::new();
    assert!(matches!(
        frame_acc.push(&ModelStreamEvent::BlockDelta {
            index: 9,
            delta: StreamBlockDelta::Text("orphan".into()),
        }),
        Err(CoreError::Provider {
            retryable: false,
            ..
        })
    ));
    assert!(matches!(
        frame_acc.push(&ModelStreamEvent::BlockStop { index: 9 }),
        Err(CoreError::Provider {
            retryable: false,
            ..
        })
    ));
    frame_acc
        .push(&ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })
        .unwrap();
    frame_acc
        .push(&ModelStreamEvent::BlockStop { index: 0 })
        .unwrap();
    assert!(matches!(
        frame_acc.push(&ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("late".into()),
        }),
        Err(CoreError::Provider {
            retryable: false,
            ..
        })
    ));
    assert!(matches!(
        frame_acc.push(&ModelStreamEvent::BlockStop { index: 0 }),
        Err(CoreError::Provider {
            retryable: false,
            ..
        })
    ));
}

#[test]
fn executes_multi_tool_turn_in_order_routes_unknown_tools_and_passes_prepared_context() {
    let step0 = tool_use_stream(
        &[
            ("tu_1", "first_tool", r#"{"x":1}"#),
            ("tu_2", "biz_err_tool", r#"{}"#),
            ("tu_3", "ghost_tool", r#"{"y":2}"#),
        ],
        PartialUsage {
            input_tokens: Some(100),
            output_tokens: Some(25),
            cache_read_tokens: Some(40),
            cache_creation_tokens: None,
            reasoning_tokens: Some(5),
            total_tokens: Some(125),
        },
    );
    let step1 = text_only_stream(
        "已处理三个工具结果",
        PartialUsage {
            input_tokens: Some(220),
            output_tokens: Some(35),
            cache_read_tokens: Some(60),
            cache_creation_tokens: Some(10),
            reasoning_tokens: None,
            total_tokens: Some(255),
        },
        StopReason::EndTurn,
    );

    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let order = Arc::new(Mutex::new(Vec::new()));
    let tool1 = MockTool::succeeding("first_tool", "ok_from_first", Some(Arc::clone(&order)));
    let tool2 = MockTool::biz_error("biz_err_tool", "file not found", Some(Arc::clone(&order)));
    let storage = RecordingStorage::new();
    let context = RecordingContext::new(Some("prepared-system"), Some("[context-marker]"));

    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![
            Arc::clone(&tool1) as Arc<dyn Tool>,
            Arc::clone(&tool2) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_context(Arc::clone(&context) as Arc<dyn ContextPlugin>);

    let mut req = TurnRequest::new("sess_tools", "mock-model", vec![user_text("run tools")]);
    req.system = Some("raw-system".into());
    req.max_context_tokens = Some(4096);

    let result = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(
        *order.lock().expect("order lock"),
        vec!["first_tool".to_owned(), "biz_err_tool".to_owned()]
    );
    assert_eq!(
        result.usage,
        TokenUsage {
            input_tokens: 320,
            output_tokens: 60,
            cache_read_tokens: Some(100),
            cache_creation_tokens: Some(10),
            reasoning_tokens: Some(5),
            total_tokens: Some(380),
        }
    );

    // 验证第 2 步 Context::prepare 收到含 Assistant(ToolUse×3) 与 Tool(ToolResult×3) 的最新历史
    let ctx_inputs = context.recorded_inputs();
    assert_eq!(ctx_inputs.len(), 2);
    assert_eq!(ctx_inputs[0].max_context_tokens, Some(4096));
    assert_eq!(ctx_inputs[1].history.len(), 3);
    assert_eq!(ctx_inputs[1].history[1].message.role, Role::Assistant);
    assert_eq!(ctx_inputs[1].history[2].message.role, Role::Tool);
    assert_eq!(ctx_inputs[1].history[2].message.content.len(), 3);

    match &ctx_inputs[1].history[2].message.content[0] {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_use_id, "tu_1");
            assert!(!is_error);
            assert_eq!(content, &[ToolResultContent::Text("ok_from_first".into())]);
        }
        other => panic!("预期第一条 ToolResult，实际：{other:?}"),
    }
    match &ctx_inputs[1].history[2].message.content[1] {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_use_id, "tu_2");
            assert!(*is_error);
            assert_eq!(content, &[ToolResultContent::Text("file not found".into())]);
        }
        other => panic!("预期第二条 ToolResult，实际：{other:?}"),
    }
    match &ctx_inputs[1].history[2].message.content[2] {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_use_id, "tu_3");
            assert!(*is_error);
            assert!(matches!(
                content.first(),
                Some(ToolResultContent::Text(msg)) if msg.contains("ghost_tool")
            ));
        }
        other => panic!("预期未注册工具生成 is_error: true 结果，实际：{other:?}"),
    }

    // 验证模型实际收到的是 Context::prepare 改写后的 PreparedContext
    let model_reqs = provider.recorded_requests();
    assert_eq!(model_reqs.len(), 2);
    assert_eq!(model_reqs[1].system.as_deref(), Some("prepared-system"));
    assert_eq!(model_reqs[1].messages.len(), 4);
    assert_eq!(
        model_reqs[1].messages[0],
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "[context-marker]".into(),
            }],
        }
    );

    // 验证 Storage 完整写入 4 条消息（User、Assistant、Tool、Assistant）
    let stored = storage.all_messages("sess_tools");
    assert_eq!(stored.len(), 4);
    assert_eq!(
        stored.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
}

#[test]
fn cancels_during_model_stream_and_retains_prior_step_usage() {
    let step0 = tool_use_stream(
        &[("tu_1", "echo", "{}")],
        PartialUsage {
            input_tokens: Some(110),
            output_tokens: Some(22),
            cache_read_tokens: Some(30),
            ..PartialUsage::default()
        },
    );
    let step1_hanging = vec![
        StreamAction::Emit(Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_hang".into()),
            model: Some("mock-model".into()),
            usage: None,
        })),
        StreamAction::Emit(Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })),
        StreamAction::Emit(Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("partial".into()),
        })),
        StreamAction::HangForever,
    ];

    let provider = ScriptedProvider::from_steps(vec![
        ProviderStep::Stream(step0.into_iter().map(StreamAction::Emit).collect()),
        ProviderStep::Stream(step1_hanging),
    ]);
    let tool = MockTool::succeeding("echo", "echoed", None);
    let storage = RecordingStorage::new();
    let hook = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![tool as Arc<dyn Tool>])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&hook) as Arc<dyn Hook>]);

    let source = CancelSource::new();
    let wake = CountingWake::new();
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);

    let mut fut = runtime.run_turn(
        TurnRequest::new("sess_cancel_stream", "mock-model", vec![user_text("go")]),
        source.token(),
    );

    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(wake.count(), 0);

    source.cancel();
    assert!(wake.count() >= 1);

    let result = match fut.as_mut().poll(&mut cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("触发取消后流式挂起任务必须立即就绪"),
    };

    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert_eq!(result.steps_completed, 1);
    assert_eq!(
        result.usage,
        TokenUsage {
            input_tokens: 110,
            output_tokens: 22,
            cache_read_tokens: Some(30),
            cache_creation_tokens: None,
            reasoning_tokens: None,
            total_tokens: None,
        }
    );
    assert_eq!(
        event_kind_label(hook.events().last().unwrap()),
        "RunFinished(Cancelled)"
    );
    // Storage 仅保留 User + Step 0 的配对 Assistant/Tool，不含 Step 1 半截输出
    let stored = storage.all_messages("sess_cancel_stream");
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[1].message.role, Role::Assistant);
    assert_eq!(stored[2].message.role, Role::Tool);
}

#[test]
fn cancels_mid_multi_tool_step_preserving_completed_results_and_pairing_remaining_atomically() {
    let step0 = tool_use_stream(
        &[
            ("tu_1", "tool_1", "{}"),
            ("tu_2", "tool_2_hang", "{}"),
            ("tu_3", "tool_3_never", "{}"),
        ],
        PartialUsage {
            input_tokens: Some(88),
            output_tokens: Some(19),
            ..PartialUsage::default()
        },
    );

    let provider = ScriptedProvider::from_event_batches(vec![step0]);
    let tool1 = MockTool::succeeding("tool_1", "real_result_1", None);
    let tool2 = MockTool::hanging("tool_2_hang", None);
    let tool3 = MockTool::succeeding("tool_3_never", "should_not_run", None);
    let storage = RecordingStorage::new();
    let hook = EventCollectorHook::new();

    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            Arc::clone(&tool1) as Arc<dyn Tool>,
            Arc::clone(&tool2) as Arc<dyn Tool>,
            Arc::clone(&tool3) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&hook) as Arc<dyn Hook>]);

    let source = CancelSource::new();
    let wake = CountingWake::new();
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);

    let mut fut = runtime.run_turn(
        TurnRequest::new("sess_cancel_tool", "mock-model", vec![user_text("batch")]),
        source.token(),
    );

    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(tool1.calls(), 1);
    assert_eq!(tool2.calls(), 1);
    assert_eq!(tool3.calls(), 0);

    source.cancel();
    assert!(wake.count() >= 1);

    let result = match fut.as_mut().poll(&mut cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("工具挂起被取消后必须立即收敛"),
    };

    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert_eq!(result.steps_completed, 0);
    assert_eq!(result.usage.input_tokens, 88);
    assert_eq!(result.usage.output_tokens, 19);
    assert_eq!(tool3.calls(), 0);
    assert_eq!(
        event_kind_label(hook.events().last().unwrap()),
        "RunFinished(Cancelled)"
    );

    // 验证步末单次原子写入 [Assistant(ToolUse×3), Tool(ToolResult×3)]
    let batches = storage.append_batches();
    assert_eq!(
        batches.len(),
        2,
        "预期仅 2 次写入：本轮用户输入 + 步末配对原子批"
    );
    let step_batch = &batches[1];
    assert_eq!(step_batch.len(), 2);
    assert_eq!(step_batch[0].message.role, Role::Assistant);
    assert_eq!(step_batch[1].message.role, Role::Tool);
    assert_eq!(step_batch[1].message.content.len(), 3);

    match &step_batch[1].message.content[0] {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            assert_eq!(tool_use_id, "tu_1");
            assert!(!is_error);
            assert_eq!(content, &[ToolResultContent::Text("real_result_1".into())]);
        }
        other => panic!("前序已完成工具必须保留真实结果，实际：{other:?}"),
    }
    for (idx, expected_id) in [(1, "tu_2"), (2, "tu_3")] {
        match &step_batch[1].message.content[idx] {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                assert_eq!(tool_use_id, expected_id);
                assert!(*is_error);
                assert!(!content.is_empty());
            }
            other => panic!("未完成工具 {expected_id} 必须补齐取消错误结果，实际：{other:?}"),
        }
    }
}

#[test]
fn cancels_during_approval_wait_and_pairs_all_tool_uses_in_storage() {
    // 场景 A：单线程 Poll::Pending 精确验证审批等待取消 + 前序工具真实结果保留 + broker 槽位清理
    let step0 = tool_use_stream(
        &[("tu_1", "safe_tool", "{}"), ("tu_2", "danger_tool", "{}")],
        PartialUsage {
            input_tokens: Some(60),
            output_tokens: Some(15),
            ..PartialUsage::default()
        },
    );
    let provider = ScriptedProvider::from_event_batches(vec![step0]);
    let safe_tool = MockTool::succeeding("safe_tool", "safe_ok", None);
    let danger_tool = MockTool::succeeding("danger_tool", "should_not_run", None);
    let storage = RecordingStorage::new();
    let broker = ApprovalBroker::new();
    let policy = PolicyHook::for_tool("danger_tool", approval_decision("需要审批", Vec::new()));

    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            Arc::clone(&safe_tool) as Arc<dyn Tool>,
            Arc::clone(&danger_tool) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![policy as Arc<dyn Hook>])
        .with_approval_handler(Arc::new(broker.clone()) as Arc<dyn ApprovalHandler>);

    let source = CancelSource::new();
    let wake = CountingWake::new();
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);
    let mut fut = runtime.run_turn(
        TurnRequest::new(
            "sess_cancel_approval",
            "mock-model",
            vec![user_text("approve me")],
        ),
        source.token(),
    );

    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(safe_tool.calls(), 1);
    assert_eq!(danger_tool.calls(), 0);
    assert!(broker.is_pending("tu_2"));
    assert_eq!(broker.pending_requests().len(), 1);

    source.cancel();
    assert!(wake.count() >= 1);

    let result = match fut.as_mut().poll(&mut cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("审批挂起期间触发取消后必须立即就绪"),
    };
    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert_eq!(danger_tool.calls(), 0);
    assert!(broker.pending_requests().is_empty());
    assert!(!broker.resolve("tu_2", ApprovalDecision::Approve));

    let batches = storage.append_batches();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[1].len(), 2);
    assert_eq!(batches[1][1].message.content.len(), 2);
    assert!(matches!(
        &batches[1][1].message.content[0],
        ContentBlock::ToolResult {
            tool_use_id,
            is_error: false,
            ..
        } if tool_use_id == "tu_1"
    ));
    assert!(matches!(
        &batches[1][1].message.content[1],
        ContentBlock::ToolResult {
            tool_use_id,
            is_error: true,
            ..
        } if tool_use_id == "tu_2"
    ));
    // 审批等待期间取消：等待中的工具记 Cancelled、耗时 0，前序已完成工具记 Completed。
    let approval_traces = storage.traces();
    assert_eq!(approval_traces.len(), 1);
    assert_eq!(approval_traces[0].status, TraceStepStatus::Cancelled);
    let approval_tools: Vec<(&str, TraceToolStatus, u64)> = approval_traces[0]
        .tool_calls
        .iter()
        .map(|t| (t.tool_use_id.as_str(), t.status, t.duration_ms))
        .collect();
    assert_eq!(approval_tools[0].0, "tu_1");
    assert_eq!(approval_tools[0].1, TraceToolStatus::Completed);
    assert_eq!(approval_tools[1], ("tu_2", TraceToolStatus::Cancelled, 0));
    assert_eq!(approval_tools.len(), 2);

    // 场景 B：跨线程在审批挂起后通过 CancelSource::cancel() 唤醒阻塞线程
    let mt_provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[("tu_mt", "danger_tool", "{}")],
        PartialUsage::default(),
    )]);
    let mt_broker = ApprovalBroker::new();
    let mt_policy = PolicyHook::for_all(approval_decision("跨线程取消测试", Vec::new()));
    let mt_signal = Arc::new((Mutex::new(false), Condvar::new()));
    struct NotifyOnApprovalHook(Arc<(Mutex<bool>, Condvar)>);
    impl Hook for NotifyOnApprovalHook {
        fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
            if matches!(event, AgentEvent::ApprovalRequested { .. }) {
                let (lock, cv) = &*self.0;
                *lock.lock().expect("notify lock") = true;
                cv.notify_all();
            }
            Box::pin(std::future::ready(()))
        }
    }
    let mt_runtime = AgentRuntime::new(mt_provider)
        .with_tools(vec![
            MockTool::succeeding("danger_tool", "x", None) as Arc<dyn Tool>
        ])
        .with_hooks(vec![
            mt_policy as Arc<dyn Hook>,
            Arc::new(NotifyOnApprovalHook(Arc::clone(&mt_signal))) as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(mt_broker.clone()) as Arc<dyn ApprovalHandler>);
    let mt_source = CancelSource::new();
    let mt_token = mt_source.token();

    thread::scope(|scope| {
        let cancel_handle = mt_source.clone();
        let signal = Arc::clone(&mt_signal);
        let broker_check = mt_broker.clone();
        scope.spawn(move || {
            let (lock, cv) = &*signal;
            let mut started = lock.lock().expect("notify lock");
            while !*started {
                started = cv.wait(started).expect("notify wait");
            }
            // 槽位已在广播 ApprovalRequested 前同步注册，无需自旋等待 is_pending。
            assert!(broker_check.is_pending("tu_mt"));
            cancel_handle.cancel();
        });

        let mt_res = block_on_with_timeout(
            mt_runtime.run_turn(
                TurnRequest::new("sess_mt", "mock-model", vec![user_text("mt")]),
                mt_token,
            ),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(mt_res.outcome, RunOutcome::Cancelled);
    });
}

#[test]
fn approval_broker_suspends_on_approve_and_preserves_strict_event_order() {
    // 批准路径 + 严格 14 段事件顺序校验（Hook::on_event 与外部 event_sink 一致）
    let step0 = tool_use_stream(
        &[("tu_approve", "run_cmd", r#"{"cmd":"git status"}"#)],
        PartialUsage {
            input_tokens: Some(50),
            output_tokens: Some(10),
            ..PartialUsage::default()
        },
    );
    let step1 = text_only_stream(
        "命令已完成",
        PartialUsage {
            input_tokens: Some(70),
            output_tokens: Some(12),
            ..PartialUsage::default()
        },
        StopReason::EndTurn,
    );
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let tool = MockTool::succeeding("run_cmd", "clean working tree", None);
    let broker = ApprovalBroker::new();
    let collector = EventCollectorHook::new();
    let policy = PolicyHook::for_all(approval_decision("执行终端命令需确认", Vec::new()));

    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_hooks(vec![
            Arc::clone(&collector) as Arc<dyn Hook>,
            policy as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(broker.clone()) as Arc<dyn ApprovalHandler>);

    let sink_events = Arc::new(Mutex::new(Vec::new()));
    let sink_clone = Arc::clone(&sink_events);

    // 使用重入安全 Waker 验证 resolve() 释放锁后再唤醒不会死锁
    struct ReentrantBrokerWake {
        broker: ApprovalBroker,
        wakes: AtomicUsize,
    }
    impl Wake for ReentrantBrokerWake {
        fn wake(self: Arc<Self>) {
            let _ = self.broker.pending_requests();
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }
    let wake = Arc::new(ReentrantBrokerWake {
        broker: broker.clone(),
        wakes: AtomicUsize::new(0),
    });
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);

    let mut fut = runtime.run_turn_with_sink(
        TurnRequest::new(
            "sess_approve",
            "mock-model",
            vec![user_text("check status")],
        ),
        CancelSource::new().token(),
        move |ev| sink_clone.lock().expect("sink lock").push(ev.clone()),
    );

    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(tool.calls(), 0, "审批确认前不得提前执行工具");
    let pending = broker.pending_requests();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].prompt.tool_use_id, "tu_approve");
    assert_eq!(
        event_kind_label(collector.events().last().unwrap()),
        "ApprovalRequested(0,tu_approve)"
    );

    assert!(broker.resolve("tu_approve", ApprovalDecision::Approve));
    assert!(!broker.resolve("tu_approve", ApprovalDecision::Approve));
    assert_eq!(wake.wakes.load(Ordering::SeqCst), 1);

    let result = match fut.as_mut().poll(&mut cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("审批批准后循环必须恢复完成"),
    };
    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(tool.calls(), 1);
    assert!(broker.pending_requests().is_empty());

    let hook_events = collector.events();
    let external_events = sink_events.lock().expect("sink lock").clone();
    assert_eq!(hook_events, external_events);

    // 折叠连续 ModelStream 校验严格事件顺序（含每步模型前上下文水位推送 ContextStatusUpdated）
    let mut collapsed = Vec::new();
    for ev in &hook_events {
        let label = event_kind_label(ev);
        if label.starts_with("ModelStream(") && collapsed.last() == Some(&label) {
            continue;
        }
        collapsed.push(label);
    }
    assert_eq!(
        collapsed,
        vec![
            "RunStarted",
            "UserMessagePersisted(0)",
            "StepStarted(0)",
            "ContextStatusUpdated(0)",
            "ModelStream(0)",
            "ModelCompleted(0)",
            "ToolCallStarted(0,tu_approve)",
            "ApprovalRequested(0,tu_approve)",
            "ApprovalResolved(0,tu_approve,true)",
            "ToolCallFinished(0,tu_approve)",
            "StepFinished(0)",
            "StepStarted(1)",
            "ContextStatusUpdated(1)",
            "ModelStream(1)",
            "ModelCompleted(1)",
            "StepFinished(1)",
            "RunFinished(Completed)",
        ]
    );
}

#[test]
fn approval_broker_suspends_on_deny_skips_tool_and_feeds_reason_to_model() {
    // 拒绝路径 -> 发出 ApprovalResolved(false)、跳过 Tool::execute、将拒绝原因回喂模型
    let deny_step0 = tool_use_stream(
        &[("tu_deny", "run_cmd", r#"{"cmd":"rm -rf tmp"}"#)],
        PartialUsage::default(),
    );
    let deny_step1 = text_only_stream(
        "好的，已放弃执行",
        PartialUsage::default(),
        StopReason::EndTurn,
    );
    let deny_provider = ScriptedProvider::from_event_batches(vec![deny_step0, deny_step1]);
    let deny_tool = MockTool::succeeding("run_cmd", "must_not_run", None);
    let deny_broker = ApprovalBroker::new();
    let deny_collector = EventCollectorHook::new();
    let deny_policy = PolicyHook::for_all(approval_decision("删除文件需确认", Vec::new()));
    let deny_runtime = AgentRuntime::new(Arc::clone(&deny_provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![Arc::clone(&deny_tool) as Arc<dyn Tool>])
        .with_hooks(vec![
            Arc::clone(&deny_collector) as Arc<dyn Hook>,
            deny_policy as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(deny_broker.clone()) as Arc<dyn ApprovalHandler>);

    let deny_wake = CountingWake::new();
    let deny_waker = Waker::from(Arc::clone(&deny_wake));
    let mut deny_cx = TaskContext::from_waker(&deny_waker);
    let mut deny_fut = deny_runtime.run_turn(
        TurnRequest::new("sess_deny", "mock-model", vec![user_text("delete")]),
        CancelSource::new().token(),
    );

    assert!(matches!(
        deny_fut.as_mut().poll(&mut deny_cx),
        Poll::Pending
    ));
    assert!(deny_broker.resolve(
        "tu_deny",
        ApprovalDecision::Deny {
            reason: Some("用户拒绝删除".into()),
        }
    ));
    let deny_res = match deny_fut.as_mut().poll(&mut deny_cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("审批拒绝后循环必须恢复完成"),
    };
    assert_eq!(deny_res.outcome, RunOutcome::Completed);
    assert_eq!(deny_tool.calls(), 0, "审批拒绝时必须跳过 Tool::execute");

    let resolved_ev = deny_collector
        .events()
        .into_iter()
        .find(|ev| matches!(ev, AgentEvent::ApprovalResolved { .. }))
        .unwrap();
    assert_eq!(
        resolved_ev,
        AgentEvent::ApprovalResolved {
            session_id: "sess_deny".into(),
            step_index: 0,
            tool_use_id: "tu_deny".into(),
            approved: false,
            reason: Some("用户拒绝删除".into()),
        }
    );

    let reqs = deny_provider.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[1].messages[2],
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_deny".into(),
                content: vec![ToolResultContent::Text("用户拒绝删除".into())],
                is_error: true,
            }],
        }
    );
}

#[test]
fn fails_closed_when_approval_required_without_approval_handler() {
    let step0 = tool_use_stream(&[("tu_fc", "write_file", "{}")], PartialUsage::default());
    let step1 = text_only_stream("无法写入", PartialUsage::default(), StopReason::EndTurn);
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let tool = MockTool::succeeding("write_file", "written", None);
    let policy = PolicyHook::for_all(approval_decision("写盘需人工批准", Vec::new()));
    let collector = EventCollectorHook::new();

    // 刻意不调用 with_approval_handler
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_hooks(vec![
            Arc::clone(&collector) as Arc<dyn Hook>,
            policy as Arc<dyn Hook>,
        ]);

    let result = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_fc", "mock-model", vec![user_text("write")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(tool.calls(), 0, "未配置审批处理器时必须默认拒绝执行");
    assert!(
        !collector
            .events()
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ApprovalRequested { .. })),
        "未配置审批处理器时不发出悬挂的 ApprovalRequested"
    );

    let reqs = provider.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert!(matches!(
        &reqs[1].messages[2].content[0],
        ContentBlock::ToolResult {
            tool_use_id,
            is_error: true,
            ..
        } if tool_use_id == "tu_fc"
    ));
}

#[test]
fn enforces_hook_priority_after_tool_mutation_and_before_model_abort() {
    // 1. 多 Hook 优先级：Deny > RequireApproval > Allow
    let step0 = tool_use_stream(&[("tu_prio", "shell", "{}")], PartialUsage::default());
    let step1 = text_only_stream("收到拒绝", PartialUsage::default(), StopReason::EndTurn);
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let tool = MockTool::succeeding("shell", "executed", None);
    let broker = ApprovalBroker::new();

    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_hooks(vec![
            PolicyHook::for_all(ToolHookDecision::Allow) as Arc<dyn Hook>,
            PolicyHook::for_all(approval_decision("需审批", Vec::new())) as Arc<dyn Hook>,
            PolicyHook::for_all(ToolHookDecision::Deny {
                reason: "命中高危黑名单".into(),
            }) as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(broker.clone()) as Arc<dyn ApprovalHandler>);

    let result = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_prio", "mock-model", vec![user_text("exec")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(tool.calls(), 0);
    assert!(broker.pending_requests().is_empty());
    let reqs = provider.recorded_requests();
    assert_eq!(
        reqs[1].messages[2].content[0],
        ContentBlock::ToolResult {
            tool_use_id: "tu_prio".into(),
            content: vec![ToolResultContent::Text("命中高危黑名单".into())],
            is_error: true,
        }
    );

    // 1b. 空原因的 Deny 同样必须生效，绝不能退化为 Allow 或 RequireApproval
    let empty_deny_provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_empty_deny", "shell", "{}")], PartialUsage::default()),
        text_only_stream("已拦截", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let empty_deny_tool = MockTool::succeeding("shell", "must_not_run", None);
    let empty_deny_runtime = AgentRuntime::new(empty_deny_provider)
        .with_tools(vec![Arc::clone(&empty_deny_tool) as Arc<dyn Tool>])
        .with_hooks(vec![PolicyHook::for_all(ToolHookDecision::Deny {
            reason: "   ".into(),
        }) as Arc<dyn Hook>]);
    let empty_deny_res = block_on_with_timeout(
        empty_deny_runtime.run_turn(
            TurnRequest::new("sess_empty_deny", "mock-model", vec![user_text("exec")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(empty_deny_res.outcome, RunOutcome::Completed);
    assert_eq!(empty_deny_tool.calls(), 0, "空原因 Deny 不得放行工具执行");

    // 2. 多个 RequireApproval 合并原因并清空 remember_options，同时验证 after_tool 修改输出与 before_model 修改请求
    let step0_req = tool_use_stream(&[("tu_ra", "shell", "{}")], PartialUsage::default());
    let step1_req = text_only_stream("ok", PartialUsage::default(), StopReason::EndTurn);
    let provider2 = ScriptedProvider::from_event_batches(vec![step0_req, step1_req]);
    let tool2 = MockTool::succeeding("shell", "raw_secret_output", None);
    let broker2 = ApprovalBroker::new();
    let mutator = Arc::new(MutatingHook {
        append_system: Some("hook-injected-system".into()),
        abort_before_model: None,
        after_tool_replacement: Some(ToolOutput {
            content: vec![ToolResultContent::Text("[redacted_by_hook]".into())],
            is_error: false,
            display_text: None,
        }),
    });
    let opt = RememberOption {
        option_id: "tool:shell".into(),
        label: "总是允许 shell".into(),
        payload: RememberPayload::Tool {
            tool_name: "shell".into(),
        },
    };
    let runtime2 = AgentRuntime::new(Arc::clone(&provider2) as Arc<dyn ModelProvider>)
        .with_tools(vec![tool2 as Arc<dyn Tool>])
        .with_hooks(vec![
            PolicyHook::for_all(ToolHookDecision::Allow) as Arc<dyn Hook>,
            PolicyHook::for_all(approval_decision("主策略提示", vec![opt])) as Arc<dyn Hook>,
            PolicyHook::for_all(approval_decision("扩展收紧", Vec::new())) as Arc<dyn Hook>,
            mutator as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(broker2.clone()) as Arc<dyn ApprovalHandler>);

    let wake = CountingWake::new();
    let waker = Waker::from(Arc::clone(&wake));
    let mut cx = TaskContext::from_waker(&waker);
    let mut fut = runtime2.run_turn(
        TurnRequest::new("sess_ra", "mock-model", vec![user_text("run")]),
        CancelSource::new().token(),
    );

    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    let pending = broker2.pending_requests();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].prompt.reason.contains("主策略提示"));
    assert!(pending[0].prompt.reason.contains("扩展收紧"));
    assert!(pending[0].prompt.remember_options.is_empty());
    assert!(broker2.resolve("tu_ra", ApprovalDecision::Approve));

    let res2 = match fut.as_mut().poll(&mut cx) {
        Poll::Ready(r) => r.unwrap(),
        Poll::Pending => panic!("审批通过后应完成"),
    };
    assert_eq!(res2.outcome, RunOutcome::Completed);

    let reqs2 = provider2.recorded_requests();
    assert_eq!(reqs2[0].system.as_deref(), Some("hook-injected-system"));
    assert_eq!(
        reqs2[1].messages[2].content[0],
        ContentBlock::ToolResult {
            tool_use_id: "tu_ra".into(),
            content: vec![ToolResultContent::Text("[redacted_by_hook]".into())],
            is_error: false,
        }
    );

    // 3. before_model 返回 Err 中止本次请求，发出 RunFinished(Failed) 且不调用 provider
    let provider3 = ScriptedProvider::from_event_batches(vec![]);
    let collector3 = EventCollectorHook::new();
    let aborter = Arc::new(MutatingHook {
        append_system: None,
        abort_before_model: Some(CoreError::PolicyDenied {
            reason: "模型调用被审计 Hook 阻断".into(),
        }),
        after_tool_replacement: None,
    });
    let runtime3 =
        AgentRuntime::new(Arc::clone(&provider3) as Arc<dyn ModelProvider>).with_hooks(vec![
            Arc::clone(&collector3) as Arc<dyn Hook>,
            aborter as Arc<dyn Hook>,
        ]);

    let err = block_on_with_timeout(
        runtime3.run_turn(
            TurnRequest::new("sess_abort", "mock-model", vec![user_text("blocked")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();

    assert_eq!(
        err,
        CoreError::PolicyDenied {
            reason: "模型调用被审计 Hook 阻断".into(),
        }
    );
    assert!(provider3.recorded_requests().is_empty());
    assert_eq!(
        event_kind_label(collector3.events().last().unwrap()),
        "RunFinished(Failed)"
    );
}

#[test]
fn stops_at_max_steps_and_propagates_context_and_storage_errors() {
    // 1. 持续 ToolUse 达 max_steps 返回 Ok(MaxStepsExceeded)，每步在 Storage 配对完整
    let batches: Vec<_> = (0..3)
        .map(|i| {
            let id = format!("tu_{i}");
            tool_use_stream(
                &[(&id, "loop_tool", "{}")],
                PartialUsage {
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                    ..PartialUsage::default()
                },
            )
        })
        .collect();
    let provider = ScriptedProvider::from_event_batches(batches);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::succeeding("loop_tool", "again", None) as Arc<dyn Tool>
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let mut req = TurnRequest::new("sess_max", "mock-model", vec![user_text("loop")]);
    assert_eq!(req.max_steps, None);
    req.max_steps = NonZeroU32::new(3);

    let res = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(res.outcome, RunOutcome::MaxStepsExceeded);
    assert_eq!(res.steps_completed, 3);
    assert_eq!(res.usage.input_tokens, 30);
    assert_eq!(res.usage.output_tokens, 15);
    assert_eq!(
        event_kind_label(collector.events().last().unwrap()),
        "RunFinished(MaxStepsExceeded)"
    );
    // 1 User + 3 * (Assistant + Tool) = 7 条消息，绝无未配对 ToolUse
    assert_eq!(storage.all_messages("sess_max").len(), 7);

    // 2. Context::prepare 失败 -> RunFinished(Failed) + Err(Context)
    let ctx_collector = EventCollectorHook::new();
    let ctx_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
        .with_context(RecordingContext::failing("context overflow") as Arc<dyn ContextPlugin>)
        .with_hooks(vec![Arc::clone(&ctx_collector) as Arc<dyn Hook>]);
    let ctx_err = block_on_with_timeout(
        ctx_runtime.run_turn(
            TurnRequest::new("sess_ctx_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(ctx_err, CoreError::Context { .. }));
    assert_eq!(
        event_kind_label(ctx_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );

    // 3. Storage::load_messages 与 append_messages 失败 -> RunFinished(Failed) + Err(Storage)
    let load_fail_storage = RecordingStorage::new();
    load_fail_storage.fail_load.store(true, Ordering::SeqCst);
    let load_collector = EventCollectorHook::new();
    let load_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
        .with_storage(load_fail_storage as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&load_collector) as Arc<dyn Hook>]);
    let load_err = block_on_with_timeout(
        load_runtime.run_turn(
            TurnRequest::new("sess_load_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(load_err, CoreError::Storage { .. }));
    assert_eq!(
        event_kind_label(load_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );

    let append_fail_storage = RecordingStorage::new();
    *append_fail_storage
        .fail_append_on_call
        .lock()
        .expect("fail_append lock") = Some(1);
    let append_collector = EventCollectorHook::new();
    let append_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![
        text_only_stream("hi", PartialUsage::default(), StopReason::EndTurn),
    ]))
    .with_storage(append_fail_storage as Arc<dyn Storage>)
    .with_hooks(vec![Arc::clone(&append_collector) as Arc<dyn Hook>]);
    let append_err = block_on_with_timeout(
        append_runtime.run_turn(
            TurnRequest::new("sess_append_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(append_err, CoreError::Storage { .. }));
    assert_eq!(
        event_kind_label(append_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );
}

#[test]
fn propagates_provider_and_tool_errors_and_rejects_invalid_inputs_or_precancel() {
    // 1. ModelProvider 建流失败与流内错误 -> RunFinished(Failed) + Err(Provider)
    let prov_collector = EventCollectorHook::new();
    let prov_runtime = AgentRuntime::new(ScriptedProvider::from_steps(vec![ProviderStep::Error(
        CoreError::Provider {
            code: Some("overloaded".into()),
            message: "upstream 529".into(),
            retryable: true,
            status_code: Some(529),
        },
    )]))
    .with_hooks(vec![Arc::clone(&prov_collector) as Arc<dyn Hook>]);
    let prov_err = block_on_with_timeout(
        prov_runtime.run_turn(
            TurnRequest::new("sess_prov_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(
        prov_err,
        CoreError::Provider {
            status_code: Some(529),
            ..
        }
    ));
    assert_eq!(
        event_kind_label(prov_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );

    let mid_stream_collector = EventCollectorHook::new();
    let mid_stream_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: None,
            model: None,
            usage: None,
        }),
        Err(CoreError::Provider {
            code: Some("stream_error".into()),
            message: "mid-stream reset".into(),
            retryable: true,
            status_code: None,
        }),
    ]]))
    .with_hooks(vec![Arc::clone(&mid_stream_collector) as Arc<dyn Hook>]);
    let mid_err = block_on_with_timeout(
        mid_stream_runtime.run_turn(
            TurnRequest::new("sess_mid_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(mid_err, CoreError::Provider { .. }));
    assert_eq!(
        event_kind_label(mid_stream_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );

    // 2. 前序工具成功而后序工具返回宿主级 Err(CoreError::Tool) -> 保留前序配对并上报失败
    let tool_storage = RecordingStorage::new();
    let tool_collector = EventCollectorHook::new();
    let tool_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_ok", "ok_tool", "{}"), ("tu_crash", "crash_tool", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "persisted_side_effect", None) as Arc<dyn Tool>,
            MockTool::host_error("crash_tool", "sandbox crashed") as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&tool_storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&tool_collector) as Arc<dyn Hook>]);
    let tool_err = block_on_with_timeout(
        tool_runtime.run_turn(
            TurnRequest::new("sess_tool_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(tool_err, CoreError::Tool { .. }));
    assert_eq!(
        event_kind_label(tool_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );
    let stored_after_crash = tool_storage.all_messages("sess_tool_err");
    assert_eq!(stored_after_crash.len(), 3);
    assert_eq!(stored_after_crash[1].message.role, Role::Assistant);
    assert_eq!(stored_after_crash[2].message.role, Role::Tool);
    assert_eq!(stored_after_crash[2].message.content.len(), 2);

    // 3. 非法入参（空 model / 空 session_id）与预取消 token（max_steps == 0 已由 NonZeroU32 类型排除）
    let invalid_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]));
    assert!(matches!(
        block_on_with_timeout(
            invalid_runtime.run_turn(
                TurnRequest::new("   ", "m", vec![user_text("x")]),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        ),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        block_on_with_timeout(
            invalid_runtime.run_turn(
                TurnRequest::new("s", "", vec![user_text("x")]),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        ),
        Err(CoreError::InvalidInput { .. })
    ));

    let pre_cancel = CancelSource::new();
    pre_cancel.cancel();
    let pre_res = block_on_with_timeout(
        invalid_runtime.run_turn(
            TurnRequest::new("sess_pre", "mock-model", vec![user_text("x")]),
            pre_cancel.token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(pre_res.outcome, RunOutcome::Cancelled);
    assert_eq!(pre_res.steps_completed, 0);
    assert!(pre_res.messages.is_empty());
}

#[test]
fn multi_turn_session_loads_prior_history_from_storage_with_monotonic_seq() {
    let provider = ScriptedProvider::from_event_batches(vec![
        text_only_stream("第一轮回答", PartialUsage::default(), StopReason::EndTurn),
        text_only_stream("第二轮回答", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    let turn1 = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_multi", "mock-model", vec![user_text("第一问")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(turn1.outcome, RunOutcome::Completed);

    let turn2 = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_multi", "mock-model", vec![user_text("第二问")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(turn2.outcome, RunOutcome::Completed);

    // 验证第二轮发给模型的历史包含第一轮问答与第二问（共 3 条）
    let reqs = provider.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].messages.len(), 3);
    assert_eq!(reqs[1].messages[0], user_text("第一问"));
    assert_eq!(reqs[1].messages[1].role, Role::Assistant);
    assert_eq!(reqs[1].messages[2], user_text("第二问"));

    // 验证 Storage 全部 4 条消息 seq 严格连续递增
    let stored = storage.all_messages("sess_multi");
    assert_eq!(stored.len(), 4);
    assert_eq!(
        stored.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert_eq!(
        stored.iter().map(|m| m.message.role).collect::<Vec<_>>(),
        vec![Role::User, Role::Assistant, Role::User, Role::Assistant]
    );
}

#[test]
fn approval_broker_accepts_sync_and_cross_thread_resolve_immediately_on_event() {
    // 1. 收到 ApprovalRequested 时在 event_sink 内同步 resolve，不得丢裁决或卡死
    let provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_sync", "run_cmd", "{}")], PartialUsage::default()),
        text_only_stream("同步批准完成", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let tool = MockTool::succeeding("run_cmd", "sync_ok", None);
    let broker = ApprovalBroker::new();
    let policy = PolicyHook::for_all(approval_decision("同步回调批准测试", Vec::new()));
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_hooks(vec![policy as Arc<dyn Hook>])
        .with_approval_handler(Arc::new(broker.clone()) as Arc<dyn ApprovalHandler>);

    let broker_in_sink = broker.clone();
    let resolved_in_sink = Arc::new(AtomicBool::new(false));
    let resolved_flag = Arc::clone(&resolved_in_sink);

    let res = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_sync_approve", "mock-model", vec![user_text("go")]),
            CancelSource::new().token(),
            move |ev| {
                if let AgentEvent::ApprovalRequested { request } = ev {
                    let ok = broker_in_sink
                        .resolve(&request.prompt.tool_use_id, ApprovalDecision::Approve);
                    resolved_flag.store(ok, Ordering::SeqCst);
                }
            },
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(res.outcome, RunOutcome::Completed);
    assert!(resolved_in_sink.load(Ordering::SeqCst));
    assert_eq!(tool.calls(), 1);
    assert!(broker.pending_requests().is_empty());

    // 2. 跨线程收到 ApprovalRequested 后不自旋 is_pending 直接 resolve，连续多轮稳定通过
    for round in 0..20 {
        let tool_id = format!("tu_mt_approve_{round}");
        let mt_provider = ScriptedProvider::from_event_batches(vec![
            tool_use_stream(&[(&tool_id, "run_cmd", "{}")], PartialUsage::default()),
            text_only_stream(
                "跨线程批准完成",
                PartialUsage::default(),
                StopReason::EndTurn,
            ),
        ]);
        let mt_tool = MockTool::succeeding("run_cmd", "mt_ok", None);
        let mt_broker = ApprovalBroker::new();
        let mt_policy = PolicyHook::for_all(approval_decision("跨线程立即批准测试", Vec::new()));
        let signal = Arc::new((Mutex::new(Option::<String>::None), Condvar::new()));

        struct SignalOnApprovalHook(Arc<(Mutex<Option<String>>, Condvar)>);
        impl Hook for SignalOnApprovalHook {
            fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
                if let AgentEvent::ApprovalRequested { request } = event {
                    let (lock, cv) = &*self.0;
                    *lock.lock().expect("signal lock") = Some(request.prompt.tool_use_id.clone());
                    cv.notify_all();
                }
                Box::pin(std::future::ready(()))
            }
        }

        let mt_runtime = AgentRuntime::new(mt_provider)
            .with_tools(vec![Arc::clone(&mt_tool) as Arc<dyn Tool>])
            .with_hooks(vec![
                mt_policy as Arc<dyn Hook>,
                Arc::new(SignalOnApprovalHook(Arc::clone(&signal))) as Arc<dyn Hook>,
            ])
            .with_approval_handler(Arc::new(mt_broker.clone()) as Arc<dyn ApprovalHandler>);

        thread::scope(|scope| {
            let sig = Arc::clone(&signal);
            let broker_bg = mt_broker.clone();
            scope.spawn(move || {
                let (lock, cv) = &*sig;
                let mut guard = lock.lock().expect("signal lock");
                let id = loop {
                    if let Some(id) = guard.take() {
                        break id;
                    }
                    guard = cv.wait(guard).expect("signal wait");
                };
                assert!(
                    broker_bg.resolve(&id, ApprovalDecision::Approve),
                    "收到 ApprovalRequested 后跨线程直接 resolve 不应失败"
                );
            });

            let mt_res = block_on_with_timeout(
                mt_runtime.run_turn(
                    TurnRequest::new(
                        format!("sess_mt_ok_{round}"),
                        "mock-model",
                        vec![user_text("go")],
                    ),
                    CancelSource::new().token(),
                ),
                Duration::from_secs(2),
            )
            .unwrap();
            assert_eq!(mt_res.outcome, RunOutcome::Completed);
            assert_eq!(mt_tool.calls(), 1);
            assert!(mt_broker.pending_requests().is_empty());
        });
    }
}

#[test]
fn non_tool_use_stop_reason_with_tool_blocks_pairs_results_atomically_for_next_turn() {
    // 模拟上游返回闭合 ToolUse 块但 stop_reason 为 MaxTokens（而非 ToolUse）
    let turn1_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_max".into()),
            model: Some("mock-model".into()),
            usage: None,
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "tu_unexecuted".into(),
                name: "echo".into(),
            },
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(r#"{"k":"v"}"#.into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::MaxTokens),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];
    let turn2_stream = text_only_stream("已继续对话", PartialUsage::default(), StopReason::EndTurn);

    let provider = ScriptedProvider::from_event_batches(vec![turn1_stream, turn2_stream]);
    let tool = MockTool::succeeding("echo", "should_not_run", None);
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    let res1 = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_non_tu", "mock-model", vec![user_text("first")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();

    assert_eq!(res1.outcome, RunOutcome::Completed);
    assert_eq!(res1.steps_completed, 1);
    assert_eq!(tool.calls(), 0, "stop_reason != ToolUse 时不得执行工具");
    assert_eq!(res1.messages.len(), 2);
    assert_eq!(res1.messages[0].role, Role::Assistant);
    assert_eq!(res1.messages[1].role, Role::Tool);
    assert!(matches!(
        &res1.messages[1].content[0],
        ContentBlock::ToolResult {
            tool_use_id,
            is_error: true,
            ..
        } if tool_use_id == "tu_unexecuted"
    ));

    // 验证步末原子写入 2 条配对消息，绝不留下孤立 ToolUse
    let batches = storage.append_batches();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[1].len(), 2);
    assert_eq!(batches[1][0].message.role, Role::Assistant);
    assert_eq!(batches[1][1].message.role, Role::Tool);

    // 同一会话发起第二轮，确认历史严格满足 Assistant(ToolUse) 后紧跟 Tool(ToolResult)
    let res2 = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_non_tu", "mock-model", vec![user_text("continue")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(res2.outcome, RunOutcome::Completed);

    let reqs = provider.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[1].messages.iter().map(|m| m.role).collect::<Vec<_>>(),
        vec![Role::User, Role::Assistant, Role::Tool, Role::User]
    );
}

#[test]
fn propagates_before_tool_and_approval_handler_errors() {
    // 1. before_tool 返回 Err -> 保留前序配对并上报失败
    struct FailingBeforeToolHook {
        fail_tool: String,
    }
    impl Hook for FailingBeforeToolHook {
        fn before_tool<'a>(
            &'a self,
            call: &'a BeforeToolCall<'_>,
        ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
            if call.tool_name == self.fail_tool {
                Box::pin(std::future::ready(Err(CoreError::Internal {
                    message: "before_tool boom".into(),
                })))
            } else {
                Box::pin(std::future::ready(Ok(ToolHookDecision::Allow)))
            }
        }
    }

    let bt_storage = RecordingStorage::new();
    let bt_collector = EventCollectorHook::new();
    let bt_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_1", "ok_tool", "{}"), ("tu_2", "bad_hook_tool", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "done_1", None) as Arc<dyn Tool>,
            MockTool::succeeding("bad_hook_tool", "never", None) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&bt_storage) as Arc<dyn Storage>)
        .with_hooks(vec![
            Arc::clone(&bt_collector) as Arc<dyn Hook>,
            Arc::new(FailingBeforeToolHook {
                fail_tool: "bad_hook_tool".into(),
            }) as Arc<dyn Hook>,
        ]);
    let bt_err = block_on_with_timeout(
        bt_runtime.run_turn(
            TurnRequest::new("sess_bt_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(bt_err, CoreError::Internal { .. }));
    assert_eq!(
        event_kind_label(bt_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );
    assert_eq!(bt_storage.all_messages("sess_bt_err").len(), 3);

    // 2. ApprovalHandler 返回非取消 Err -> RunFinished(Failed) 并向上透传
    struct FailingApprovalHandler;
    impl ApprovalHandler for FailingApprovalHandler {
        fn request_approval(
            &self,
            _req: agent_core::ApprovalRequest,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>> {
            Box::pin(std::future::ready(Err(CoreError::Internal {
                message: "approval channel broken".into(),
            })))
        }
    }

    let ap_collector = EventCollectorHook::new();
    let ap_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_ap", "need_ap", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![
            MockTool::succeeding("need_ap", "never", None) as Arc<dyn Tool>
        ])
        .with_hooks(vec![
            Arc::clone(&ap_collector) as Arc<dyn Hook>,
            PolicyHook::for_all(approval_decision("需要审批", Vec::new())) as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(FailingApprovalHandler) as Arc<dyn ApprovalHandler>);
    let ap_err = block_on_with_timeout(
        ap_runtime.run_turn(
            TurnRequest::new("sess_ap_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(ap_err, CoreError::Internal { .. }));
    assert_eq!(
        event_kind_label(ap_collector.events().last().unwrap()),
        "RunFinished(Failed)"
    );
}

#[test]
fn handles_after_tool_errors_and_storage_cancel_without_ghost_messages() {
    // 1. after_tool 返回 Err 与 Cancelled 均保留已执行工具的真实输出
    struct AfterToolOutcomeHook {
        err: CoreError,
    }
    impl Hook for AfterToolOutcomeHook {
        fn after_tool<'a>(
            &'a self,
            _call: &'a ToolCallContext,
            _output: &'a mut ToolOutput,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            Box::pin(std::future::ready(Err(self.err.clone())))
        }
    }

    let at_err_storage = RecordingStorage::new();
    let at_err_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_at", "ok_tool", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "real_side_effect", None) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&at_err_storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::new(AfterToolOutcomeHook {
            err: CoreError::Internal {
                message: "after_tool crash".into(),
            },
        }) as Arc<dyn Hook>]);
    let at_err = block_on_with_timeout(
        at_err_runtime.run_turn(
            TurnRequest::new("sess_at_err", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(matches!(at_err, CoreError::Internal { .. }));
    let stored_at_err = at_err_storage.all_messages("sess_at_err");
    assert_eq!(stored_at_err.len(), 3);
    assert_eq!(
        stored_at_err[2].message.content[0],
        ContentBlock::ToolResult {
            tool_use_id: "tu_at".into(),
            content: vec![ToolResultContent::Text("real_side_effect".into())],
            is_error: false,
        }
    );

    let at_cancel_storage = RecordingStorage::new();
    let at_cancel_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_at1", "ok_tool", "{}"), ("tu_at2", "ok_tool", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "kept_result", None) as Arc<dyn Tool>
        ])
        .with_storage(Arc::clone(&at_cancel_storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::new(AfterToolOutcomeHook {
            err: CoreError::Cancelled,
        }) as Arc<dyn Hook>]);
    let at_cancel_res = block_on_with_timeout(
        at_cancel_runtime.run_turn(
            TurnRequest::new("sess_at_cancel", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(at_cancel_res.outcome, RunOutcome::Cancelled);
    let stored_at_cancel = at_cancel_storage.all_messages("sess_at_cancel");
    assert_eq!(stored_at_cancel.len(), 3);
    assert_eq!(
        stored_at_cancel[2].message.content[0],
        ContentBlock::ToolResult {
            tool_use_id: "tu_at1".into(),
            content: vec![ToolResultContent::Text("kept_result".into())],
            is_error: false,
        }
    );
    assert!(matches!(
        &stored_at_cancel[2].message.content[1],
        ContentBlock::ToolResult { tool_use_id, is_error: true, .. } if tool_use_id == "tu_at2"
    ));
    // after_tool 期间取消：工具已执行完，Trace 记 Cancelled 并保留真实出参与执行耗时口径；
    // 未开始的 tu_at2 只补消息配对，不进 Trace。
    let at_cancel_traces = at_cancel_storage.traces();
    assert_eq!(at_cancel_traces.len(), 1);
    assert_eq!(at_cancel_traces[0].tool_calls.len(), 1);
    let at_cancel_tool = &at_cancel_traces[0].tool_calls[0];
    assert_eq!(at_cancel_tool.tool_use_id, "tu_at1");
    assert_eq!(at_cancel_tool.status, TraceToolStatus::Cancelled);
    assert_eq!(
        at_cancel_tool.output,
        ToolOutput {
            content: vec![ToolResultContent::Text("kept_result".into())],
            is_error: false,
            display_text: None,
        }
    );

    // 2. 工具取消步末落盘时 Storage 返回 Err(Cancelled)：不得将未落盘消息混入 RunResult.messages
    let cancel_storage = RecordingStorage::new();
    // call 0 是本轮用户输入写入，call 1 是步末配对落盘
    *cancel_storage
        .cancel_append_on_call
        .lock()
        .expect("cancel_append lock") = Some(1);
    let cancel_runtime =
        AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_sc", "hang_tool", "{}")],
            PartialUsage::default(),
        )]))
        .with_tools(vec![MockTool::hanging("hang_tool", None) as Arc<dyn Tool>])
        .with_storage(Arc::clone(&cancel_storage) as Arc<dyn Storage>);

    let sc_source = CancelSource::new();
    let sc_wake = CountingWake::new();
    let sc_waker = Waker::from(Arc::clone(&sc_wake));
    let mut sc_cx = TaskContext::from_waker(&sc_waker);
    let mut sc_fut = cancel_runtime.run_turn(
        TurnRequest::new("sess_storage_cancel", "mock-model", vec![user_text("x")]),
        sc_source.token(),
    );
    assert!(matches!(sc_fut.as_mut().poll(&mut sc_cx), Poll::Pending));
    sc_source.cancel();
    let sc_res = match sc_fut.as_mut().poll(&mut sc_cx) {
        Poll::Ready(res) => res.unwrap(),
        Poll::Pending => panic!("取消后必须就绪"),
    };
    assert_eq!(sc_res.outcome, RunOutcome::Cancelled);
    assert!(
        sc_res.messages.is_empty(),
        "Storage 取消落盘时不得将未写入消息返回在 RunResult.messages 中"
    );
    assert_eq!(cancel_storage.all_messages("sess_storage_cancel").len(), 1);
}

// --- T-019 Trace 落盘、计时与多轮关联（ADR-0011 第 1–2、4 节） ---

fn run_sync(
    runtime: &AgentRuntime,
    request: TurnRequest,
) -> Result<agent_core::RunResult, CoreError> {
    block_on_with_timeout(
        runtime.run_turn(request, CancelSource::new().token()),
        Duration::from_secs(5),
    )
}

fn provider_error(message: &str) -> CoreError {
    CoreError::Provider {
        code: None,
        message: message.to_owned(),
        retryable: true,
        status_code: None,
    }
}

fn with_run_id(mut request: TurnRequest, run_id: &str) -> TurnRequest {
    request.run_id = Some(run_id.to_owned());
    request
}

fn text_step(text: &str) -> ProviderStep {
    ProviderStep::Stream(
        text_only_stream(text, PartialUsage::default(), StopReason::EndTurn)
            .into_iter()
            .map(StreamAction::Emit)
            .collect(),
    )
}

struct NotifyOnApprovalRequested(Arc<(Mutex<bool>, Condvar)>);

impl Hook for NotifyOnApprovalRequested {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if matches!(event, AgentEvent::ApprovalRequested { .. }) {
            let (lock, cv) = &*self.0;
            *lock.lock().expect("notify lock") = true;
            cv.notify_all();
        }
        Box::pin(std::future::ready(()))
    }
}

#[test]
fn writes_completed_traces_with_run_scoped_ids_turn_seq_and_enriched_step_events() {
    let step0 = tool_use_stream(
        &[
            ("tu_a", "slow_tool", r#"{"path":"a.txt"}"#),
            ("tu_b", "ghost_tool", "{}"),
        ],
        PartialUsage {
            input_tokens: Some(40),
            output_tokens: Some(8),
            ..PartialUsage::default()
        },
    );
    let step1 = text_only_stream(
        "完成",
        PartialUsage {
            input_tokens: Some(60),
            output_tokens: Some(5),
            ..PartialUsage::default()
        },
        StopReason::EndTurn,
    );
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::sleeping("slow_tool", Duration::from_millis(25), "ok") as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let result = run_sync(
        &runtime,
        with_run_id(
            TurnRequest::new("sess_trace", "mock-model", vec![user_text("读文件")]),
            "run-A",
        ),
    )
    .unwrap();
    assert_eq!(result.outcome, RunOutcome::Completed);

    let traces = storage.traces();
    assert_eq!(traces.len(), 2, "每个正常完成的步各写 1 条 Trace");
    assert_eq!(storage.trace_calls(), 2);
    assert_eq!(traces[0].id, "run-A:step:0");
    assert_eq!(traces[1].id, "run-A:step:1");
    for trace in &traces {
        assert_eq!(trace.run_id, "run-A");
        assert_eq!(trace.session_id, "sess_trace");
        assert_eq!(trace.turn_seq, 0, "本轮首条 User 消息 seq 为 0");
        assert_eq!(trace.status, TraceStepStatus::Completed);
        assert_eq!(trace.error, None);
        assert_eq!(trace.model.as_deref(), Some("mock-model"));
    }
    assert_eq!(traces[0].stop_reason, Some(StopReason::ToolUse));
    assert_eq!(traces[0].usage.input_tokens, 40);
    assert_eq!(traces[1].stop_reason, Some(StopReason::EndTurn));
    assert!(traces[1].tool_calls.is_empty());

    let tools = &traces[0].tool_calls;
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].tool_use_id, "tu_a");
    assert_eq!(tools[0].arguments, json!({"path": "a.txt"}));
    assert!(!tools[0].output.is_error);
    assert!(tools[0].duration_ms >= 25, "执行耗时须覆盖 Tool::execute");
    assert_eq!(tools[1].tool_use_id, "tu_b");
    assert!(tools[1].output.is_error, "未注册工具记为错误输出");
    assert_eq!(tools[1].duration_ms, 0, "未注册工具不执行，耗时记 0");
    assert!(traces[0].duration_ms >= tools[0].duration_ms);

    let events = collector.events();
    let step_finished: Vec<&AgentEvent> = events
        .iter()
        .filter(|ev| matches!(ev, AgentEvent::StepFinished { .. }))
        .collect();
    assert_eq!(step_finished.len(), 2);
    match step_finished[0] {
        AgentEvent::StepFinished {
            step_index,
            duration_ms,
            usage,
            stop_reason,
            model,
            ..
        } => {
            assert_eq!(*step_index, 0);
            assert_eq!(*duration_ms, traces[0].duration_ms);
            assert_eq!(usage.input_tokens, 40);
            assert_eq!(stop_reason, &Some(StopReason::ToolUse));
            assert_eq!(model.as_deref(), Some("mock-model"));
        }
        other => panic!("预期 StepFinished，实际 {other:?}"),
    }
    let tool_finished: Vec<(String, u64)> = events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::ToolCallFinished {
                tool_use_id,
                duration_ms,
                ..
            } => Some((tool_use_id.clone(), *duration_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(tool_finished.len(), 2);
    assert_eq!(tool_finished[0].0, "tu_a");
    assert_eq!(tool_finished[0].1, tools[0].duration_ms);
    assert_eq!(tool_finished[1], ("tu_b".to_owned(), 0));
}

#[test]
fn derives_turn_seq_from_latest_user_and_generates_unique_run_ids_for_empty_input_retries() {
    let provider = ScriptedProvider::from_steps(vec![
        text_step("一"),
        ProviderStep::Error(provider_error("overloaded")),
        ProviderStep::Error(provider_error("overloaded again")),
        text_step("二"),
    ]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    // 第 1 轮：User(seq 0) + Assistant(seq 1)
    run_sync(
        &runtime,
        TurnRequest::new("sess_seq", "mock-model", vec![user_text("first")]),
    )
    .unwrap();
    // 空入参重试两次且 Step 0 均失败：不得主键冲突，turn_seq 回溯到历史末条 User（seq 0）
    let err1 = run_sync(
        &runtime,
        TurnRequest::new("sess_seq", "mock-model", Vec::new()),
    );
    let err2 = run_sync(
        &runtime,
        TurnRequest::new("sess_seq", "mock-model", Vec::new()),
    );
    assert!(err1.is_err() && err2.is_err());
    // 第 3 轮：多条 User 入参，turn_seq 取本轮写入的末条 User seq
    run_sync(
        &runtime,
        TurnRequest::new(
            "sess_seq",
            "mock-model",
            vec![user_text("second-a"), user_text("second-b")],
        ),
    )
    .unwrap();

    let traces = storage.traces();
    assert_eq!(traces.len(), 4, "两次失败重试也各写 1 条 Failed Trace");
    let ids: std::collections::HashSet<&str> = traces.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), 4, "TraceEntry.id 全部唯一");
    for trace in &traces {
        assert_eq!(trace.id, format!("{}:step:0", trace.run_id));
        assert!(trace.run_id.starts_with("sess_seq:run:"));
    }
    assert_eq!(traces[0].turn_seq, 0);
    assert_eq!(traces[0].status, TraceStepStatus::Completed);
    for failed in &traces[1..3] {
        assert_eq!(failed.turn_seq, 0, "空入参取历史末条 User 的 seq");
        assert_eq!(failed.status, TraceStepStatus::Failed);
        assert!(failed.error.as_deref().unwrap().contains("overloaded"));
        assert!(failed.tool_calls.is_empty());
    }
    assert_ne!(traces[1].run_id, traces[2].run_id);
    // 历史：User0, Assistant1, User2(second-a), User3(second-b), Assistant4
    assert_eq!(traces[3].turn_seq, 3);

    // 无任何 User 历史的空入参会话 turn_seq 取 0
    let lonely_provider = ScriptedProvider::from_steps(vec![text_step("无用户")]);
    let lonely_storage = RecordingStorage::new();
    let lonely = AgentRuntime::new(lonely_provider)
        .with_storage(Arc::clone(&lonely_storage) as Arc<dyn Storage>);
    run_sync(
        &lonely,
        TurnRequest::new("sess_lonely", "mock-model", Vec::new()),
    )
    .unwrap();
    assert_eq!(lonely_storage.traces()[0].turn_seq, 0);
}

/// 在指定步正常完成（StepFinished 发出）后立即触发取消，命中下一步开头的步间取消检查点。
struct CancelAfterStep {
    source: CancelSource,
    step_index: u32,
}

impl Hook for CancelAfterStep {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if matches!(event, AgentEvent::StepFinished { step_index, .. } if *step_index == self.step_index)
        {
            self.source.cancel();
        }
        Box::pin(std::future::ready(()))
    }
}

#[test]
fn step_boundary_cancel_records_turn_outcome_without_synthetic_boundary_trace() {
    let step0 = tool_use_stream(
        &[("tu_1", "tool_1", "{}")],
        PartialUsage {
            input_tokens: Some(7),
            ..PartialUsage::default()
        },
    );
    let provider = ScriptedProvider::from_event_batches(vec![step0]);
    let storage = RecordingStorage::new();
    let source = CancelSource::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::succeeding("tool_1", "done", None) as Arc<dyn Tool>
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::new(CancelAfterStep {
            source: source.clone(),
            step_index: 0,
        }) as Arc<dyn Hook>]);

    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            with_run_id(
                TurnRequest::new("sess_boundary", "mock-model", vec![user_text("go")]),
                "run-boundary",
            ),
            source.token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(5),
    )
    .expect("步间取消返回 Ok(RunResult)");
    assert_eq!(result.outcome, RunOutcome::Cancelled);

    // 不再写入 model == None 的伪步骤哨兵 Trace，只保留真实的第 0 步 Completed 轨迹。
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].id, "run-boundary:step:0");
    assert_eq!(traces[0].status, TraceStepStatus::Completed);
    assert!(traces.iter().all(|trace| trace.model.is_some()));

    let finished_at = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished {
                outcome: RunOutcome::Cancelled,
                finished_at_ms,
                ..
            } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("步间取消必须发出 RunFinished(Cancelled)");
    assert_eq!(finished_at, traces[0].created_at_ms);

    // 显式回合终态记录承载权威 Cancelled 与同源时间戳。
    let outcomes = storage.turn_outcomes("sess_boundary");
    assert_eq!(
        outcomes,
        vec![TurnOutcomeRecord {
            session_id: "sess_boundary".into(),
            turn_seq: 0,
            run_id: "run-boundary".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: finished_at,
        }]
    );
}

#[test]
fn default_run_ids_do_not_collide_with_traces_written_by_a_previous_process() {
    let provider = ScriptedProvider::from_steps(vec![text_step("一"), text_step("重试")]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    run_sync(
        &runtime,
        TurnRequest::new("sess_restart", "mock-model", vec![user_text("first")]),
    )
    .unwrap();
    let template = storage.traces()[0].clone();
    assert!(
        template.run_id.starts_with("sess_restart:run:0:"),
        "{}",
        template.run_id
    );

    // 模拟上一个进程：其进程内计数同样从 0 起步，已为同一会话同一 turn_seq 写过大量 Trace。
    // 若缺省 run_id 只由进程内计数构成，本进程重试必然撞上其中某个主键。
    let mut seeded = Vec::new();
    for seq in 0..10_000u64 {
        for run_id in [
            format!("sess_restart:run:0:{seq}"),
            format!("sess_restart:run:0:previous-process-{seq}"),
        ] {
            let mut entry = template.clone();
            entry.id = format!("{run_id}:step:0");
            entry.run_id = run_id;
            seeded.push(entry);
        }
    }
    storage
        .traces
        .lock()
        .expect("storage traces lock")
        .extend(seeded);

    let retried = run_sync(
        &runtime,
        TurnRequest::new("sess_restart", "mock-model", Vec::new()),
    )
    .expect("跨进程重试不得因 Trace 主键冲突失败");
    assert_eq!(retried.outcome, RunOutcome::Completed);
    let latest = storage.traces().pop().expect("重试必须写入 Trace");
    assert_eq!(latest.status, TraceStepStatus::Completed);
    assert_eq!(latest.turn_seq, 0);
    assert_ne!(latest.run_id, template.run_id);
}

fn cancel_mid_tools(storage: &Arc<RecordingStorage>) -> Vec<AgentEvent> {
    let step0 = tool_use_stream(
        &[
            ("tu_1", "tool_1", "{}"),
            ("tu_2", "tool_hang", "{}"),
            ("tu_3", "tool_1", "{}"),
        ],
        PartialUsage {
            input_tokens: Some(9),
            ..PartialUsage::default()
        },
    );
    let provider = ScriptedProvider::from_event_batches(vec![step0]);
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::succeeding("tool_1", "done", None) as Arc<dyn Tool>,
            MockTool::hanging("tool_hang", None) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);
    let source = CancelSource::new();
    let waker = Waker::from(CountingWake::new());
    let mut cx = TaskContext::from_waker(&waker);
    let mut fut = runtime.run_turn(
        with_run_id(
            TurnRequest::new("sess_tc", "mock-model", vec![user_text("go")]),
            "run-cancel",
        ),
        source.token(),
    );
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    source.cancel();
    let Poll::Ready(result) = fut.as_mut().poll(&mut cx) else {
        panic!("取消后必须立即收敛");
    };
    assert_eq!(
        result.expect("取消路径返回 Ok(RunResult)").outcome,
        RunOutcome::Cancelled
    );
    collector.events()
}

#[test]
fn tool_stage_cancel_writes_cancelled_trace_or_skips_it_when_message_append_is_cancelled() {
    let storage = RecordingStorage::new();
    let events = cancel_mid_tools(&storage);
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::StepFinished { .. })),
        "取消路径不得补发 StepFinished"
    );
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    let trace = &traces[0];
    assert_eq!(trace.id, "run-cancel:step:0");
    assert_eq!(trace.status, TraceStepStatus::Cancelled);
    assert_eq!(trace.error, None);
    assert_eq!(trace.stop_reason, Some(StopReason::ToolUse));
    assert_eq!(trace.usage.input_tokens, 9);
    // 只记录已开始的工具：tu_1 完成、tu_2 执行中被取消，tu_3 从未开始
    assert_eq!(trace.tool_calls.len(), 2);
    assert!(!trace.tool_calls[0].output.is_error);
    assert_eq!(trace.tool_calls[0].status, TraceToolStatus::Completed);
    assert_eq!(trace.tool_calls[1].tool_use_id, "tu_2");
    assert!(trace.tool_calls[1].output.is_error);
    // Tool::execute 期间取消：工具记 Cancelled，出参为内核取消文案（发给模型的 is_error 仍为 true）。
    assert_eq!(trace.tool_calls[1].status, TraceToolStatus::Cancelled);
    assert_eq!(
        trace.tool_calls[1].output.content,
        vec![ToolResultContent::Text("工具调用因取消而中止".into())]
    );
    // Trace 在步末配对消息之后写入
    assert_eq!(storage.all_messages("sess_tc").len(), 3);

    // append_messages 返回 Cancelled（批次 1 为步末配对）时跳过 append_traces，防孤儿 Trace
    let skipped = RecordingStorage::new();
    *skipped
        .cancel_append_on_call
        .lock()
        .expect("cancel_append lock") = Some(1);
    cancel_mid_tools(&skipped);
    assert_eq!(skipped.trace_calls(), 0);
    assert!(skipped.traces().is_empty());
}

#[test]
fn model_stage_cancel_writes_cancelled_trace_without_step_finished() {
    let provider = ScriptedProvider::from_steps(vec![ProviderStep::Stream(vec![
        StreamAction::Emit(Ok(ModelStreamEvent::MessageStart {
            response_id: None,
            model: Some("mock-model".into()),
            usage: None,
        })),
        StreamAction::HangForever,
    ])]);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);
    let source = CancelSource::new();
    let waker = Waker::from(CountingWake::new());
    let mut cx = TaskContext::from_waker(&waker);
    let mut fut = runtime.run_turn(
        with_run_id(
            TurnRequest::new("sess_mc", "mock-model", vec![user_text("go")]),
            "run-mc",
        ),
        source.token(),
    );
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
    source.cancel();
    let Poll::Ready(result) = fut.as_mut().poll(&mut cx) else {
        panic!("取消后必须立即收敛");
    };
    assert_eq!(result.unwrap().outcome, RunOutcome::Cancelled);
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].id, "run-mc:step:0");
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    assert_eq!(traces[0].error, None);
    assert_eq!(traces[0].stop_reason, None);
    assert!(
        !collector
            .events()
            .iter()
            .any(|ev| matches!(ev, AgentEvent::StepFinished { .. }))
    );
}

#[test]
fn failed_steps_write_single_best_effort_partial_trace_and_trace_write_failure_is_not_retried() {
    // 场景 A：第 2 个工具宿主错误 -> Failed Trace 带已完成工具与失败工具，原始错误不被覆盖
    let provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[
            ("tu_ok", "ok_tool", "{}"),
            ("tu_boom", "boom_tool", "{}"),
            ("tu_never", "ok_tool", "{}"),
        ],
        PartialUsage::default(),
    )]);
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "fine", None) as Arc<dyn Tool>,
            MockTool::host_error("boom_tool", "磁盘只读") as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let err = run_sync(
        &runtime,
        with_run_id(
            TurnRequest::new("sess_fail", "mock-model", vec![user_text("x")]),
            "run-fail",
        ),
    )
    .unwrap_err();
    assert!(err.to_string().contains("磁盘只读"));
    let traces = storage.traces();
    assert_eq!(storage.trace_calls(), 1);
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].id, "run-fail:step:0");
    assert_eq!(traces[0].status, TraceStepStatus::Failed);
    assert_eq!(traces[0].error.as_deref(), Some(err.to_string().as_str()));
    assert_eq!(traces[0].tool_calls.len(), 2);
    assert_eq!(traces[0].tool_calls[0].status, TraceToolStatus::Completed);
    assert_eq!(traces[0].tool_calls[1].tool_use_id, "tu_boom");
    assert!(traces[0].tool_calls[1].output.is_error);
    // Failed 步按出参 is_error 记录，宿主报错工具是 Error 而非 Cancelled。
    assert_eq!(traces[0].tool_calls[1].status, TraceToolStatus::Error);

    // 场景 B：模型流中途报错 -> Failed Trace 无 stop_reason、无工具、无 StepFinished
    let stream_err = ScriptedProvider::from_steps(vec![ProviderStep::Stream(vec![
        StreamAction::Emit(Ok(ModelStreamEvent::MessageStart {
            response_id: None,
            model: Some("mock-model".into()),
            usage: None,
        })),
        StreamAction::Emit(Err(provider_error("socket reset"))),
    ])]);
    let storage_b = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime_b = AgentRuntime::new(stream_err)
        .with_storage(Arc::clone(&storage_b) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);
    run_sync(
        &runtime_b,
        TurnRequest::new("sess_stream_err", "mock-model", vec![user_text("x")]),
    )
    .unwrap_err();
    let traces_b = storage_b.traces();
    assert_eq!(traces_b.len(), 1);
    assert_eq!(traces_b[0].status, TraceStepStatus::Failed);
    assert_eq!(traces_b[0].stop_reason, None);
    assert!(
        traces_b[0]
            .error
            .as_deref()
            .unwrap()
            .contains("socket reset")
    );
    assert!(
        !collector
            .events()
            .iter()
            .any(|ev| matches!(ev, AgentEvent::StepFinished { .. }))
    );

    // 场景 C：append_traces 自身失败 -> 直接 Failed，不重入写入、不发 StepFinished
    let provider_c = ScriptedProvider::from_steps(vec![text_step("hi")]);
    let storage_c = RecordingStorage::new();
    storage_c.fail_append_traces.store(true, Ordering::SeqCst);
    let collector_c = EventCollectorHook::new();
    let runtime_c = AgentRuntime::new(provider_c)
        .with_storage(Arc::clone(&storage_c) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector_c) as Arc<dyn Hook>]);
    let err_c = run_sync(
        &runtime_c,
        TurnRequest::new("sess_trace_fail", "mock-model", vec![user_text("x")]),
    )
    .unwrap_err();
    assert!(err_c.to_string().contains("trace disk full"));
    assert_eq!(storage_c.trace_calls(), 1, "Trace 写入失败禁止兜底重试");
    let labels: Vec<String> = collector_c.events().iter().map(event_kind_label).collect();
    assert!(!labels.iter().any(|l| l.starts_with("StepFinished")));
    assert_eq!(
        labels.last().map(String::as_str),
        Some("RunFinished(Failed)")
    );
    // 消息已先于 Trace 落盘
    assert_eq!(storage_c.all_messages("sess_trace_fail").len(), 2);

    // 场景 D：正常步 append_messages 失败 -> 不写 Trace
    let provider_d = ScriptedProvider::from_steps(vec![text_step("hi")]);
    let storage_d = RecordingStorage::new();
    *storage_d
        .fail_append_on_call
        .lock()
        .expect("fail_append lock") = Some(1);
    let runtime_d =
        AgentRuntime::new(provider_d).with_storage(Arc::clone(&storage_d) as Arc<dyn Storage>);
    run_sync(
        &runtime_d,
        TurnRequest::new("sess_msg_fail", "mock-model", vec![user_text("x")]),
    )
    .unwrap_err();
    assert_eq!(storage_d.trace_calls(), 0);
}

#[test]
fn step_duration_excludes_human_approval_wait_while_tool_duration_covers_execute_only() {
    let provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_slow", "slow_tool", "{}")], PartialUsage::default()),
        text_only_stream("ok", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let storage = RecordingStorage::new();
    let broker = ApprovalBroker::new();
    let policy = PolicyHook::for_all(approval_decision("需确认", Vec::new()));
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::sleeping("slow_tool", Duration::from_millis(30), "done") as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![
            policy as Arc<dyn Hook>,
            Arc::new(NotifyOnApprovalRequested(Arc::clone(&signal))) as Arc<dyn Hook>,
        ])
        .with_approval_handler(Arc::new(broker.clone()) as Arc<dyn ApprovalHandler>);

    let approval_wait = Duration::from_millis(400);
    thread::scope(|scope| {
        let signal = Arc::clone(&signal);
        let broker = broker.clone();
        scope.spawn(move || {
            let (lock, cv) = &*signal;
            let mut ready = lock.lock().expect("notify lock");
            while !*ready {
                ready = cv.wait(ready).expect("notify wait");
            }
            drop(ready);
            thread::sleep(approval_wait);
            assert!(broker.resolve("tu_slow", ApprovalDecision::Approve));
        });
        let result = run_sync(
            &runtime,
            TurnRequest::new("sess_wait", "mock-model", vec![user_text("x")]),
        )
        .unwrap();
        assert_eq!(result.outcome, RunOutcome::Completed);
    });

    let traces = storage.traces();
    let tool = &traces[0].tool_calls[0];
    assert_eq!(tool.status, TraceToolStatus::Completed);
    assert!(tool.duration_ms >= 30);
    assert!(
        tool.duration_ms < 300,
        "工具耗时不得包含审批等待：{}ms",
        tool.duration_ms
    );
    assert!(
        traces[0].duration_ms < 300,
        "步耗时须扣除审批等待：{}ms",
        traces[0].duration_ms
    );
    assert!(traces[0].duration_ms >= tool.duration_ms);
}

// --- T-026：工具调用显式 cancelled 状态 ---

/// 对指定工具在 `before_tool` 或 `after_tool` 阶段返回 `err`：`Cancelled` 模拟 Hook 等待期间用户停止，
/// 其余错误模拟 Hook 自身故障使步骤 Failed。
struct CancelAtToolHook {
    tool_name: &'static str,
    in_after_tool: bool,
    err: CoreError,
}

impl Hook for CancelAtToolHook {
    fn before_tool<'a>(
        &'a self,
        call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        if !self.in_after_tool && call.tool_name == self.tool_name {
            return Box::pin(std::future::ready(Err(self.err.clone())));
        }
        Box::pin(std::future::ready(Ok(ToolHookDecision::Allow)))
    }

    fn after_tool<'a>(
        &'a self,
        call: &'a ToolCallContext,
        _output: &'a mut ToolOutput,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if self.in_after_tool && call.tool_name == self.tool_name {
            return Box::pin(std::future::ready(Err(self.err.clone())));
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

/// 立即返回固定审批结论（拒绝或处理器故障），不等待人工。
struct FixedApprovalHandler(Result<ApprovalDecision, CoreError>);

impl ApprovalHandler for FixedApprovalHandler {
    fn request_approval(
        &self,
        _req: agent_core::ApprovalRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>> {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

/// 收到指定工具的 `ToolCallFinished` 后触发取消，使下一个工具在工具间检查点被跳过。
struct CancelOnToolFinished {
    source: CancelSource,
    tool_use_id: &'static str,
}

impl Hook for CancelOnToolFinished {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if matches!(event, AgentEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == self.tool_use_id)
        {
            self.source.cancel();
        }
        Box::pin(std::future::ready(()))
    }
}

fn tool_result_of<'a>(message: &'a Message, id: &str) -> (&'a [ToolResultContent], bool) {
    message
        .content
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } if tool_use_id == id => Some((content.as_slice(), *is_error)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("缺少 {id} 的 ToolResult"))
}

const CANCELLED_TEXT: &str = "工具调用因取消而中止";

/// (场景名, 注册工具, Hook, 审批处理器)：工具间检查点取消前，首个工具以不同方式真实报错。
type BetweenToolsCase = (
    &'static str,
    Vec<Arc<dyn Tool>>,
    Vec<Arc<dyn Hook>>,
    Option<Arc<dyn ApprovalHandler>>,
);

#[test]
fn before_tool_cancel_records_cancelled_status_with_zero_duration_and_keeps_ir_error_flag() {
    let provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[
            ("tu_1", "ok_tool", "{}"),
            ("tu_2", "guarded_tool", "{}"),
            ("tu_3", "ok_tool", "{}"),
        ],
        PartialUsage::default(),
    )]);
    let guarded = MockTool::succeeding("guarded_tool", "never", None);
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::succeeding("ok_tool", "done", None) as Arc<dyn Tool>,
            Arc::clone(&guarded) as Arc<dyn Tool>,
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::new(CancelAtToolHook {
            tool_name: "guarded_tool",
            in_after_tool: false,
            err: CoreError::Cancelled,
        }) as Arc<dyn Hook>]);
    let result = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_bt_cancel", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("before_tool 取消返回 Ok(RunResult)");
    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert_eq!(guarded.calls(), 0);

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    let tools = &traces[0].tool_calls;
    assert_eq!(tools.len(), 2, "未开始的 tu_3 不进 Trace");
    assert_eq!(tools[0].status, TraceToolStatus::Completed);
    assert_eq!(tools[1].tool_use_id, "tu_2");
    assert_eq!(tools[1].status, TraceToolStatus::Cancelled);
    assert_eq!(tools[1].duration_ms, 0);
    assert_eq!(
        tools[1].output.content,
        vec![ToolResultContent::Text(CANCELLED_TEXT.into())]
    );

    // 发给模型的 IR 不变：被取消工具与未开始工具的 ToolResult 均为 is_error: true。
    let stored = storage.all_messages("sess_bt_cancel");
    let tool_message = &stored[2].message;
    assert_eq!(tool_message.role, Role::Tool);
    assert!(!tool_result_of(tool_message, "tu_1").1);
    for id in ["tu_2", "tu_3"] {
        let (content, is_error) = tool_result_of(tool_message, id);
        assert!(is_error, "{id} 的 ToolResult.is_error 必须保持 true");
        assert_eq!(content, &[ToolResultContent::Text(CANCELLED_TEXT.into())]);
    }
}

#[test]
fn after_tool_cancel_with_real_error_output_records_cancelled_and_keeps_original_is_error() {
    let provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[("tu_bad", "bad_tool", "{}"), ("tu_next", "bad_tool", "{}")],
        PartialUsage::default(),
    )]);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![
            MockTool::biz_error("bad_tool", "退出码 2", None) as Arc<dyn Tool>
        ])
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![
            Arc::clone(&collector) as Arc<dyn Hook>,
            Arc::new(CancelAtToolHook {
                tool_name: "bad_tool",
                in_after_tool: true,
                err: CoreError::Cancelled,
            }) as Arc<dyn Hook>,
        ]);
    let result = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_at_err_cancel", "mock-model", vec![user_text("x")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("after_tool 取消返回 Ok(RunResult)");
    assert_eq!(result.outcome, RunOutcome::Cancelled);
    // 事件序不变：after_tool 期间取消不发 ToolCallFinished，实时侧只能按取消收口。
    assert!(
        !collector
            .events()
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ToolCallFinished { .. }))
    );

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    let tools = &traces[0].tool_calls;
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].tool_use_id, "tu_bad");
    assert_eq!(tools[0].status, TraceToolStatus::Cancelled);
    assert_eq!(
        tools[0].output,
        ToolOutput {
            content: vec![ToolResultContent::Text("退出码 2".into())],
            is_error: true,
            display_text: None,
        }
    );

    let stored = storage.all_messages("sess_at_err_cancel");
    let tool_message = &stored[2].message;
    let (bad_content, bad_is_error) = tool_result_of(tool_message, "tu_bad");
    assert!(bad_is_error, "真实出参原样发送，保持工具原始 is_error");
    assert_eq!(bad_content, &[ToolResultContent::Text("退出码 2".into())]);
    let (next_content, next_is_error) = tool_result_of(tool_message, "tu_next");
    assert!(next_is_error);
    assert_eq!(
        next_content,
        &[ToolResultContent::Text(CANCELLED_TEXT.into())]
    );
}

#[test]
fn cancel_between_tools_after_real_error_keeps_error_status_and_skips_unstarted_tool() {
    // 前一工具以多种方式真实报错后，在工具间检查点取消：该工具仍记 Error，下一个工具不入 Trace。
    let require_approval = || {
        vec![
            PolicyHook::for_tool("first_tool", approval_decision("需要审批", Vec::new()))
                as Arc<dyn Hook>,
        ]
    };
    let cases: Vec<BetweenToolsCase> = vec![
        (
            "工具返回 is_error",
            vec![MockTool::biz_error("first_tool", "参数非法", None) as Arc<dyn Tool>],
            Vec::new(),
            None,
        ),
        (
            "Hook 拒绝",
            vec![MockTool::succeeding("first_tool", "never", None) as Arc<dyn Tool>],
            vec![PolicyHook::for_tool(
                "first_tool",
                ToolHookDecision::Deny {
                    reason: "策略拒绝".into(),
                },
            ) as Arc<dyn Hook>],
            None,
        ),
        ("未注册工具", Vec::new(), Vec::new(), None),
        (
            "未配置审批处理器",
            vec![MockTool::succeeding("first_tool", "never", None) as Arc<dyn Tool>],
            require_approval(),
            None,
        ),
        (
            "审批拒绝",
            vec![MockTool::succeeding("first_tool", "never", None) as Arc<dyn Tool>],
            require_approval(),
            Some(Arc::new(FixedApprovalHandler(Ok(ApprovalDecision::Deny {
                reason: Some("审批人拒绝".into()),
            }))) as Arc<dyn ApprovalHandler>),
        ),
    ];

    for (label, mut tools, mut hooks, approval) in cases {
        let second = MockTool::succeeding("second_tool", "never", None);
        tools.push(Arc::clone(&second) as Arc<dyn Tool>);
        let source = CancelSource::new();
        hooks.push(Arc::new(CancelOnToolFinished {
            source: source.clone(),
            tool_use_id: "tu_a",
        }) as Arc<dyn Hook>);
        let storage = RecordingStorage::new();
        let runtime =
            AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
                &[("tu_a", "first_tool", "{}"), ("tu_b", "second_tool", "{}")],
                PartialUsage::default(),
            )]))
            .with_tools(tools)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(hooks);
        let runtime = match approval {
            Some(handler) => runtime.with_approval_handler(handler),
            None => runtime,
        };

        let result = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new("sess_between", "mock-model", vec![user_text("x")]),
                source.token(),
            ),
            Duration::from_secs(2),
        )
        .unwrap_or_else(|err| panic!("{label}: 取消路径应返回 Ok，实际 {err:?}"));
        assert_eq!(result.outcome, RunOutcome::Cancelled, "{label}");
        assert_eq!(second.calls(), 0, "{label}");

        let traces = storage.traces();
        assert_eq!(traces.len(), 1, "{label}");
        assert_eq!(traces[0].status, TraceStepStatus::Cancelled, "{label}");
        let recorded: Vec<(&str, TraceToolStatus, bool)> = traces[0]
            .tool_calls
            .iter()
            .map(|t| (t.tool_use_id.as_str(), t.status, t.output.is_error))
            .collect();
        assert_eq!(
            recorded,
            vec![("tu_a", TraceToolStatus::Error, true)],
            "{label}"
        );

        let stored = storage.all_messages("sess_between");
        let tool_message = &stored[2].message;
        assert!(tool_result_of(tool_message, "tu_a").1, "{label}");
        let (b_content, b_is_error) = tool_result_of(tool_message, "tu_b");
        assert!(b_is_error, "{label}");
        assert_eq!(
            b_content,
            &[ToolResultContent::Text(CANCELLED_TEXT.into())],
            "{label}"
        );
    }
}

#[test]
fn failed_steps_from_hook_or_approval_errors_record_tool_status_by_is_error_never_cancelled() {
    // Hook 或审批处理器自身故障使步骤 Failed：故障工具按出参 is_error 记录，绝不记 Cancelled。
    let internal = |message: &str| CoreError::Internal {
        message: message.into(),
    };
    type FailedCase = (
        &'static str,
        Arc<dyn Tool>,
        Vec<Arc<dyn Hook>>,
        Option<Arc<dyn ApprovalHandler>>,
        TraceToolStatus,
        bool,
    );
    let cases: Vec<FailedCase> = vec![
        (
            "before_tool 报错",
            MockTool::succeeding("t", "never", None) as Arc<dyn Tool>,
            vec![Arc::new(CancelAtToolHook {
                tool_name: "t",
                in_after_tool: false,
                err: internal("before_tool boom"),
            }) as Arc<dyn Hook>],
            None,
            TraceToolStatus::Error,
            true,
        ),
        (
            "审批处理器报错",
            MockTool::succeeding("t", "never", None) as Arc<dyn Tool>,
            vec![PolicyHook::for_all(approval_decision("需要审批", Vec::new())) as Arc<dyn Hook>],
            Some(Arc::new(FixedApprovalHandler(Err(internal(
                "approval channel broken",
            )))) as Arc<dyn ApprovalHandler>),
            TraceToolStatus::Error,
            true,
        ),
        (
            "after_tool 报错且真实出参成功",
            MockTool::succeeding("t", "real_ok", None) as Arc<dyn Tool>,
            vec![Arc::new(CancelAtToolHook {
                tool_name: "t",
                in_after_tool: true,
                err: internal("after_tool crash"),
            }) as Arc<dyn Hook>],
            None,
            TraceToolStatus::Completed,
            false,
        ),
        (
            "after_tool 报错且真实出参报错",
            MockTool::biz_error("t", "退出码 2", None) as Arc<dyn Tool>,
            vec![Arc::new(CancelAtToolHook {
                tool_name: "t",
                in_after_tool: true,
                err: internal("after_tool crash"),
            }) as Arc<dyn Hook>],
            None,
            TraceToolStatus::Error,
            true,
        ),
    ];

    for (label, tool, hooks, approval, expected_status, expected_is_error) in cases {
        let storage = RecordingStorage::new();
        let runtime =
            AgentRuntime::new(ScriptedProvider::from_event_batches(vec![tool_use_stream(
                &[("tu_f", "t", "{}")],
                PartialUsage::default(),
            )]))
            .with_tools(vec![tool])
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(hooks);
        let runtime = match approval {
            Some(handler) => runtime.with_approval_handler(handler),
            None => runtime,
        };
        let err = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new("sess_failed_status", "mock-model", vec![user_text("x")]),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        )
        .expect_err(label);
        assert!(
            matches!(err, CoreError::Internal { .. }),
            "{label}: {err:?}"
        );

        let traces = storage.traces();
        assert_eq!(traces.len(), 1, "{label}");
        assert_eq!(traces[0].status, TraceStepStatus::Failed, "{label}");
        let recorded: Vec<(&str, TraceToolStatus, bool)> = traces[0]
            .tool_calls
            .iter()
            .map(|t| (t.tool_use_id.as_str(), t.status, t.output.is_error))
            .collect();
        assert_eq!(
            recorded,
            vec![("tu_f", expected_status, expected_is_error)],
            "{label}"
        );
    }
}

#[test]
fn approval_broker_composite_key_isolates_concurrent_sessions_sharing_tool_use_id() {
    let broker = Arc::new(ApprovalBroker::new());
    let cancel_s1 = CancelSource::new();
    let cancel_s2 = CancelSource::new();

    let req_s1 = ApprovalRequest {
        session_id: "S1".into(),
        step_index: 0,
        prompt: ApprovalPrompt {
            tool_use_id: "call_1".into(),
            tool_name: "write".into(),
            reason: "S1 写入审批".into(),
            remember_options: Vec::new(),
        },
        arguments: json!({ "path": "a.txt", "content": "one" }),
    };
    let req_s2 = ApprovalRequest {
        session_id: "S2".into(),
        step_index: 0,
        prompt: ApprovalPrompt {
            tool_use_id: "call_1".into(),
            tool_name: "exec".into(),
            reason: "S2 命令审批".into(),
            remember_options: Vec::new(),
        },
        arguments: json!({ "command": "git status" }),
    };

    let fut_s1 = broker.request_approval(req_s1.clone(), cancel_s1.token());
    let fut_s2 = broker.request_approval(req_s2.clone(), cancel_s2.token());

    assert!(broker.is_pending_for("S1", "call_1"));
    assert!(broker.is_pending_for("S2", "call_1"));
    assert!(!broker.is_pending_for("S3", "call_1"));
    assert_eq!(broker.pending_request_for("S1", "call_1"), Some(req_s1));
    assert_eq!(broker.pending_request_for("S2", "call_1"), Some(req_s2));
    assert_eq!(broker.pending_request_for("S3", "call_1"), None);

    // 不存在的会话键返回 false，不误解任何槽位。
    assert!(!broker.resolve_for("S3", "call_1", ApprovalDecision::Approve));
    assert!(broker.is_pending_for("S1", "call_1"));
    assert!(broker.is_pending_for("S2", "call_1"));

    // 仅放行 S2，S1 必须仍处于挂起态。
    assert!(broker.resolve_for("S2", "call_1", ApprovalDecision::Approve));
    assert!(!broker.resolve_for("S2", "call_1", ApprovalDecision::Approve));
    assert!(!broker.is_pending_for("S2", "call_1"));
    assert!(broker.is_pending_for("S1", "call_1"));

    let s2_decision = block_on_with_timeout(fut_s2, Duration::from_secs(1)).expect("S2 应恢复");
    assert_eq!(s2_decision, ApprovalDecision::Approve);

    // 再单独拒绝 S1。
    assert!(broker.resolve_for(
        "S1",
        "call_1",
        ApprovalDecision::Deny {
            reason: Some("S1 已拒绝".into())
        }
    ));
    let s1_decision = block_on_with_timeout(fut_s1, Duration::from_secs(1)).expect("S1 应恢复");
    assert_eq!(
        s1_decision,
        ApprovalDecision::Deny {
            reason: Some("S1 已拒绝".into())
        }
    );
    assert!(!broker.is_pending_for("S1", "call_1"));
}

#[test]
fn unbounded_max_steps_runs_past_old_16_limit_forwards_max_output_tokens_and_cancels_cleanly() {
    // 1. max_steps = None 时连续 20 步 ToolUse + 第 21 步 EndTurn，完整跑完 21 步并返回 Completed，
    //    且 TurnRequest.max_tokens 经 ContextInput.max_output_tokens 透传给 Context 插件。
    let mut batches: Vec<_> = (0..20)
        .map(|i| {
            let id = format!("tu_long_{i}");
            tool_use_stream(
                &[(&id, "loop_tool", "{}")],
                PartialUsage {
                    input_tokens: Some(10),
                    output_tokens: Some(2),
                    ..PartialUsage::default()
                },
            )
        })
        .collect();
    batches.push(text_only_stream(
        "全部 21 步完成",
        PartialUsage {
            input_tokens: Some(10),
            output_tokens: Some(5),
            ..PartialUsage::default()
        },
        StopReason::EndTurn,
    ));

    let context = RecordingContext::new(None, None);
    let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(batches))
        .with_tools(vec![
            MockTool::succeeding("loop_tool", "ok", None) as Arc<dyn Tool>
        ])
        .with_context(Arc::clone(&context) as Arc<dyn ContextPlugin>);

    let mut req = TurnRequest::new("sess_unbounded_ok", "mock-model", vec![user_text("run 21")]);
    assert_eq!(req.max_steps, None);
    req.max_tokens = Some(48_976);

    let res = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(3),
    )
    .expect("21 步不设上限应成功完成");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert_eq!(res.steps_completed, 21);
    let recorded_inputs = context.recorded_inputs();
    assert_eq!(recorded_inputs.len(), 21);
    assert!(
        recorded_inputs
            .iter()
            .all(|item| item.max_output_tokens == Some(48_976)),
        "每步 ContextInput.max_output_tokens 都应等于 TurnRequest.max_tokens"
    );

    // 2. max_steps = None 且持续返回 ToolUse，第 5 步完成后触发取消 -> 以 Cancelled 收口，不触发 MaxStepsExceeded。
    struct CancelAfterStepsHook {
        cancel_after: u32,
        cancel: CancelSource,
    }
    impl Hook for CancelAfterStepsHook {
        fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
            if let AgentEvent::StepFinished { step_index, .. } = event
                && *step_index + 1 >= self.cancel_after
            {
                self.cancel.cancel();
            }
            Box::pin(std::future::ready(()))
        }
    }

    let endless_batches: Vec<_> = (0..25)
        .map(|i| {
            let id = format!("tu_cancel_{i}");
            tool_use_stream(&[(&id, "loop_tool", "{}")], PartialUsage::default())
        })
        .collect();
    let cancel = CancelSource::new();
    let cancel_hook = Arc::new(CancelAfterStepsHook {
        cancel_after: 5,
        cancel: cancel.clone(),
    });
    let collector = EventCollectorHook::new();
    let cancel_runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(endless_batches))
        .with_tools(vec![
            MockTool::succeeding("loop_tool", "again", None) as Arc<dyn Tool>
        ])
        .with_hooks(vec![
            cancel_hook as Arc<dyn Hook>,
            Arc::clone(&collector) as Arc<dyn Hook>,
        ]);

    let cancel_req = TurnRequest::new(
        "sess_unbounded_cancel",
        "mock-model",
        vec![user_text("endless")],
    );
    assert_eq!(cancel_req.max_steps, None);
    let cancelled = block_on_with_timeout(
        cancel_runtime.run_turn(cancel_req, cancel.token()),
        Duration::from_secs(3),
    )
    .expect("取消应返回受控 Cancelled");
    assert_eq!(cancelled.outcome, RunOutcome::Cancelled);
    assert_eq!(cancelled.steps_completed, 5);
    assert_eq!(
        event_kind_label(collector.events().last().unwrap()),
        "RunFinished(Cancelled)"
    );
}

// --- T-033：工具执行期增量输出（ADR-0015 第 1–3 节） ---

/// 增量工具的脚本动作。
enum DeltaStep {
    Emit(ToolOutputChannel, String),
    /// 本次轮询返回 `Pending` 并立即自唤醒，让运行时在两次轮询之间排空队列。
    Yield,
    /// 挂在闸门上，只有闸门打开才被唤醒（期间不自唤醒）。
    WaitGate(Arc<Gate>),
    /// 永远挂起，模拟尚未返回的工具。
    Hang,
}

fn stdout(text: &str) -> DeltaStep {
    DeltaStep::Emit(ToolOutputChannel::Stdout, text.to_owned())
}

fn stderr(text: &str) -> DeltaStep {
    DeltaStep::Emit(ToolOutputChannel::Stderr, text.to_owned())
}

fn text_output(text: &str) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text.to_owned())],
        is_error: false,
        display_text: None,
    }
}

fn tool_error(message: &str) -> CoreError {
    CoreError::Tool {
        tool_name: "stream_tool".into(),
        message: message.to_owned(),
    }
}

#[derive(Default)]
struct GateState {
    open: bool,
    entered: bool,
    wakers: Vec<Waker>,
}

/// 跨线程闸门：等待方挂起时登记 `Waker` 并通知测试线程“已进入”，打开时统一唤醒。
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    entered_cv: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn poll_open(&self, cx: &mut TaskContext<'_>) -> bool {
        let mut state = self.state.lock().expect("gate lock");
        if state.open {
            return true;
        }
        state.entered = true;
        state.wakers.push(cx.waker().clone());
        self.entered_cv.notify_all();
        false
    }

    fn wait_entered(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = self.state.lock().expect("gate lock");
        while !state.entered {
            let now = Instant::now();
            assert!(now < deadline, "等待方未在 5 秒内挂到闸门上");
            state = self
                .entered_cv
                .wait_timeout(state, deadline - now)
                .expect("gate wait")
                .0;
        }
    }

    fn open(&self) {
        let wakers = {
            let mut state = self.state.lock().expect("gate lock");
            state.open = true;
            std::mem::take(&mut state.wakers)
        };
        for waker in wakers {
            waker.wake();
        }
    }
}

struct GateWait(Arc<Gate>);

impl Future for GateWait {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        if self.0.poll_open(cx) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

struct ScriptedDeltas {
    steps: VecDeque<DeltaStep>,
    progress: ToolProgress,
    result: Option<Result<ToolOutput, CoreError>>,
}

impl Future for ScriptedDeltas {
    type Output = Result<ToolOutput, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        while let Some(step) = this.steps.pop_front() {
            match step {
                DeltaStep::Emit(channel, text) => {
                    this.progress.emit(ToolOutputDelta { channel, text });
                }
                DeltaStep::Yield => {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                DeltaStep::WaitGate(gate) => {
                    if !gate.poll_open(cx) {
                        this.steps.push_front(DeltaStep::WaitGate(gate));
                        return Poll::Pending;
                    }
                }
                DeltaStep::Hang => {
                    this.steps.push_front(DeltaStep::Hang);
                    return Poll::Pending;
                }
            }
        }
        Poll::Ready(this.result.take().expect("工具 Future 完成后不应再被轮询"))
    }
}

/// 按脚本 `emit` 增量再返回固定结果的工具；保存收到的 `ToolProgress` 供测试在返回后继续调用。
struct StreamingTool {
    steps: Mutex<Option<Vec<DeltaStep>>>,
    result: Result<ToolOutput, CoreError>,
    saved: Mutex<Option<ToolProgress>>,
}

impl StreamingTool {
    fn new(steps: Vec<DeltaStep>, result: Result<ToolOutput, CoreError>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(Some(steps)),
            result,
            saved: Mutex::new(None),
        })
    }

    fn saved_progress(&self) -> ToolProgress {
        self.saved
            .lock()
            .expect("saved progress lock")
            .clone()
            .expect("工具尚未执行")
    }
}

impl Tool for StreamingTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "stream_tool".into(),
            description: "按脚本输出增量的测试工具".into(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        *self.saved.lock().expect("saved progress lock") = Some(progress.clone());
        let steps = self
            .steps
            .lock()
            .expect("steps lock")
            .take()
            .expect("增量工具只应执行一次");
        Box::pin(ScriptedDeltas {
            steps: steps.into(),
            progress,
            result: Some(self.result.clone()),
        })
    }
}

/// 第 `nth` 个（从 1 计）`ToolOutputDelta` 到达 Hook 时触发取消。
struct CancelOnDelta {
    source: CancelSource,
    nth: usize,
    seen: AtomicUsize,
}

impl CancelOnDelta {
    fn new(source: &CancelSource, nth: usize) -> Arc<Self> {
        Arc::new(Self {
            source: source.clone(),
            nth,
            seen: AtomicUsize::new(0),
        })
    }
}

impl Hook for CancelOnDelta {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if matches!(event, AgentEvent::ToolOutputDelta { .. })
            && self.seen.fetch_add(1, Ordering::SeqCst) + 1 == self.nth
        {
            self.source.cancel();
        }
        Box::pin(std::future::ready(()))
    }
}

/// 首个 `ToolOutputDelta` 到达时把 `on_event` 挂在闸门上，阻止运行时继续排空。
struct HangOnFirstDelta {
    gate: Arc<Gate>,
    fired: AtomicBool,
}

impl Hook for HangOnFirstDelta {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if matches!(event, AgentEvent::ToolOutputDelta { .. })
            && !self.fired.swap(true, Ordering::SeqCst)
        {
            return Box::pin(GateWait(Arc::clone(&self.gate)));
        }
        Box::pin(std::future::ready(()))
    }
}

/// 记录 `after_tool` 收到的输出，并在该阶段通过工具保存的句柄再 `emit` 一次。
struct AfterToolProbe {
    tool: Arc<StreamingTool>,
    outputs: Mutex<Vec<ToolOutput>>,
}

impl Hook for AfterToolProbe {
    fn after_tool<'a>(
        &'a self,
        _call: &'a ToolCallContext,
        output: &'a mut ToolOutput,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.outputs
            .lock()
            .expect("after_tool outputs lock")
            .push(output.clone());
        self.tool.saved_progress().emit(ToolOutputDelta {
            channel: ToolOutputChannel::Stdout,
            text: "late-in-after-tool".into(),
        });
        Box::pin(std::future::ready(Ok(())))
    }
}

fn stream_runtime(tool: &Arc<StreamingTool>, storage: &Arc<RecordingStorage>) -> AgentRuntime {
    let provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_1", "stream_tool", "{}")], PartialUsage::default()),
        text_only_stream("done", PartialUsage::default(), StopReason::EndTurn),
    ]);
    AgentRuntime::new(provider)
        .with_tools(vec![Arc::clone(tool) as Arc<dyn Tool>])
        .with_storage(Arc::clone(storage) as Arc<dyn Storage>)
}

fn run_stream(
    runtime: &AgentRuntime,
    session_id: &str,
    cancel: CancelToken,
) -> (Result<agent_core::RunResult, CoreError>, Vec<AgentEvent>) {
    let mut events = Vec::new();
    let result = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new(session_id, "mock-model", vec![user_text("x")]),
            cancel,
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(5),
    );
    (result, events)
}

fn deltas_of(events: &[AgentEvent]) -> Vec<(ToolOutputChannel, String)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::ToolOutputDelta { channel, text, .. } => Some((*channel, text.clone())),
            _ => None,
        })
        .collect()
}

/// 从 `ToolCallStarted(0,tu_1)` 开始到本次运行结束的事件标签，去掉无关的模型流事件。
fn tool_phase_labels(events: &[AgentEvent]) -> Vec<String> {
    let labels: Vec<String> = events.iter().map(event_kind_label).collect();
    let start = labels
        .iter()
        .position(|label| label == "ToolCallStarted(0,tu_1)")
        .expect("缺少 ToolCallStarted");
    labels[start..]
        .iter()
        .filter(|label| !label.starts_with("ModelStream") && !label.starts_with("ModelCompleted"))
        .cloned()
        .collect()
}

fn has_tool_finished(events: &[AgentEvent]) -> bool {
    events
        .iter()
        .any(|ev| matches!(ev, AgentEvent::ToolCallFinished { .. }))
}

#[test]
fn tool_output_deltas_are_ordered_between_started_and_finished() {
    let tool = StreamingTool::new(
        vec![stdout("a"), stderr("b"), stdout("c")],
        Ok(text_output("X")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage);
    let (result, events) = run_stream(&runtime, "sess_delta_order", CancelSource::new().token());
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let labels = tool_phase_labels(&events);
    assert_eq!(
        labels[..5],
        [
            "ToolCallStarted(0,tu_1)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "ToolOutputDelta(0,tu_1,Stderr,b)",
            "ToolOutputDelta(0,tu_1,Stdout,c)",
            "ToolCallFinished(0,tu_1)",
        ]
    );
    assert_eq!(labels[5], "StepFinished(0)");
    let finished_output = events.iter().find_map(|ev| match ev {
        AgentEvent::ToolCallFinished { output, .. } => Some(output.clone()),
        _ => None,
    });
    assert_eq!(finished_output, Some(text_output("X")));
    let delta = events
        .iter()
        .find(|ev| matches!(ev, AgentEvent::ToolOutputDelta { .. }))
        .expect("应有增量");
    assert_eq!(
        serde_json::to_value(delta).expect("序列化增量事件"),
        json!({
            "type": "tool_output_delta",
            "session_id": "sess_delta_order",
            "step_index": 0,
            "tool_use_id": "tu_1",
            "channel": "stdout",
            "text": "a",
        })
    );
}

#[test]
fn tool_output_deltas_wait_for_approval() {
    let tool = StreamingTool::new(vec![stdout("a"), stderr("b")], Ok(text_output("X")));
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage)
        .with_hooks(vec![
            PolicyHook::for_all(approval_decision("需确认", Vec::new())) as Arc<dyn Hook>,
        ])
        .with_approval_handler(
            Arc::new(FixedApprovalHandler(Ok(ApprovalDecision::Approve)))
                as Arc<dyn ApprovalHandler>,
        );
    let (result, events) = run_stream(&runtime, "sess_delta_approval", CancelSource::new().token());
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let labels = tool_phase_labels(&events);
    assert_eq!(
        labels[..6],
        [
            "ToolCallStarted(0,tu_1)",
            "ApprovalRequested(0,tu_1)",
            "ApprovalResolved(0,tu_1,true)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "ToolOutputDelta(0,tu_1,Stderr,b)",
            "ToolCallFinished(0,tu_1)",
        ]
    );
}

#[test]
fn adjacent_same_channel_deltas_are_merged() {
    let steps: Vec<DeltaStep> = (0..1000u32)
        .map(|i| stdout(&(i % 10).to_string()))
        .collect();
    let expected: String = (0..1000u32).map(|i| (i % 10).to_string()).collect();
    let tool = StreamingTool::new(steps, Ok(text_output("X")));
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage);
    let (result, events) = run_stream(&runtime, "sess_delta_merge", CancelSource::new().token());
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let deltas = deltas_of(&events);
    assert!(
        deltas.len() < 1000,
        "同一轮询内的相邻同通道增量必须合并，实际 {} 条",
        deltas.len()
    );
    assert!(
        deltas
            .iter()
            .all(|(channel, _)| *channel == ToolOutputChannel::Stdout)
    );
    let joined: String = deltas.into_iter().map(|(_, text)| text).collect();
    assert_eq!(joined.len(), 1000);
    assert_eq!(joined, expected);
}

#[test]
fn queued_delta_bytes_are_capped_at_256_kib() {
    const CHUNK: usize = 1024;
    const CAP: usize = 256 * 1024;
    let tool_gate = Gate::new();
    let hook_gate = Gate::new();
    let tool = StreamingTool::new(
        vec![stdout("a"), DeltaStep::WaitGate(Arc::clone(&tool_gate))],
        Ok(text_output("X-final")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage).with_hooks(vec![Arc::new(HangOnFirstDelta {
        gate: Arc::clone(&hook_gate),
        fired: AtomicBool::new(false),
    }) as Arc<dyn Hook>]);

    let (result, events) = thread::scope(|scope| {
        scope.spawn(|| {
            // Hook 挂起期间运行时不排空队列：300 KiB 全部进入同一次排队。
            hook_gate.wait_entered();
            let progress = tool.saved_progress();
            for _ in 0..300 {
                progress.emit(ToolOutputDelta {
                    channel: ToolOutputChannel::Stdout,
                    text: "y".repeat(CHUNK),
                });
            }
            tool_gate.open();
            hook_gate.open();
        });
        run_stream(&runtime, "sess_delta_cap", CancelSource::new().token())
    });
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let deltas = deltas_of(&events);
    assert_eq!(deltas[0].1, "a");
    let flooded: usize = deltas[1..].iter().map(|(_, text)| text.len()).sum();
    assert!(
        flooded <= CAP + CHUNK,
        "排队增量超过 256 KiB 后必须丢弃，实际发出 {flooded} 字节"
    );
    assert!(
        flooded >= CAP,
        "上限内的增量不得丢弃，实际发出 {flooded} 字节"
    );
    let finished_output = events.iter().find_map(|ev| match ev {
        AgentEvent::ToolCallFinished { output, .. } => Some(output.clone()),
        _ => None,
    });
    assert_eq!(finished_output, Some(text_output("X-final")));
    assert_eq!(
        storage.traces()[0].tool_calls[0].output,
        text_output("X-final")
    );
}

#[test]
fn oversized_single_delta_is_truncated_on_utf8_boundary_and_latches_cap() {
    const CAP: usize = 256 * 1024;
    let tool_gate = Gate::new();
    let hook_gate = Gate::new();
    let tool = StreamingTool::new(
        vec![stdout("a"), DeltaStep::WaitGate(Arc::clone(&tool_gate))],
        Ok(text_output("X-final")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage).with_hooks(vec![Arc::new(HangOnFirstDelta {
        gate: Arc::clone(&hook_gate),
        fired: AtomicBool::new(false),
    }) as Arc<dyn Hook>]);

    let (result, events) = thread::scope(|scope| {
        scope.spawn(|| {
            hook_gate.wait_entered();
            let progress = tool.saved_progress();
            // 单条 300 KiB 多字节 UTF-8 增量（3 字节/字），切在 256 KiB 时正好落在字符内部，
            // 且后续小增量不得在触顶后乱序插入。
            let giant = "中".repeat(100_000);
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: giant,
            });
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: "TAIL_MUST_DROP".into(),
            });
            tool_gate.open();
            hook_gate.open();
        });
        run_stream(&runtime, "sess_giant_delta", CancelSource::new().token())
    });
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let deltas = deltas_of(&events);
    assert_eq!(deltas[0].1, "a");
    let flooded: String = deltas[1..].iter().map(|(_, text)| text.as_str()).collect();
    assert!(
        flooded.len() <= CAP,
        "单条超大增量亦不得突破 256 KiB：{}",
        flooded.len()
    );
    assert!(
        flooded.len() >= CAP - 3,
        "应按 UTF-8 字符边界保留尽量多的前缀：{}",
        flooded.len()
    );
    assert!(
        flooded.chars().all(|ch| ch == '中'),
        "截断后不得残留尾随小增量"
    );
}

#[test]
fn emit_after_execute_returns_is_noop() {
    let hook_gate = Gate::new();
    let tool = StreamingTool::new(vec![stdout("a")], Ok(text_output("X")));
    let probe = Arc::new(AfterToolProbe {
        tool: Arc::clone(&tool),
        outputs: Mutex::new(Vec::new()),
    });
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage).with_hooks(vec![
        Arc::new(HangOnFirstDelta {
            gate: Arc::clone(&hook_gate),
            fired: AtomicBool::new(false),
        }) as Arc<dyn Hook>,
        Arc::clone(&probe) as Arc<dyn Hook>,
    ]);

    let (result, events) = thread::scope(|scope| {
        scope.spawn(|| {
            // 工具已返回 Ok(X) 且正处于排空首条增量阶段（ToolDrive 尚未 drop）：
            // 此时通过保存的句柄 emit 必须被 queue.close() / self.closed 拦截为空操作。
            hook_gate.wait_entered();
            tool.saved_progress().emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stderr,
                text: "late-during-drain".into(),
            });
            hook_gate.open();
        });
        run_stream(&runtime, "sess_delta_late", CancelSource::new().token())
    });
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);
    assert!(
        has_tool_finished(&events),
        "排空期拦截后应正常发出 ToolCallFinished"
    );

    // 运行结束后再用保存的句柄 emit：不发事件、不 panic。
    tool.saved_progress().emit(ToolOutputDelta {
        channel: ToolOutputChannel::Stderr,
        text: "late-after-run".into(),
    });
    assert_eq!(
        deltas_of(&events),
        vec![(ToolOutputChannel::Stdout, "a".to_owned())],
        "排空阶段、after_tool 阶段与运行结束后的 emit 都必须是空操作"
    );
    assert_eq!(probe.outputs.lock().expect("outputs lock").len(), 1);
}

#[test]
fn hooks_observe_tool_output_deltas() {
    let tool = StreamingTool::new(vec![stdout("a"), stderr("b")], Ok(text_output("X")));
    let collector = EventCollectorHook::new();
    let storage = RecordingStorage::new();
    let runtime =
        stream_runtime(&tool, &storage).with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);
    let (result, events) = run_stream(&runtime, "sess_delta_hook", CancelSource::new().token());
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);

    let hook_deltas = deltas_of(&collector.events());
    assert_eq!(
        hook_deltas,
        vec![
            (ToolOutputChannel::Stdout, "a".to_owned()),
            (ToolOutputChannel::Stderr, "b".to_owned()),
        ]
    );
    assert_eq!(hook_deltas, deltas_of(&events));
}

#[test]
fn cancel_stops_deltas_and_records_cancelled_trace() {
    let source = CancelSource::new();
    let tool = StreamingTool::new(
        vec![stdout("a"), DeltaStep::Yield, stderr("b"), DeltaStep::Hang],
        Ok(text_output("never")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage)
        .with_hooks(vec![CancelOnDelta::new(&source, 2) as Arc<dyn Hook>]);
    let (result, events) = run_stream(&runtime, "sess_delta_cancel", source.token());
    assert_eq!(result.expect("取消返回 Ok").outcome, RunOutcome::Cancelled);

    // 取消之后工具 Future 已被丢弃，保存的句柄再 emit 也不会产生事件。
    tool.saved_progress().emit(ToolOutputDelta {
        channel: ToolOutputChannel::Stdout,
        text: "after-cancel".into(),
    });
    assert_eq!(
        tool_phase_labels(&events),
        [
            "ToolCallStarted(0,tu_1)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "ToolOutputDelta(0,tu_1,Stderr,b)",
            "RunFinished(Cancelled)",
        ]
    );
    let traces = storage.traces();
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    let record = &traces[0].tool_calls[0];
    assert_eq!(record.status, TraceToolStatus::Cancelled);
    assert_eq!(
        record.output.content,
        vec![ToolResultContent::Text(CANCELLED_TEXT.into())]
    );
}

#[test]
fn cancel_during_post_return_drain_keeps_real_output() {
    let source = CancelSource::new();
    let hook_gate = Gate::new();
    let tool = StreamingTool::new(
        vec![stdout("a"), stderr("b"), stdout("c")],
        Ok(text_output("X-real")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage).with_hooks(vec![Arc::new(HangOnFirstDelta {
        gate: Arc::clone(&hook_gate),
        fired: AtomicBool::new(false),
    }) as Arc<dyn Hook>]);

    let (result, events) = thread::scope(|scope| {
        scope.spawn(|| {
            // 工具已返回、首个增量的 on_event 挂起时取消，再放行 Hook。
            hook_gate.wait_entered();
            source.cancel();
            hook_gate.open();
        });
        run_stream(&runtime, "sess_delta_drain_cancel", source.token())
    });
    assert_eq!(result.expect("取消返回 Ok").outcome, RunOutcome::Cancelled);

    assert_eq!(
        tool_phase_labels(&events),
        [
            "ToolCallStarted(0,tu_1)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "RunFinished(Cancelled)",
        ]
    );
    let record = &storage.traces()[0].tool_calls[0];
    assert_eq!(record.status, TraceToolStatus::Cancelled);
    assert_eq!(record.output, text_output("X-real"));
    let stored = storage.all_messages("sess_delta_drain_cancel");
    let (content, is_error) = tool_result_of(&stored[2].message, "tu_1");
    assert_eq!(content, &[ToolResultContent::Text("X-real".into())]);
    assert!(!is_error);
}

#[test]
fn cancel_mid_batch_stops_remaining_deltas() {
    let source = CancelSource::new();
    // 三条不同通道交替的增量在同一轮询内入队，作为一批取出。
    let tool = StreamingTool::new(
        vec![stdout("a"), stderr("b"), stdout("c"), DeltaStep::Hang],
        Ok(text_output("never")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage)
        .with_hooks(vec![CancelOnDelta::new(&source, 1) as Arc<dyn Hook>]);
    let (result, events) = run_stream(&runtime, "sess_delta_batch_cancel", source.token());
    assert_eq!(result.expect("取消返回 Ok").outcome, RunOutcome::Cancelled);

    assert_eq!(
        deltas_of(&events),
        vec![(ToolOutputChannel::Stdout, "a".to_owned())]
    );
    assert!(!has_tool_finished(&events));
    let record = &storage.traces()[0].tool_calls[0];
    assert_eq!(record.status, TraceToolStatus::Cancelled);
    assert_eq!(
        record.output.content,
        vec![ToolResultContent::Text(CANCELLED_TEXT.into())]
    );
}

#[test]
fn cancel_during_drain_after_tool_error_records_error_output() {
    let source = CancelSource::new();
    let err = tool_error("磁盘不可写");
    let tool = StreamingTool::new(vec![stdout("a"), stderr("b")], Err(err.clone()));
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage)
        .with_hooks(vec![CancelOnDelta::new(&source, 1) as Arc<dyn Hook>]);
    let (result, events) = run_stream(&runtime, "sess_delta_err_cancel", source.token());
    assert_eq!(result.expect("取消返回 Ok").outcome, RunOutcome::Cancelled);

    assert_eq!(
        tool_phase_labels(&events),
        [
            "ToolCallStarted(0,tu_1)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "RunFinished(Cancelled)",
        ]
    );
    let record = &storage.traces()[0].tool_calls[0];
    assert_eq!(record.status, TraceToolStatus::Cancelled);
    assert_eq!(
        record.output,
        ToolOutput {
            content: vec![ToolResultContent::Text(err.to_string())],
            is_error: true,
            display_text: None,
        }
    );
}

#[test]
fn deltas_emitted_from_another_thread_wake_runtime() {
    let tool_gate = Gate::new();
    let tool = StreamingTool::new(
        vec![DeltaStep::WaitGate(Arc::clone(&tool_gate))],
        Ok(text_output("X")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage);
    let (tx, rx) = std::sync::mpsc::channel::<AgentEvent>();

    let result = thread::scope(|scope| {
        let runner = scope.spawn(|| {
            block_on_with_timeout(
                runtime.run_turn_with_sink(
                    TurnRequest::new("sess_delta_wake", "mock-model", vec![user_text("x")]),
                    CancelSource::new().token(),
                    move |ev| {
                        let _ = tx.send(ev.clone());
                    },
                ),
                Duration::from_secs(10),
            )
        });

        // 工具 Future 挂在闸门上且不自唤醒；只有跨线程 emit 的唤醒能让运行时发出增量。
        tool_gate.wait_entered();
        tool.saved_progress().emit(ToolOutputDelta {
            channel: ToolOutputChannel::Stderr,
            text: "from-thread".into(),
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let observed = loop {
            let now = Instant::now();
            assert!(now < deadline, "放行工具前未观察到跨线程增量（丢失唤醒）");
            match rx.recv_timeout(deadline - now) {
                Ok(AgentEvent::ToolOutputDelta { channel, text, .. }) => break (channel, text),
                Ok(_) => {}
                Err(err) => panic!("等待增量事件失败: {err}"),
            }
        };
        assert_eq!(
            observed,
            (ToolOutputChannel::Stderr, "from-thread".to_owned())
        );
        tool_gate.open();
        runner.join().expect("运行线程不应 panic")
    });
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);
}

#[test]
fn failed_tool_flushes_queued_deltas_before_run_finished() {
    let tool = StreamingTool::new(
        vec![stdout("a"), stderr("b")],
        Err(tool_error("进程启动失败")),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage);
    let (result, events) = run_stream(&runtime, "sess_delta_failed", CancelSource::new().token());
    assert!(matches!(result, Err(CoreError::Tool { .. })));

    assert_eq!(
        tool_phase_labels(&events),
        [
            "ToolCallStarted(0,tu_1)",
            "ToolOutputDelta(0,tu_1,Stdout,a)",
            "ToolOutputDelta(0,tu_1,Stderr,b)",
            "RunFinished(Failed)",
        ]
    );
}

#[test]
fn deltas_are_not_persisted_in_trace_or_messages() {
    let tool = StreamingTool::new(
        vec![stdout("DELTA-ONLY-stdout"), stderr("DELTA-ONLY-stderr")],
        Ok(text_output("final-output")),
    );
    let probe = Arc::new(AfterToolProbe {
        tool: Arc::clone(&tool),
        outputs: Mutex::new(Vec::new()),
    });
    let storage = RecordingStorage::new();
    let runtime =
        stream_runtime(&tool, &storage).with_hooks(vec![Arc::clone(&probe) as Arc<dyn Hook>]);
    let (result, events) = run_stream(&runtime, "sess_delta_persist", CancelSource::new().token());
    assert_eq!(result.expect("运行应成功").outcome, RunOutcome::Completed);
    assert_eq!(deltas_of(&events).len(), 2);

    let traces = block_on_with_timeout(
        storage.load_traces("sess_delta_persist"),
        Duration::from_secs(2),
    )
    .expect("读取 Trace");
    assert_eq!(traces[0].tool_calls[0].output, text_output("final-output"));
    let messages = block_on_with_timeout(
        storage.load_messages("sess_delta_persist"),
        Duration::from_secs(2),
    )
    .expect("读取消息");
    let (content, _) = tool_result_of(&messages[2].message, "tu_1");
    assert_eq!(content, &[ToolResultContent::Text("final-output".into())]);
    let persisted = format!(
        "{}{}",
        serde_json::to_string(&traces).expect("序列化 Trace"),
        serde_json::to_string(&messages).expect("序列化消息")
    );
    assert!(
        !persisted.contains("DELTA-ONLY"),
        "增量文本不得落盘：{persisted}"
    );
    assert_eq!(
        *probe.outputs.lock().expect("outputs lock"),
        vec![text_output("final-output")],
        "after_tool 只收到最终输出"
    );
}

// --- T-037：单步模型名同步、TTFT 与纯模型耗时不变量 ---

struct SleepingContext {
    delay: Duration,
    fail: Option<CoreError>,
}

impl ContextPlugin for SleepingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let delay = self.delay;
        let fail = self.fail.clone();
        Box::pin(async move {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            if let Some(err) = fail {
                return Err(err);
            }
            Ok(PreparedContext {
                system: input.system,
                messages: input.history.into_iter().map(|m| m.message).collect(),
                telemetry: agent_core::ContextTelemetry::default(),
            })
        })
    }
}

struct RewriteModelHook {
    target_model: Option<String>,
    delay: Duration,
    require_approval: bool,
    fail_before_model: Option<CoreError>,
    cancel_on_tool_start: Option<CancelSource>,
}

impl Hook for RewriteModelHook {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let delay = self.delay;
        let target = self.target_model.clone();
        let fail = self.fail_before_model.clone();
        Box::pin(async move {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            if let Some(err) = fail {
                return Err(err);
            }
            if let Some(model) = target {
                request.model = model;
            }
            Ok(())
        })
    }

    fn before_tool<'a>(
        &'a self,
        _call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        let decision = if self.require_approval {
            approval_decision("需要人工确认", Vec::new())
        } else {
            ToolHookDecision::Allow
        };
        Box::pin(std::future::ready(Ok(decision)))
    }

    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if let (Some(cancel), AgentEvent::ToolCallStarted { .. }) =
            (&self.cancel_on_tool_start, event)
        {
            cancel.cancel();
        }
        Box::pin(std::future::ready(()))
    }
}

type TimedStreamItem = (Duration, Result<ModelStreamEvent, CoreError>);

struct TimedStream {
    items: VecDeque<TimedStreamItem>,
}

impl Stream for TimedStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        match self.items.pop_front() {
            Some((delay, item)) => {
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                Poll::Ready(Some(item))
            }
            None => Poll::Ready(None),
        }
    }
}

struct TimedProvider {
    batches: Mutex<VecDeque<Vec<TimedStreamItem>>>,
}

impl ModelProvider for TimedProvider {
    fn id(&self) -> &str {
        "timed-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        _request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(async move {
            let items = self
                .batches
                .lock()
                .expect("timed batches lock")
                .pop_front()
                .expect("缺少定时流脚本");
            let stream: ModelStream = Box::pin(TimedStream {
                items: items.into(),
            });
            Ok(stream)
        })
    }
}

struct SleepingApproval {
    delay: Duration,
}

impl ApprovalHandler for SleepingApproval {
    fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>> {
        let delay = self.delay;
        Box::pin(async move {
            thread::sleep(delay);
            Ok(ApprovalDecision::Approve)
        })
    }
}

#[test]
fn before_model_rewrite_propagates_when_upstream_omits_or_blanks_model() {
    for upstream_model in [None, Some("   ".to_owned())] {
        let stream = vec![
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("msg_none_model".into()),
                model: upstream_model.clone(),
                usage: Some(PartialUsage {
                    input_tokens: Some(30),
                    output_tokens: Some(10),
                    ..PartialUsage::default()
                }),
            }),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("完成".into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }),
            Ok(ModelStreamEvent::MessageStop),
        ];
        let provider = ScriptedProvider::from_event_batches(vec![stream]);
        let storage = RecordingStorage::new();
        let hook = Arc::new(RewriteModelHook {
            target_model: Some("gpt-4o-mini".into()),
            delay: Duration::ZERO,
            require_approval: false,
            fail_before_model: None,
            cancel_on_tool_start: None,
        });
        let runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![hook]);

        let mut events = Vec::new();
        let req = TurnRequest::new("sess_rewrite", "router-auto", vec![user_text("hi")]);
        let res = block_on_with_timeout(
            runtime
                .run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
            Duration::from_secs(2),
        )
        .expect("改模运行应成功");
        assert_eq!(res.outcome, RunOutcome::Completed);

        let started_model = events.iter().find_map(|ev| match ev {
            AgentEvent::StepStarted { model, .. } => Some(model.clone()),
            _ => None,
        });
        assert_eq!(started_model, Some(Some("router-auto".into())));

        let completed = events.iter().find_map(|ev| match ev {
            AgentEvent::ModelCompleted {
                response,
                model,
                first_token_ms,
                model_duration_ms,
                ..
            } => Some((
                response.model.clone(),
                model.clone(),
                *first_token_ms,
                *model_duration_ms,
            )),
            _ => None,
        });
        let (raw_resp_model, effective_model, ttft, model_dur) =
            completed.expect("应发出 ModelCompleted");
        assert_eq!(
            raw_resp_model, upstream_model,
            "保留上游原始 response.model"
        );
        assert_eq!(effective_model.as_deref(), Some("gpt-4o-mini"));
        assert!(ttft.is_some());
        assert!(ttft.unwrap() <= model_dur);

        let finished = events.iter().find_map(|ev| match ev {
            AgentEvent::StepFinished {
                model,
                first_token_ms,
                model_duration_ms,
                duration_ms,
                ..
            } => Some((
                model.clone(),
                *first_token_ms,
                *model_duration_ms,
                *duration_ms,
            )),
            _ => None,
        });
        let (fin_model, fin_ttft, fin_model_dur, fin_dur) = finished.expect("应发出 StepFinished");
        assert_eq!(fin_model.as_deref(), Some("gpt-4o-mini"));
        assert_eq!(fin_ttft, ttft);
        assert_eq!(fin_model_dur, Some(model_dur));
        assert!(model_dur <= fin_dur);

        let traces = storage.traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].model.as_deref(), Some("gpt-4o-mini"));
        assert_eq!(traces[0].first_token_ms, ttft);
        assert_eq!(traces[0].model_duration_ms, Some(model_dur));
    }
}

#[test]
fn before_model_rewrite_persists_effective_model_on_tool_stage_cancel() {
    // 工具期取消场景：无 StepFinished，但 ModelCompleted.model 与落盘 TraceEntry.model 均为改模后的 gpt-4o-mini。
    let cancel_source = CancelSource::new();
    let tool_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_tool_none_model".into()),
            model: None,
            usage: Some(PartialUsage {
                input_tokens: Some(40),
                output_tokens: Some(15),
                ..PartialUsage::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: "tu_1".into(),
                name: "hang_tool".into(),
            },
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];
    let provider = ScriptedProvider::from_event_batches(vec![tool_stream]);
    let storage = RecordingStorage::new();
    let hook = Arc::new(RewriteModelHook {
        target_model: Some("gpt-4o-mini".into()),
        delay: Duration::ZERO,
        require_approval: false,
        fail_before_model: None,
        cancel_on_tool_start: Some(cancel_source.clone()),
    });
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![MockTool::hanging("hang_tool", None)])
        .with_hooks(vec![hook]);

    let mut events = Vec::new();
    let req = TurnRequest::new("sess_rewrite_cancel", "router-auto", vec![user_text("run")]);
    let res = block_on_with_timeout(
        runtime.run_turn_with_sink(req, cancel_source.token(), |e| events.push(e.clone())),
        Duration::from_secs(2),
    )
    .expect("取消路径应返回 Ok(Cancelled)");
    assert_eq!(res.outcome, RunOutcome::Cancelled);
    let completed_model = events.iter().find_map(|ev| match ev {
        AgentEvent::ModelCompleted { model, .. } => Some(model.clone()),
        _ => None,
    });
    assert_eq!(completed_model, Some(Some("gpt-4o-mini".into())));
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
    assert_eq!(traces[0].model.as_deref(), Some("gpt-4o-mini"));
    assert!(traces[0].first_token_ms.is_some());
    assert!(traces[0].model_duration_ms.is_some());
}

#[test]
fn message_start_snapshot_model_survives_mid_stream_failure_and_completion() {
    // 正常完成：上游快照模型覆盖 request.model 与 before_model。
    let ok_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_snap".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(12),
                output_tokens: Some(8),
                ..PartialUsage::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("你好".into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];
    let provider = ScriptedProvider::from_event_batches(vec![ok_stream]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let mut events = Vec::new();
    let req = TurnRequest::new("sess_snap_ok", "claude-sonnet-4-5", vec![user_text("hi")]);
    let res = block_on_with_timeout(
        runtime.run_turn_with_sink(req, CancelSource::new().token(), |e| events.push(e.clone())),
        Duration::from_secs(2),
    )
    .expect("应成功");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert!(events.iter().any(|ev| matches!(
        ev,
        AgentEvent::ModelCompleted {
            model: Some(m),
            ..
        } if m == "claude-sonnet-4-5-20250929"
    )));
    assert_eq!(
        storage.traces()[0].model.as_deref(),
        Some("claude-sonnet-4-5-20250929")
    );

    // 流中途断流：MessageStart 之后立即返回上游错误，落盘 Trace 仍保留快照模型与冻结的 model_duration_ms。
    let broken_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_snap_err".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: None,
        }),
        Err(CoreError::Provider {
            code: Some("stream_disconnected".into()),
            message: "流中断".into(),
            retryable: true,
            status_code: None,
        }),
    ];
    let provider = ScriptedProvider::from_event_batches(vec![broken_stream]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let req = TurnRequest::new("sess_snap_err", "claude-sonnet-4-5", vec![user_text("hi")]);
    let res = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(2),
    );
    assert!(matches!(res, Err(CoreError::Provider { .. })));
    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].status, TraceStepStatus::Failed);
    assert_eq!(
        traces[0].model.as_deref(),
        Some("claude-sonnet-4-5-20250929")
    );
    assert_eq!(traces[0].first_token_ms, None);
    assert!(traces[0].model_duration_ms.is_some());
    assert!(traces[0].model_duration_ms.unwrap() <= traces[0].duration_ms);
}

#[test]
fn step_timing_isolates_ttft_and_model_duration_from_context_hooks_tools_and_approval() {
    let batch_step0 = vec![
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("msg_timed".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: Some(PartialUsage {
                    input_tokens: Some(100),
                    output_tokens: Some(40),
                    ..PartialUsage::default()
                }),
            }),
        ),
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
        ),
        // 空增量不触发 TTFT。
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text(String::new()),
            }),
        ),
        // 首个非空文本增量触发 TTFT（模型阶段累计约 80ms）。
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("检查中".into()),
            }),
        ),
        (
            Duration::from_millis(45),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
        ),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::BlockStart {
                index: 1,
                kind: StreamBlockKind::ToolUse {
                    id: "tu_slow".into(),
                    name: "slow_tool".into(),
                },
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::BlockStop { index: 1 })),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::ToolUse),
                usage: None,
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::MessageStop)),
    ];
    let batch_step1 = vec![
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("msg_done".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: Some(PartialUsage {
                    input_tokens: Some(120),
                    output_tokens: Some(20),
                    ..PartialUsage::default()
                }),
            }),
        ),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
        ),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("完成".into()),
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::BlockStop { index: 0 })),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::MessageStop)),
    ];

    let provider = Arc::new(TimedProvider {
        batches: Mutex::new(VecDeque::from([batch_step0, batch_step1])),
    });
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_context(Arc::new(SleepingContext {
            delay: Duration::from_millis(70),
            fail: None,
        }))
        .with_hooks(vec![Arc::new(RewriteModelHook {
            target_model: None,
            delay: Duration::from_millis(70),
            require_approval: true,
            fail_before_model: None,
            cancel_on_tool_start: None,
        })])
        .with_approval_handler(Arc::new(SleepingApproval {
            delay: Duration::from_millis(160),
        }))
        .with_tools(vec![MockTool::sleeping(
            "slow_tool",
            Duration::from_millis(80),
            "ok",
        )]);

    let req = TurnRequest::new("sess_timed", "claude-sonnet-4-5", vec![user_text("run")]);
    let res = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(5),
    )
    .expect("定时测试应成功");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let traces = storage.traces();
    assert_eq!(traces.len(), 2);
    let step0 = &traces[0];
    let ttft = step0.first_token_ms.expect("应记录首字耗时");
    let model_dur = step0.model_duration_ms.expect("应记录模型耗时");
    // context(70) + before_model(70) = 140ms 不计入 TTFT；TTFT 涵盖 4 个 20ms 间隔 ≈ 80ms。
    assert!(
        ttft >= 60,
        "TTFT 须覆盖空 BlockStart 与空增量之后的真实首字延迟，实际 {ttft}ms"
    );
    assert!(
        model_dur >= ttft + 30,
        "模型耗时须大于 TTFT 并包含后续生成时间，实际 model={model_dur}ms ttft={ttft}ms"
    );
    // 整步耗时含 context(70) + before_model(70) + model + tool(80)，因此显著大于 model_dur。
    assert!(
        step0.duration_ms >= model_dur + 180,
        "整步耗时应含 context/hook/tool 而模型耗时不含工具与前置阶段，实际 step={}ms model={model_dur}ms",
        step0.duration_ms
    );
    assert!(ttft <= model_dur && model_dur <= step0.duration_ms);
}

#[test]
fn empty_output_and_pre_model_failures_leave_timing_fields_none_as_specified() {
    // 1. 空输出响应：first_token_ms 为 None，model_duration_ms 为 Some。
    let empty_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_empty".into()),
            model: Some("claude-sonnet-4-5".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(10),
                output_tokens: Some(0),
                ..PartialUsage::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(String::new()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];
    let provider = ScriptedProvider::from_event_batches(vec![empty_stream]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let res = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_empty", "claude-sonnet-4-5", vec![user_text("hi")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("空输出应完成");
    assert_eq!(res.outcome, RunOutcome::Completed);
    let traces = storage.traces();
    assert_eq!(traces[0].first_token_ms, None);
    assert!(traces[0].model_duration_ms.is_some());

    // 2. RedactedThinking 块开启直接触发 TTFT。
    let redacted_stream = vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("msg_redacted".into()),
            model: Some("claude-sonnet-4-5".into()),
            usage: None,
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "enc".into(),
                    item_id: None,
                },
            },
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ];
    let provider = ScriptedProvider::from_event_batches(vec![redacted_stream]);
    let storage = RecordingStorage::new();
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let _ = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("sess_redacted", "claude-sonnet-4-5", vec![user_text("hi")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("RedactedThinking 应完成");
    assert!(storage.traces()[0].first_token_ms.is_some());
    assert!(storage.traces()[0].model_duration_ms.is_some());

    // 3. context.prepare 失败与 before_model 失败：未进入模型阶段，两字段均为 None。
    let storage_ctx = RecordingStorage::new();
    let runtime_ctx = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
        .with_storage(Arc::clone(&storage_ctx) as Arc<dyn Storage>)
        .with_context(Arc::new(SleepingContext {
            delay: Duration::ZERO,
            fail: Some(CoreError::Context {
                message: "上下文构建失败".into(),
            }),
        }));
    let err = block_on_with_timeout(
        runtime_ctx.run_turn(
            TurnRequest::new("sess_ctx_err", "claude-sonnet-4-5", vec![user_text("hi")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    );
    assert!(matches!(err, Err(CoreError::Context { .. })));
    assert_eq!(storage_ctx.traces()[0].first_token_ms, None);
    assert_eq!(storage_ctx.traces()[0].model_duration_ms, None);

    let storage_hook = RecordingStorage::new();
    let runtime_hook = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
        .with_storage(Arc::clone(&storage_hook) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::new(RewriteModelHook {
            target_model: None,
            delay: Duration::ZERO,
            require_approval: false,
            fail_before_model: Some(CoreError::Internal {
                message: "before_model 失败".into(),
            }),
            cancel_on_tool_start: None,
        })]);
    let err = block_on_with_timeout(
        runtime_hook.run_turn(
            TurnRequest::new("sess_hook_err", "claude-sonnet-4-5", vec![user_text("hi")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    );
    assert!(matches!(err, Err(CoreError::Internal { .. })));
    assert_eq!(storage_hook.traces()[0].first_token_ms, None);
    assert_eq!(storage_hook.traces()[0].model_duration_ms, None);
}

struct HangingStreamProvider;

impl ModelProvider for HangingStreamProvider {
    fn id(&self) -> &str {
        "hanging-stream-provider"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        _request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        struct PendingStream;
        impl Future for PendingStream {
            type Output = Result<ModelStream, CoreError>;
            fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
                Poll::Pending
            }
        }
        Box::pin(PendingStream)
    }
}

struct CancellingContext {
    cancel: CancelSource,
}

impl ContextPlugin for CancellingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        self.cancel.cancel();
        Box::pin(async move {
            struct PendingPrep;
            impl Future for PendingPrep {
                type Output = Result<PreparedContext, CoreError>;
                fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
                    Poll::Pending
                }
            }
            let _ = input;
            PendingPrep.await
        })
    }
}

struct CancellingBeforeModelHook {
    cancel: CancelSource,
    cancel_on_step_finished: bool,
}

impl Hook for CancellingBeforeModelHook {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        _request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if self.cancel_on_step_finished {
            return Box::pin(std::future::ready(Ok(())));
        }
        self.cancel.cancel();
        Box::pin(async {
            struct PendingHook;
            impl Future for PendingHook {
                type Output = Result<(), CoreError>;
                fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
                    Poll::Pending
                }
            }
            PendingHook.await
        })
    }

    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        if self.cancel_on_step_finished && matches!(event, AgentEvent::StepFinished { .. }) {
            self.cancel.cancel();
        }
        Box::pin(std::future::ready(()))
    }
}

struct CancelOnEventHook {
    cancel: CancelSource,
    trigger_on_text_delta: bool,
}

impl Hook for CancelOnEventHook {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        match event {
            AgentEvent::StepStarted { .. } if !self.trigger_on_text_delta => {
                // 等待进入 provider.stream 后在另一线程取消由测试主线程控制；本钩子留作消息流触发。
            }
            AgentEvent::ModelStream {
                event: ModelStreamEvent::MessageStart { .. },
                ..
            } if !self.trigger_on_text_delta => {
                self.cancel.cancel();
            }
            AgentEvent::ModelStream {
                event:
                    ModelStreamEvent::BlockDelta {
                        delta: StreamBlockDelta::Text(t),
                        ..
                    },
                ..
            } if self.trigger_on_text_delta && !t.is_empty() => {
                self.cancel.cancel();
            }
            _ => {}
        }
        Box::pin(std::future::ready(()))
    }
}

#[test]
fn model_stage_cancel_freezes_model_duration_and_preserves_ttft_invariant() {
    // 1a. provider.stream 挂起被取消：model_duration_ms 冻结为 Some，first_token_ms 为 None。
    {
        let cancel = CancelSource::new();
        let cancel_bg = cancel.clone();
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(Arc::new(HangingStreamProvider))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            cancel_bg.cancel();
        });
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_cancel_stream_open",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("取消返回 Ok(Cancelled)");
        handle.join().expect("取消线程退出");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let traces = storage.traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
        assert_eq!(traces[0].first_token_ms, None);
        assert!(traces[0].model_duration_ms.is_some());
        assert!(traces[0].model_duration_ms.unwrap() <= traces[0].duration_ms);
    }

    // 1b. 流消费首字前（MessageStart 后）取消：model_duration_ms 冻结为 Some，first_token_ms 为 None。
    {
        let cancel = CancelSource::new();
        let provider = ScriptedProvider::from_steps(vec![ProviderStep::Stream(vec![
            StreamAction::Emit(Ok(ModelStreamEvent::MessageStart {
                response_id: Some("m_pre_ttft".into()),
                model: Some("claude-sonnet-4-5-20250929".into()),
                usage: None,
            })),
            StreamAction::HangForever,
        ])]);
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![Arc::new(CancelOnEventHook {
                cancel: cancel.clone(),
                trigger_on_text_delta: false,
            })]);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_cancel_pre_ttft",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("取消返回 Ok(Cancelled)");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let traces = storage.traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
        assert_eq!(
            traces[0].model.as_deref(),
            Some("claude-sonnet-4-5-20250929")
        );
        assert_eq!(traces[0].first_token_ms, None);
        assert!(traces[0].model_duration_ms.is_some());
        assert!(traces[0].model_duration_ms.unwrap() <= traces[0].duration_ms);
    }

    // 1c. 流消费首字后取消：first_token_ms 与 model_duration_ms 均为 Some 且满足单调不变量。
    {
        let cancel = CancelSource::new();
        let provider = ScriptedProvider::from_steps(vec![ProviderStep::Stream(vec![
            StreamAction::Emit(Ok(ModelStreamEvent::MessageStart {
                response_id: Some("m_post_ttft".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: None,
            })),
            StreamAction::Emit(Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            })),
            StreamAction::Emit(Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("部".into()),
            })),
            StreamAction::HangForever,
        ])]);
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![Arc::new(CancelOnEventHook {
                cancel: cancel.clone(),
                trigger_on_text_delta: true,
            })]);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_cancel_post_ttft",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("取消返回 Ok(Cancelled)");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let traces = storage.traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].status, TraceStepStatus::Cancelled);
        let ttft = traces[0]
            .first_token_ms
            .expect("首字后取消应保留 first_token_ms");
        let md = traces[0]
            .model_duration_ms
            .expect("应冻结 model_duration_ms");
        assert!(ttft <= md && md <= traces[0].duration_ms);
    }
}

#[test]
fn model_stage_errors_freeze_model_duration_and_keep_ttft_boundary() {
    // 2a. provider.stream 报错：model_duration_ms 冻结为 Some，first_token_ms 为 None。
    {
        let provider =
            ScriptedProvider::from_steps(vec![ProviderStep::Error(CoreError::Provider {
                code: Some("http_502".into()),
                message: "网关错误".into(),
                retryable: true,
                status_code: Some(502),
            })]);
        let storage = RecordingStorage::new();
        let runtime =
            AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_stream_open_err",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        );
        assert!(matches!(res, Err(CoreError::Provider { .. })));
        let traces = storage.traces();
        assert_eq!(traces[0].status, TraceStepStatus::Failed);
        assert_eq!(traces[0].first_token_ms, None);
        assert!(traces[0].model_duration_ms.is_some());
    }

    // 2b. acc.push 协议违规报错（未开启块直接 BlockDelta）：model_duration_ms 冻结为 Some，first_token_ms 为 None。
    {
        let provider =
            ScriptedProvider::from_event_batches(vec![vec![Ok(ModelStreamEvent::BlockDelta {
                index: 9,
                delta: StreamBlockDelta::Text("非法未开块增量".into()),
            })]]);
        let storage = RecordingStorage::new();
        let runtime =
            AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_acc_push_err",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        );
        assert!(matches!(res, Err(CoreError::Provider { .. })));
        let traces = storage.traces();
        assert_eq!(traces[0].status, TraceStepStatus::Failed);
        assert_eq!(
            traces[0].first_token_ms, None,
            "未通过 acc.push 的畸形帧不得触发 TTFT"
        );
        assert!(traces[0].model_duration_ms.is_some());
    }

    // 2c. acc.finish() 缺少 MessageStop 报错：保留已记录的 first_token_ms 并冻结 model_duration_ms。
    {
        let provider = ScriptedProvider::from_event_batches(vec![vec![
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("m_no_stop".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: None,
            }),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("半截".into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
        ]]);
        let storage = RecordingStorage::new();
        let runtime =
            AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_acc_finish_err",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        );
        assert!(matches!(res, Err(CoreError::Provider { .. })));
        let traces = storage.traces();
        assert_eq!(traces[0].status, TraceStepStatus::Failed);
        let ttft = traces[0].first_token_ms.expect("应保留首字耗时");
        let md = traces[0].model_duration_ms.expect("应冻结模型耗时");
        assert!(ttft <= md && md <= traces[0].duration_ms);
    }
}

#[test]
fn pre_model_and_boundary_cancel_keep_model_timings_none() {
    // 3a. 步间取消：不再写入伪边界 Trace，只保留第 0 步完整 Trace，终态落盘至 turn_outcomes。
    {
        let cancel = CancelSource::new();
        let provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
            &[("tu_1", "echo_tool", "{}")],
            PartialUsage::default(),
        )]);
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_tools(vec![MockTool::succeeding("echo_tool", "ok", None)])
            .with_hooks(vec![Arc::new(CancellingBeforeModelHook {
                cancel: cancel.clone(),
                cancel_on_step_finished: true,
            })]);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_boundary_cancel",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("步间取消返回 Ok(Cancelled)");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let traces = storage.traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].status, TraceStepStatus::Completed);
        assert!(traces[0].model.is_some());
        let outcomes = storage.turn_outcomes("sess_boundary_cancel");
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].outcome, RunOutcome::Cancelled);
        assert_eq!(outcomes[0].finished_at_ms, traces[0].created_at_ms);
    }

    // 3b. context.prepare 取消：first_token_ms 与 model_duration_ms 均为 None。
    {
        let cancel = CancelSource::new();
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_context(Arc::new(CancellingContext {
                cancel: cancel.clone(),
            }));
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_ctx_cancel",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("context 取消返回 Ok(Cancelled)");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        assert_eq!(storage.traces()[0].status, TraceStepStatus::Cancelled);
        assert_eq!(storage.traces()[0].first_token_ms, None);
        assert_eq!(storage.traces()[0].model_duration_ms, None);
    }

    // 3c. before_model 取消：first_token_ms 与 model_duration_ms 均为 None。
    {
        let cancel = CancelSource::new();
        let storage = RecordingStorage::new();
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![]))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![Arc::new(CancellingBeforeModelHook {
                cancel: cancel.clone(),
                cancel_on_step_finished: false,
            })]);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new(
                    "sess_hook_cancel",
                    "claude-sonnet-4-5",
                    vec![user_text("hi")],
                ),
                cancel.token(),
            ),
            Duration::from_secs(2),
        )
        .expect("before_model 取消返回 Ok(Cancelled)");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        assert_eq!(storage.traces()[0].status, TraceStepStatus::Cancelled);
        assert_eq!(storage.traces()[0].first_token_ms, None);
        assert_eq!(storage.traces()[0].model_duration_ms, None);
    }
}

#[test]
fn thinking_ttft_ignores_empty_thinking_and_opaque() {
    // 延迟到达的 BlockStart(Thinking) + 空 Thinking 增量 + ThinkingOpaque 不触发 TTFT。
    let opaque_only_batch = vec![
        (
            Duration::from_millis(15),
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("msg_think_empty".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: None,
            }),
        ),
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            }),
        ),
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking(String::new()),
            }),
        ),
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "sig_only".into(),
                    item_id: None,
                }),
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::BlockStop { index: 0 })),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::MessageStop)),
    ];
    let provider1 = Arc::new(TimedProvider {
        batches: Mutex::new(VecDeque::from([opaque_only_batch])),
    });
    let storage1 = RecordingStorage::new();
    let runtime1 =
        AgentRuntime::new(provider1).with_storage(Arc::clone(&storage1) as Arc<dyn Storage>);
    let res1 = block_on_with_timeout(
        runtime1.run_turn(
            TurnRequest::new(
                "sess_think_empty",
                "claude-sonnet-4-5",
                vec![user_text("hi")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("空思考+签名应完成");
    assert_eq!(res1.outcome, RunOutcome::Completed);
    assert_eq!(
        storage1.traces()[0].first_token_ms,
        None,
        "空 BlockStart(Thinking)、空增量与 ThinkingOpaque 均不得触发 TTFT"
    );
    assert!(storage1.traces()[0].model_duration_ms.is_some());
}

#[test]
fn thinking_ttft_triggers_on_first_non_empty_thinking_delta() {
    // 延迟到达的 BlockStart(Thinking) + 空增量后，首个非空 BlockDelta::Thinking 才停表记录 TTFT。
    let non_empty_thinking_batch = vec![
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::MessageStart {
                response_id: Some("msg_think_ok".into()),
                model: Some("claude-sonnet-4-5".into()),
                usage: Some(PartialUsage {
                    input_tokens: Some(20),
                    output_tokens: Some(15),
                    ..PartialUsage::default()
                }),
            }),
        ),
        (
            Duration::from_millis(20),
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            }),
        ),
        (
            Duration::from_millis(25),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking(String::new()),
            }),
        ),
        (
            Duration::from_millis(25),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking("开始推理".into()),
            }),
        ),
        (
            Duration::from_millis(45),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "sig_after_thinking".into(),
                    item_id: None,
                }),
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::BlockStop { index: 0 })),
        (
            Duration::ZERO,
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }),
        ),
        (Duration::ZERO, Ok(ModelStreamEvent::MessageStop)),
    ];
    let provider2 = Arc::new(TimedProvider {
        batches: Mutex::new(VecDeque::from([non_empty_thinking_batch])),
    });
    let storage2 = RecordingStorage::new();
    let runtime2 =
        AgentRuntime::new(provider2).with_storage(Arc::clone(&storage2) as Arc<dyn Storage>);
    let res2 = block_on_with_timeout(
        runtime2.run_turn(
            TurnRequest::new("sess_think_ok", "claude-sonnet-4-5", vec![user_text("hi")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("仅非空思考块应完成");
    assert_eq!(res2.outcome, RunOutcome::Completed);
    let trace = &storage2.traces()[0];
    let ttft = trace
        .first_token_ms
        .expect("首个非空 Thinking 增量必须触发 TTFT");
    let md = trace.model_duration_ms.expect("应记录 model_duration_ms");
    assert!(
        ttft >= 70,
        "TTFT 须落在空 BlockStart(Thinking) 与空增量之后，实际 {ttft}ms"
    );
    assert!(
        md >= ttft + 30,
        "model_duration_ms 须晚于 TTFT 并涵盖后续 ThinkingOpaque 阶段，实际 model={md}ms ttft={ttft}ms"
    );
}

#[test]
fn user_message_persisted_anchor_matches_storage_and_skips_empty_input() {
    let storage = RecordingStorage::new();
    let provider =
        ScriptedProvider::from_steps(vec![text_step("第一轮完成"), text_step("续跑完成")]);
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    let mut events_turn1 = Vec::new();
    let res1 = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_anchor", "mock-model", vec![user_text("你好")]),
            CancelSource::new().token(),
            |ev| events_turn1.push(ev.clone()),
        ),
        Duration::from_secs(2),
    )
    .expect("第一轮应成功");
    assert_eq!(res1.outcome, RunOutcome::Completed);

    let stored = storage.all_messages("sess_anchor");
    let stored_user = stored
        .iter()
        .find(|m| m.message.role == Role::User)
        .expect("应落盘用户消息");
    let persisted = events_turn1
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::UserMessagePersisted {
                session_id,
                message_id,
                turn_seq,
                created_at_ms,
            } => Some((
                session_id.clone(),
                message_id.clone(),
                *turn_seq,
                *created_at_ms,
            )),
            _ => None,
        })
        .expect("落盘含 Role::User 消息后必须发出 UserMessagePersisted");
    assert_eq!(
        persisted,
        (
            "sess_anchor".to_owned(),
            stored_user.id.clone(),
            stored_user.seq,
            stored_user.created_at_ms
        )
    );
    let run_started_idx = events_turn1
        .iter()
        .position(|ev| matches!(ev, AgentEvent::RunStarted { .. }))
        .expect("缺 RunStarted");
    let persisted_idx = events_turn1
        .iter()
        .position(|ev| matches!(ev, AgentEvent::UserMessagePersisted { .. }))
        .expect("缺 UserMessagePersisted");
    let step_started_idx = events_turn1
        .iter()
        .position(|ev| matches!(ev, AgentEvent::StepStarted { .. }))
        .expect("缺 StepStarted");
    assert!(run_started_idx < persisted_idx && persisted_idx < step_started_idx);

    let finished_at = events_turn1
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished { finished_at_ms, .. } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("缺 RunFinished");
    let last_trace = storage.traces().last().cloned().expect("应落盘轨迹");
    assert_eq!(
        finished_at, last_trace.created_at_ms,
        "正常完成时 RunFinished.finished_at_ms 须精确等于末条轨迹时间"
    );

    // 空入参续跑不发出 UserMessagePersisted
    let mut events_empty = Vec::new();
    let res2 = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_anchor", "mock-model", Vec::new()),
            CancelSource::new().token(),
            |ev| events_empty.push(ev.clone()),
        ),
        Duration::from_secs(2),
    )
    .expect("空入参续跑应成功");
    assert_eq!(res2.outcome, RunOutcome::Completed);
    assert!(
        !events_empty
            .iter()
            .any(|ev| matches!(ev, AgentEvent::UserMessagePersisted { .. })),
        "空入参续跑不得发出 UserMessagePersisted"
    );
}

#[test]
fn run_finished_timestamp_prefers_last_trace_over_untraced_assistant_message() {
    struct SleepBeforeStep1Hook;
    impl Hook for SleepBeforeStep1Hook {
        fn before_model<'a>(
            &'a self,
            step: u32,
            _request: &'a mut ModelRequest,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            if step == 1 {
                thread::sleep(Duration::from_millis(35));
            }
            Box::pin(std::future::ready(Ok(())))
        }
    }

    let storage = RecordingStorage::new();
    // 第 0 步轨迹写入成功，第 1 步在助手消息写库后轨迹写入失败
    *storage.fail_trace_on_call.lock().expect("fail_trace lock") = Some(1);

    let step0 = tool_use_stream(&[("tu_1", "slow_tool", "{}")], PartialUsage::default());
    let step1 = text_only_stream("收尾文本", PartialUsage::default(), StopReason::EndTurn);
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let tool = Arc::new(MockTool {
        name: "slow_tool".into(),
        behavior: ToolBehavior::Ok(text_output("ok")),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![tool])
        .with_hooks(vec![Arc::new(SleepBeforeStep1Hook)]);

    let mut events = Vec::new();
    let err = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_ts_same_source", "mock-model", vec![user_text("run")]),
            CancelSource::new().token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(3),
    )
    .expect_err("第 1 步写轨迹失败应上抛错误");
    assert!(err.to_string().contains("trace disk full"));

    let traces = storage.traces();
    assert_eq!(traces.len(), 1, "仅第 0 步轨迹落盘成功");
    let step0_trace_ts = traces[0].created_at_ms;
    let stored_msgs = storage.all_messages("sess_ts_same_source");
    let step1_assistant_ts = stored_msgs
        .iter()
        .rev()
        .find(|m| m.message.role == Role::Assistant)
        .expect("第 1 步助手消息已落盘")
        .created_at_ms;
    assert!(
        step1_assistant_ts > step0_trace_ts,
        "第 1 步助手消息时间 ({step1_assistant_ts}) 必须严格晚于第 0 步轨迹 ({step0_trace_ts}) 以防优先级回归侥幸通过"
    );

    let finished_at = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished { finished_at_ms, .. } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("失败路径必须发出 RunFinished");
    assert_eq!(
        finished_at, step0_trace_ts,
        "RunFinished.finished_at_ms 必须严格取末次已落盘轨迹时间，与历史投影同源"
    );
}

#[test]
fn run_finished_timestamp_falls_back_to_assistant_message_when_first_trace_write_fails() {
    let storage = RecordingStorage::new();
    storage.fail_append_traces.store(true, Ordering::SeqCst);
    *storage
        .delay_before_trace_fail
        .lock()
        .expect("trace delay lock") = Some(Duration::from_millis(35));

    let provider = ScriptedProvider::from_steps(vec![text_step("仅助手消息落盘")]);
    let runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    let mut events = Vec::new();
    let err = block_on_with_timeout(
        runtime.run_turn_with_sink(
            TurnRequest::new("sess_first_trace_fail", "mock-model", vec![user_text("hi")]),
            CancelSource::new().token(),
            |ev| events.push(ev.clone()),
        ),
        Duration::from_secs(3),
    )
    .expect_err("首步轨迹写失败应上抛错误");
    assert!(err.to_string().contains("trace disk full"));
    assert!(storage.traces().is_empty(), "本轮无任何已落盘轨迹");

    let assistant_ts = storage
        .all_messages("sess_first_trace_fail")
        .iter()
        .rev()
        .find(|m| m.message.role == Role::Assistant)
        .expect("首步助手消息应已落盘")
        .created_at_ms;
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("系统时钟正常")
            .as_millis(),
    )
    .unwrap_or(i64::MAX);
    assert!(
        now_ms > assistant_ts,
        "墙钟 ({now_ms}) 必须严格晚于助手落盘时间 ({assistant_ts}) 以排除回落 now_unix_ms 侥幸通过"
    );

    let finished_at = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished { finished_at_ms, .. } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("失败路径必须发出 RunFinished");
    assert_eq!(
        finished_at, assistant_ts,
        "无已落盘轨迹时 RunFinished.finished_at_ms 必须回落至已落盘助手消息时间"
    );
}

#[test]
fn run_finished_timestamp_tracks_aborted_step_and_step_boundary_cancel_traces() {
    struct CancelOnStepFinishedHook(CancelSource);
    impl Hook for CancelOnStepFinishedHook {
        fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
            if matches!(event, AgentEvent::StepFinished { step_index: 0, .. }) {
                self.0.cancel();
            }
            Box::pin(std::future::ready(()))
        }
    }

    // 场景 A：步间取消写出边界 Cancelled 轨迹，finished_at_ms 须精确对齐该边界轨迹
    let storage_a = RecordingStorage::new();
    let cancel_a = CancelSource::new();
    let cancel_hook = Arc::new(CancelOnStepFinishedHook(cancel_a.clone()));
    let step0 = tool_use_stream(&[("tu_b", "fast_tool", "{}")], PartialUsage::default());
    let step1 = text_only_stream("不会执行", PartialUsage::default(), StopReason::EndTurn);
    let provider_a = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let tool_a = Arc::new(MockTool {
        name: "fast_tool".into(),
        behavior: ToolBehavior::SleepThen(Duration::from_millis(15), text_output("done")),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let runtime_a = AgentRuntime::new(provider_a)
        .with_storage(Arc::clone(&storage_a) as Arc<dyn Storage>)
        .with_tools(vec![tool_a])
        .with_hooks(vec![cancel_hook]);

    let mut events_a = Vec::new();
    let res_a = block_on_with_timeout(
        runtime_a.run_turn_with_sink(
            TurnRequest::new("sess_boundary_ts", "mock-model", vec![user_text("go")]),
            cancel_a.token(),
            |ev| events_a.push(ev.clone()),
        ),
        Duration::from_secs(3),
    )
    .expect("步间取消应返回 Cancelled");
    assert_eq!(res_a.outcome, RunOutcome::Cancelled);

    let traces_a = storage_a.traces();
    assert_eq!(
        traces_a.len(),
        1,
        "步间取消不再写入伪边界 Trace，只保留第 0 步 Completed 轨迹"
    );
    assert_eq!(traces_a[0].status, TraceStepStatus::Completed);
    let finished_a = events_a
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished { finished_at_ms, .. } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("应发出 RunFinished");
    assert_eq!(
        finished_a, traces_a[0].created_at_ms,
        "步间取消时 RunFinished.finished_at_ms 须精确对齐第 0 步轨迹时间"
    );
    let outcomes_a = storage_a.turn_outcomes("sess_boundary_ts");
    assert_eq!(outcomes_a.len(), 1);
    assert_eq!(outcomes_a[0].outcome, RunOutcome::Cancelled);
    assert_eq!(outcomes_a[0].finished_at_ms, finished_a);

    // 场景 B：模型调用失败写出 Failed 轨迹，finished_at_ms 与 TurnOutcomeRecord 须精确对齐该中止轨迹
    let storage_b = RecordingStorage::new();
    let provider_b = ScriptedProvider::from_event_batches(vec![vec![Err(CoreError::Provider {
        code: Some("bad_gateway".into()),
        message: "502 bad gateway".into(),
        status_code: Some(502),
        retryable: true,
    })]]);
    let runtime_b =
        AgentRuntime::new(provider_b).with_storage(Arc::clone(&storage_b) as Arc<dyn Storage>);
    let mut events_b = Vec::new();
    let _ = block_on_with_timeout(
        runtime_b.run_turn_with_sink(
            TurnRequest::new("sess_abort_ts", "mock-model", vec![user_text("hi")]),
            CancelSource::new().token(),
            |ev| events_b.push(ev.clone()),
        ),
        Duration::from_secs(2),
    )
    .expect_err("模型失败应返回 Err");

    let traces_b = storage_b.traces();
    assert_eq!(traces_b.len(), 1);
    assert_eq!(traces_b[0].status, TraceStepStatus::Failed);
    let finished_b = events_b
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished { finished_at_ms, .. } => Some(*finished_at_ms),
            _ => None,
        })
        .expect("失败路径应发出 RunFinished");
    assert_eq!(
        finished_b, traces_b[0].created_at_ms,
        "中止步写轨迹成功时 RunFinished.finished_at_ms 须精确对齐该中止轨迹时间"
    );
    let outcomes_b = storage_b.turn_outcomes("sess_abort_ts");
    assert_eq!(outcomes_b.len(), 1);
    assert!(matches!(
        &outcomes_b[0].outcome,
        RunOutcome::Failed { error } if error.contains("502 bad gateway")
    ));
    assert_eq!(outcomes_b[0].finished_at_ms, finished_b);
}

fn extract_run_finished(events: &[AgentEvent]) -> (RunOutcome, i64) {
    events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::RunFinished {
                outcome,
                finished_at_ms,
                ..
            } => Some((outcome.clone(), *finished_at_ms)),
            _ => None,
        })
        .expect("必须发出 RunFinished")
}

#[test]
fn turn_outcomes_recorded_for_pre_step_in_step_and_tool_cancel_branches() {
    // 1. 首步开始前步间取消（UserMessagePersisted 钩子中取消，已建 TurnState 但 0 步）
    struct CancelOnUserPersisted(CancelSource);
    impl Hook for CancelOnUserPersisted {
        fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
            if matches!(event, AgentEvent::UserMessagePersisted { .. }) {
                self.0.cancel();
            }
            Box::pin(std::future::ready(()))
        }
    }
    {
        let storage = RecordingStorage::new();
        let cancel = CancelSource::new();
        let runtime = AgentRuntime::new(ScriptedProvider::from_steps(vec![text_step("不会执行")]))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![
                Arc::new(CancelOnUserPersisted(cancel.clone())) as Arc<dyn Hook>
            ]);
        let mut events = Vec::new();
        let res = block_on_with_timeout(
            runtime.run_turn_with_sink(
                with_run_id(
                    TurnRequest::new("s-pre0", "mock-model", vec![user_text("hi")]),
                    "run-pre0",
                ),
                cancel.token(),
                |ev| events.push(ev.clone()),
            ),
            Duration::from_secs(3),
        )
        .expect("首步前取消返回 Cancelled");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        assert!(storage.traces().is_empty(), "首步前取消不得写入伪 Trace");
        let (outcome, finished_at) = extract_run_finished(&events);
        assert_eq!(outcome, RunOutcome::Cancelled);
        assert_eq!(
            storage.turn_outcomes("s-pre0"),
            vec![TurnOutcomeRecord {
                session_id: "s-pre0".into(),
                turn_seq: 0,
                run_id: "run-pre0".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: finished_at,
            }]
        );
    }

    // 2. step.rs:430 abort_step_and_finish 取消分支（模型调用阶段取消）
    {
        let storage = RecordingStorage::new();
        let cancel = CancelSource::new();
        struct CancelOnStepStarted(CancelSource);
        impl Hook for CancelOnStepStarted {
            fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
                if matches!(event, AgentEvent::StepStarted { .. }) {
                    self.0.cancel();
                }
                Box::pin(std::future::ready(()))
            }
        }
        let runtime = AgentRuntime::new(ScriptedProvider::from_steps(vec![text_step("不会完成")]))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![
                Arc::new(CancelOnStepStarted(cancel.clone())) as Arc<dyn Hook>
            ]);
        let mut events = Vec::new();
        let res = block_on_with_timeout(
            runtime.run_turn_with_sink(
                with_run_id(
                    TurnRequest::new("s-abort", "mock-model", vec![user_text("hi")]),
                    "run-abort",
                ),
                cancel.token(),
                |ev| events.push(ev.clone()),
            ),
            Duration::from_secs(3),
        )
        .expect("步内取消返回 Cancelled");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let (outcome, finished_at) = extract_run_finished(&events);
        assert_eq!(outcome, RunOutcome::Cancelled);
        assert_eq!(storage.traces().len(), 1);
        assert_eq!(finished_at, storage.traces()[0].created_at_ms);
        assert_eq!(
            storage.turn_outcomes("s-abort"),
            vec![TurnOutcomeRecord {
                session_id: "s-abort".into(),
                turn_seq: 0,
                run_id: "run-abort".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: finished_at,
            }]
        );
    }

    // 3. tool_dispatch.rs:426 finalize_cancelled_tool_step（工具调用阶段取消）
    {
        struct CancelOnToolStart(CancelSource);
        impl Hook for CancelOnToolStart {
            fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
                if matches!(event, AgentEvent::ToolCallStarted { .. }) {
                    self.0.cancel();
                }
                Box::pin(std::future::ready(()))
            }
        }
        let storage = RecordingStorage::new();
        let cancel = CancelSource::new();
        let step0 = tool_use_stream(&[("tu_c", "slow", "{}")], PartialUsage::default());
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![step0]))
            .with_tools(vec![Arc::new(MockTool {
                name: "slow".into(),
                behavior: ToolBehavior::HangForever,
                call_count: AtomicUsize::new(0),
                order_log: None,
            }) as Arc<dyn Tool>])
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![
                Arc::new(CancelOnToolStart(cancel.clone())) as Arc<dyn Hook>
            ]);
        let mut events = Vec::new();
        let res = block_on_with_timeout(
            runtime.run_turn_with_sink(
                with_run_id(
                    TurnRequest::new("s-tool-cancel", "mock-model", vec![user_text("run")]),
                    "run-tool-cancel",
                ),
                cancel.token(),
                |ev| events.push(ev.clone()),
            ),
            Duration::from_secs(3),
        )
        .expect("工具取消返回 Cancelled");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let (outcome, finished_at) = extract_run_finished(&events);
        assert_eq!(outcome, RunOutcome::Cancelled);
        assert_eq!(
            storage.turn_outcomes("s-tool-cancel"),
            vec![TurnOutcomeRecord {
                session_id: "s-tool-cancel".into(),
                turn_seq: 0,
                run_id: "run-tool-cancel".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: finished_at,
            }]
        );
    }
}

#[test]
fn turn_outcomes_recorded_for_commit_cancels_max_steps_and_retry_overwrite() {
    // 1. tool_dispatch.rs:466 commit_tool_step 写消息存储返回 Cancelled
    {
        let storage = RecordingStorage::new();
        // 第 0 次 append_messages 为用户消息，第 1 次为工具步配对消息
        *storage.cancel_append_on_call.lock().unwrap() = Some(1);
        let step0 = tool_use_stream(&[("tu_m", "ok_tool", "{}")], PartialUsage::default());
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![step0]))
            .with_tools(vec![
                MockTool::succeeding("ok_tool", "ok", None) as Arc<dyn Tool>
            ])
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let mut events = Vec::new();
        let res = block_on_with_timeout(
            runtime.run_turn_with_sink(
                with_run_id(
                    TurnRequest::new("s-commit-msg-c", "mock-model", vec![user_text("go")]),
                    "run-commit-msg-c",
                ),
                CancelSource::new().token(),
                |ev| events.push(ev.clone()),
            ),
            Duration::from_secs(3),
        )
        .expect("写消息取消返回 Cancelled");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let (outcome, finished_at) = extract_run_finished(&events);
        assert_eq!(outcome, RunOutcome::Cancelled);
        assert_eq!(
            storage.turn_outcomes("s-commit-msg-c"),
            vec![TurnOutcomeRecord {
                session_id: "s-commit-msg-c".into(),
                turn_seq: 0,
                run_id: "run-commit-msg-c".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: finished_at,
            }]
        );
    }

    // 2. tool_dispatch.rs:496 commit_tool_step 写 Trace 存储返回 Cancelled
    {
        let storage = RecordingStorage::new();
        *storage.cancel_trace_on_call.lock().unwrap() = Some(0);
        let step0 = tool_use_stream(&[("tu_t", "ok_tool", "{}")], PartialUsage::default());
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![step0]))
            .with_tools(vec![
                MockTool::succeeding("ok_tool", "ok", None) as Arc<dyn Tool>
            ])
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let mut events = Vec::new();
        let res = block_on_with_timeout(
            runtime.run_turn_with_sink(
                with_run_id(
                    TurnRequest::new("s-commit-trace-c", "mock-model", vec![user_text("go")]),
                    "run-commit-trace-c",
                ),
                CancelSource::new().token(),
                |ev| events.push(ev.clone()),
            ),
            Duration::from_secs(3),
        )
        .expect("写 Trace 取消返回 Cancelled");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        let (outcome, finished_at) = extract_run_finished(&events);
        assert_eq!(outcome, RunOutcome::Cancelled);
        assert_eq!(
            storage.turn_outcomes("s-commit-trace-c"),
            vec![TurnOutcomeRecord {
                session_id: "s-commit-trace-c".into(),
                turn_seq: 0,
                run_id: "run-commit-trace-c".into(),
                outcome: RunOutcome::Cancelled,
                finished_at_ms: finished_at,
            }]
        );
    }

    // 3. Completed、MaxStepsExceeded 与同轮空入参续跑覆盖
    {
        let storage = RecordingStorage::new();
        let step0 = tool_use_stream(&[("tu_1", "ok_tool", "{}")], PartialUsage::default());
        let step_done = text_only_stream("续跑完成", PartialUsage::default(), StopReason::EndTurn);
        let runtime =
            AgentRuntime::new(ScriptedProvider::from_event_batches(vec![step0, step_done]))
                .with_tools(vec![
                    MockTool::succeeding("ok_tool", "ok", None) as Arc<dyn Tool>
                ])
                .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

        let mut req1 = with_run_id(
            TurnRequest::new("s-retry", "mock-model", vec![user_text("hi")]),
            "run-max",
        );
        req1.max_steps = NonZeroU32::new(1);
        let mut events1 = Vec::new();
        let r1 = block_on_with_timeout(
            runtime.run_turn_with_sink(req1, CancelSource::new().token(), |ev| {
                events1.push(ev.clone())
            }),
            Duration::from_secs(3),
        )
        .expect("超步数返回 MaxStepsExceeded");
        assert_eq!(r1.outcome, RunOutcome::MaxStepsExceeded);
        let (o1, ts1) = extract_run_finished(&events1);
        assert_eq!(o1, RunOutcome::MaxStepsExceeded);
        assert_eq!(
            storage.turn_outcomes("s-retry"),
            vec![TurnOutcomeRecord {
                session_id: "s-retry".into(),
                turn_seq: 0,
                run_id: "run-max".into(),
                outcome: RunOutcome::MaxStepsExceeded,
                finished_at_ms: ts1,
            }]
        );

        // 空入参续跑复用 turn_seq = 0，终态记录应覆盖为 Completed
        let req2 = with_run_id(
            TurnRequest::new("s-retry", "mock-model", Vec::new()),
            "run-complete",
        );
        let mut events2 = Vec::new();
        let r2 = block_on_with_timeout(
            runtime.run_turn_with_sink(req2, CancelSource::new().token(), |ev| {
                events2.push(ev.clone())
            }),
            Duration::from_secs(3),
        )
        .expect("续跑应完成");
        assert_eq!(r2.outcome, RunOutcome::Completed);
        let (o2, ts2) = extract_run_finished(&events2);
        assert_eq!(o2, RunOutcome::Completed);
        assert_eq!(
            storage.turn_outcomes("s-retry"),
            vec![TurnOutcomeRecord {
                session_id: "s-retry".into(),
                turn_seq: 0,
                run_id: "run-complete".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: ts2,
            }]
        );
    }
}

#[test]
fn init_turn_state_failures_and_cancels_never_write_or_overwrite_turn_outcomes() {
    // 先跑完第 0 轮，在 storage 中留下 turn_seq = 0 的 Completed 记录。
    let storage = RecordingStorage::new();
    let runtime = AgentRuntime::new(ScriptedProvider::from_steps(vec![text_step("第一轮完成")]))
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let r0 = block_on_with_timeout(
        runtime.run_turn(
            with_run_id(
                TurnRequest::new("s-init", "mock-model", vec![user_text("q0")]),
                "run-0",
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(3),
    )
    .expect("首轮完成");
    assert_eq!(r0.outcome, RunOutcome::Completed);
    let baseline = storage.turn_outcomes("s-init");
    assert_eq!(baseline.len(), 1);
    let baseline_calls = storage.turn_outcome_calls();

    // 1. validate_turn_request 失败（空 model）
    let _ = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "   ", vec![user_text("q1")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("空 model 报错");

    // 2. 入口已取消
    let pre_cancelled = CancelSource::new();
    pre_cancelled.cancel();
    let res = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "mock-model", vec![user_text("q1")]),
            pre_cancelled.token(),
        ),
        Duration::from_secs(2),
    )
    .expect("入口取消");
    assert_eq!(res.outcome, RunOutcome::Cancelled);

    // 3. load_messages 取消
    storage.cancel_load.store(true, Ordering::SeqCst);
    let res = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "mock-model", vec![user_text("q1")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("load_messages 取消");
    assert_eq!(res.outcome, RunOutcome::Cancelled);
    storage.cancel_load.store(false, Ordering::SeqCst);

    // 4. load_messages 报错
    storage.fail_load.store(true, Ordering::SeqCst);
    let _ = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "mock-model", vec![user_text("q1")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("load_messages 报错");
    storage.fail_load.store(false, Ordering::SeqCst);

    // 5. append_messages（用户消息落盘）取消
    let next_append = storage.append_call_count.load(Ordering::SeqCst);
    *storage.cancel_append_on_call.lock().unwrap() = Some(next_append);
    let res = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "mock-model", vec![user_text("q1")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("用户消息落盘取消");
    assert_eq!(res.outcome, RunOutcome::Cancelled);
    *storage.cancel_append_on_call.lock().unwrap() = None;

    // 6. append_messages（用户消息落盘）报错
    let next_append = storage.append_call_count.load(Ordering::SeqCst);
    *storage.fail_append_on_call.lock().unwrap() = Some(next_append);
    let _ = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new("s-init", "mock-model", vec![user_text("q1")]),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("用户消息落盘报错");
    *storage.fail_append_on_call.lock().unwrap() = None;

    assert_eq!(
        storage.turn_outcome_calls(),
        baseline_calls,
        "init_turn_state 6 条入口失败/取消路径绝不得调用 record_turn_outcome"
    );
    assert_eq!(
        storage.turn_outcomes("s-init"),
        baseline,
        "上一轮的 TurnOutcomeRecord 必须完好无损"
    );
}

#[test]
fn record_turn_outcome_storage_failure_is_best_effort_and_preserves_original_outcome() {
    // 1. 取消路径：record_turn_outcome 报错不覆盖 Cancelled，且仅单次调用
    {
        let storage = RecordingStorage::new();
        storage
            .fail_record_turn_outcome
            .store(true, Ordering::SeqCst);
        let cancel = CancelSource::new();
        let step0 = tool_use_stream(&[("tu_1", "ok_tool", "{}")], PartialUsage::default());
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![step0]))
            .with_tools(vec![
                MockTool::succeeding("ok_tool", "ok", None) as Arc<dyn Tool>
            ])
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![Arc::new(CancelAfterStep {
                source: cancel.clone(),
                step_index: 0,
            }) as Arc<dyn Hook>]);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new("s-be-cancel", "mock-model", vec![user_text("hi")]),
                cancel.token(),
            ),
            Duration::from_secs(3),
        )
        .expect("record_turn_outcome 失败不得覆盖取消终态");
        assert_eq!(res.outcome, RunOutcome::Cancelled);
        assert_eq!(storage.turn_outcome_calls(), 1, "必须仅单次尽力调用");
    }

    // 2. 上游报错路径：record_turn_outcome 报错不覆盖原始上游 Provider 错误
    {
        let storage = RecordingStorage::new();
        storage
            .fail_record_turn_outcome
            .store(true, Ordering::SeqCst);
        let runtime = AgentRuntime::new(ScriptedProvider::from_event_batches(vec![vec![Err(
            CoreError::Provider {
                code: Some("rate_limit".into()),
                message: "upstream 429".into(),
                status_code: Some(429),
                retryable: true,
            },
        )]]))
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let err = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new("s-be-fail", "mock-model", vec![user_text("hi")]),
                CancelSource::new().token(),
            ),
            Duration::from_secs(3),
        )
        .expect_err("应返回原始 Provider 错误");
        assert!(
            matches!(&err, CoreError::Provider { message, .. } if message == "upstream 429"),
            "原始上游错误被覆盖：{err:?}"
        );
        assert_eq!(storage.turn_outcome_calls(), 1, "必须仅单次尽力调用");
    }

    // 3. 正常完成路径：record_turn_outcome 报错不覆盖 Completed
    {
        let storage = RecordingStorage::new();
        storage
            .fail_record_turn_outcome
            .store(true, Ordering::SeqCst);
        let runtime = AgentRuntime::new(ScriptedProvider::from_steps(vec![text_step("完成")]))
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let res = block_on_with_timeout(
            runtime.run_turn(
                TurnRequest::new("s-be-ok", "mock-model", vec![user_text("hi")]),
                CancelSource::new().token(),
            ),
            Duration::from_secs(3),
        )
        .expect("record_turn_outcome 失败不得覆盖 Completed");
        assert_eq!(res.outcome, RunOutcome::Completed);
        assert_eq!(storage.turn_outcome_calls(), 1, "必须仅单次尽力调用");
    }
}

#[test]
fn runtime_forwards_stored_message_seqs_and_compaction_request_fields_to_context() {
    use agent_core::LastStepUsage;

    let provider = ScriptedProvider::from_steps(vec![text_step("已收到")]);
    let storage = RecordingStorage::new();
    let context = RecordingContext::new(None, None);
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_context(Arc::clone(&context) as Arc<dyn ContextPlugin>);

    let mut req = TurnRequest::new(
        "s-ctx-fwd",
        "claude-sonnet-4-5",
        vec![user_text("第一轮问题")],
    );
    req.auto_compact_enabled = Some(true);
    req.auto_compact_threshold_percent = Some(70);
    req.initial_last_usage = Some(LastStepUsage {
        through_seq: 0,
        input_tokens: 1_234,
        output_tokens: 56,
        reasoning_tokens: 0,
    });

    let res = block_on_with_timeout(
        runtime.run_turn(req, CancelSource::new().token()),
        Duration::from_secs(3),
    )
    .expect("首轮应正常完成");
    assert_eq!(res.outcome, RunOutcome::Completed);

    let inputs = context.recorded_inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].protocol, ProtocolKind::AnthropicMessages);
    assert_eq!(inputs[0].model, "claude-sonnet-4-5");
    assert_eq!(inputs[0].auto_compact_enabled, Some(true));
    assert_eq!(inputs[0].auto_compact_threshold_percent, Some(70));
    assert_eq!(
        inputs[0].last_usage,
        Some(LastStepUsage {
            through_seq: 0,
            input_tokens: 1_234,
            output_tokens: 56,
            reasoning_tokens: 0,
        })
    );
    assert_eq!(inputs[0].history.len(), 1);
    assert_eq!(inputs[0].history[0].seq, 0);
    assert_eq!(inputs[0].history[0].message.role, Role::User);
}

#[test]
fn tool_output_display_text_stays_in_events_and_trace_but_never_enters_llm_tool_result() {
    let styled_output = ToolOutput {
        content: vec![ToolResultContent::Text("exit_code: 0\n\nhello".into())],
        is_error: false,
        display_text: Some("\x1b[32mhello\x1b[0m".into()),
    };
    let tool = StreamingTool::new(Vec::new(), Ok(styled_output.clone()));
    let storage = RecordingStorage::new();
    let step0 = tool_use_stream(&[("tu_disp", "stream_tool", "{}")], PartialUsage::default());
    let step1 = text_only_stream("done", PartialUsage::default(), StopReason::EndTurn);
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![Arc::clone(&tool) as Arc<dyn Tool>]);

    let (result, events) = run_stream(&runtime, "sess_display_text", CancelSource::new().token());
    assert_eq!(result.expect("应成功完成").outcome, RunOutcome::Completed);

    let finished_output = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::ToolCallFinished { output, .. } => Some(output.clone()),
            _ => None,
        })
        .expect("必须收到 ToolCallFinished");
    assert_eq!(finished_output, styled_output);

    let trace_output = &storage.traces()[0].tool_calls[0].output;
    assert_eq!(trace_output, &styled_output);

    // 发给模型第二步请求的 ToolResult 绝不包含 display_text 的 ANSI 色彩文本。
    let requests = provider.recorded_requests();
    assert_eq!(requests.len(), 2);
    let tool_msg = requests[1]
        .messages
        .iter()
        .find(|m| m.role == Role::Tool)
        .expect("第二步请求应含 Tool 消息");
    let (sent_content, sent_is_error) = tool_result_of(tool_msg, "tu_disp");
    assert!(!sent_is_error);
    assert_eq!(
        sent_content,
        &[ToolResultContent::Text("exit_code: 0\n\nhello".into())]
    );
    let serialized_req = serde_json::to_string(&requests[1]).expect("序列化请求失败");
    assert!(
        !serialized_req.contains("\\u001b[32m"),
        "display_text 的 ANSI 序列绝不得进入模型请求: {serialized_req}"
    );
}

#[test]
fn pre_persisted_user_seq_reuses_persisted_message_and_fails_on_invalid_anchor() {
    // 1. 预落盘 User 消息存在：不重复 append，继承 turn_seq=seq，照常发射 UserMessagePersisted。
    let storage = RecordingStorage::new();
    let pre_user = StoredMessage {
        id: "sess_pre:msg:2".into(),
        session_id: "sess_pre".into(),
        seq: 2,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::ImageRef {
                attachment_id: "att-1".into(),
                seq_no: 1,
                filename: "ui.png".into(),
                media_type: "image/png".into(),
                byte_size: 0,
                width: 0,
                height: 0,
                reattached: false,
            }],
        },
        created_at_ms: 1_700_000_000_002,
    };
    storage.messages.lock().expect("messages lock").insert(
        "sess_pre".into(),
        vec![
            StoredMessage {
                id: "sess_pre:msg:0".into(),
                session_id: "sess_pre".into(),
                seq: 0,
                message: user_text("首轮文本"),
                created_at_ms: 1_700_000_000_000,
            },
            StoredMessage {
                id: "sess_pre:msg:1".into(),
                session_id: "sess_pre".into(),
                seq: 1,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "首轮回复".into(),
                    }],
                },
                created_at_ms: 1_700_000_000_001,
            },
            pre_user,
        ],
    );

    let provider = ScriptedProvider::from_steps(vec![text_step("已收到预落盘图片")]);
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_hooks(vec![Arc::clone(&collector) as Arc<dyn Hook>]);

    let mut req = TurnRequest::new("sess_pre", "mock-model", Vec::new());
    req.pre_persisted_user_seq = Some(2);
    let result = run_sync(&runtime, with_run_id(req, "run-pre-ok")).expect("预落盘轮次应完成");
    assert_eq!(result.outcome, RunOutcome::Completed);

    let all_msgs = storage.all_messages("sess_pre");
    assert_eq!(
        all_msgs.len(),
        4,
        "仅追加 seq=3 的助手消息，不得重复落盘 seq=2"
    );
    assert_eq!(all_msgs[3].seq, 3);
    assert_eq!(all_msgs[3].message.role, Role::Assistant);

    let traces = storage.traces();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].turn_seq, 2);

    let events = collector.events();
    assert!(events.iter().any(|ev| matches!(
        ev,
        AgentEvent::UserMessagePersisted {
            session_id,
            message_id,
            turn_seq: 2,
            created_at_ms: 1_700_000_000_002,
        } if session_id == "sess_pre" && message_id == "sess_pre:msg:2"
    )));

    // 2. 缺失或非 User 角色：fail-closed 返回 CoreError::Storage。
    for bad_seq in [99u64, 1u64] {
        let bad_provider = ScriptedProvider::from_steps(vec![text_step("不应调用")]);
        let bad_collector = EventCollectorHook::new();
        let bad_runtime = AgentRuntime::new(Arc::clone(&bad_provider) as Arc<dyn ModelProvider>)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
            .with_hooks(vec![Arc::clone(&bad_collector) as Arc<dyn Hook>]);
        let mut bad_req = TurnRequest::new("sess_pre", "mock-model", Vec::new());
        bad_req.pre_persisted_user_seq = Some(bad_seq);
        let err =
            run_sync(&bad_runtime, bad_req).expect_err("无效预落盘 seq 必须返回 Storage 错误");
        assert!(matches!(err, CoreError::Storage { .. }), "{err:?}");
        assert!(bad_provider.recorded_requests().is_empty());
        assert!(bad_collector.events().iter().any(|ev| matches!(
            ev,
            AgentEvent::RunFinished {
                outcome: RunOutcome::Failed { .. },
                ..
            }
        )));
    }

    // 3. pre_persisted_user_seq 与非空 messages 互斥：返回 InvalidInput。
    let mut conflict_req = TurnRequest::new("sess_pre", "mock-model", vec![user_text("重复")]);
    conflict_req.pre_persisted_user_seq = Some(2);
    let err = run_sync(&runtime, conflict_req).expect_err("冲突请求应返回 InvalidInput");
    assert!(matches!(err, CoreError::InvalidInput { .. }), "{err:?}");
}

const VALID_1X1_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

#[test]
fn tool_dispatch_externalizes_base64_on_normal_and_after_tool_paths_and_degrades_invalid() {
    struct AfterToolImgHook;
    impl Hook for AfterToolImgHook {
        fn after_tool<'a>(
            &'a self,
            call: &'a ToolCallContext,
            output: &'a mut ToolOutput,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            if call.tool_name == "hook_inject" {
                output
                    .content
                    .push(ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: VALID_1X1_PNG_BASE64.into(),
                    }));
                output.is_error = true;
            }
            Box::pin(std::future::ready(Ok(())))
        }
    }

    let ok_tool = Arc::new(MockTool {
        name: "img_ok".into(),
        behavior: ToolBehavior::Ok(ToolOutput {
            content: vec![
                ToolResultContent::Text("captured".into()),
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: VALID_1X1_PNG_BASE64.into(),
                }),
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "not-valid-base64!!!".into(),
                }),
            ],
            is_error: false,
            display_text: None,
        }),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let hook_tool = MockTool::succeeding("hook_inject", "partial", None);
    let step0 = tool_use_stream(
        &[("tu_ok", "img_ok", "{}"), ("tu_hook", "hook_inject", "{}")],
        PartialUsage::default(),
    );
    let step1 = text_only_stream("all done", PartialUsage::default(), StopReason::EndTurn);
    let provider = ScriptedProvider::from_event_batches(vec![step0, step1]);
    let storage = RecordingStorage::new();
    let collector = EventCollectorHook::new();
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![ok_tool as Arc<dyn Tool>, hook_tool as Arc<dyn Tool>])
        .with_hooks(vec![
            Arc::new(AfterToolImgHook) as Arc<dyn Hook>,
            Arc::clone(&collector) as Arc<dyn Hook>,
        ]);

    let result = run_sync(
        &runtime,
        TurnRequest::new("sess_tool_ext", "mock-model", vec![user_text("截屏")]),
    )
    .expect("工具图片外置轮次应完成");
    assert_eq!(result.outcome, RunOutcome::Completed);

    // 0. 实时 ToolCallFinished 事件同样不得携带裸 Base64，必须已转为 ImageRef::Attachment
    let finished_outputs: Vec<ToolOutput> = collector
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            AgentEvent::ToolCallFinished { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    assert_eq!(finished_outputs.len(), 2);
    assert!(
        finished_outputs
            .iter()
            .all(|out| !tool_output_contains_inline_base64(out))
    );
    assert!(matches!(
        &finished_outputs[0].content[1],
        ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })
            if attachment_id == "tool-att-1"
    ));

    // 1. 仅有效 Base64 进入 persist_tool_attachment，且 message_seq 严格等于 tool 消息 seq=2
    let recorded = storage.recorded_tool_attachments();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].0, 2);
    assert_eq!(recorded[0].1.id, "tool-att-1");
    assert_eq!(recorded[0].1.origin, agent_core::AttachmentOrigin::Tool);
    assert_eq!(recorded[0].1.seq_no, None);
    assert_eq!(recorded[1].0, 2);
    assert_eq!(recorded[1].1.id, "tool-att-2");

    // 2. 存储消息与 Trace 均零原始 Base64；坏 Base64 已确定性降级为文本
    let msgs = storage.all_messages("sess_tool_ext");
    assert!(
        msgs.iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    assert_eq!(msgs[2].seq, 2);
    let (c_ok, _) = tool_result_of(&msgs[2].message, "tu_ok");
    assert!(matches!(
        &c_ok[1],
        ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })
            if attachment_id == "tool-att-1"
    ));
    assert!(matches!(
        &c_ok[2],
        ToolResultContent::Text(notice) if notice.contains("omitted")
    ));
    let (c_hook, hook_is_error) = tool_result_of(&msgs[2].message, "tu_hook");
    assert!(hook_is_error);
    assert!(matches!(
        &c_hook[1],
        ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })
            if attachment_id == "tool-att-2"
    ));

    let traces = storage.traces();
    assert!(
        traces[0]
            .tool_calls
            .iter()
            .all(|tc| !tool_output_contains_inline_base64(&tc.output))
    );
}

#[test]
fn tool_dispatch_degrades_when_persist_tool_attachment_fails() {
    // persist_tool_attachment 失败时同样降级为文本而非失败退出或落盘 Base64
    let fail_storage = RecordingStorage::new();
    fail_storage
        .fail_persist_tool_attachment
        .store(true, Ordering::SeqCst);
    let fail_tool = Arc::new(MockTool {
        name: "img_only".into(),
        behavior: ToolBehavior::Ok(ToolOutput {
            content: vec![ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: VALID_1X1_PNG_BASE64.into(),
            })],
            is_error: false,
            display_text: None,
        }),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let fail_provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_fail", "img_only", "{}")], PartialUsage::default()),
        text_only_stream("degraded", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let fail_rt = AgentRuntime::new(fail_provider)
        .with_storage(Arc::clone(&fail_storage) as Arc<dyn Storage>)
        .with_tools(vec![fail_tool as Arc<dyn Tool>]);
    let fail_res = run_sync(
        &fail_rt,
        TurnRequest::new("sess_tool_ext_fail", "mock-model", vec![user_text("截屏")]),
    )
    .expect("附件落盘失败时应降级继续");
    assert_eq!(fail_res.outcome, RunOutcome::Completed);
    let fail_msgs = fail_storage.all_messages("sess_tool_ext_fail");
    assert!(
        fail_msgs
            .iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    let (fail_content, _) = tool_result_of(&fail_msgs[2].message, "tu_fail");
    assert!(matches!(
        fail_content,
        [ToolResultContent::Text(notice)] if notice.contains("failed to externalize tool image")
    ));
}

#[test]
fn tool_dispatch_externalizes_base64_during_post_return_drain_cancel() {
    let source = CancelSource::new();
    let hook_gate = Gate::new();
    let tool = StreamingTool::new(
        vec![stdout("frame")],
        Ok(ToolOutput {
            content: vec![ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: VALID_1X1_PNG_BASE64.into(),
            })],
            is_error: false,
            display_text: None,
        }),
    );
    let storage = RecordingStorage::new();
    let runtime = stream_runtime(&tool, &storage).with_hooks(vec![Arc::new(HangOnFirstDelta {
        gate: Arc::clone(&hook_gate),
        fired: AtomicBool::new(false),
    }) as Arc<dyn Hook>]);

    let (result, _events) = thread::scope(|scope| {
        scope.spawn(|| {
            hook_gate.wait_entered();
            source.cancel();
            hook_gate.open();
        });
        run_stream(&runtime, "sess_tool_drain_ext", source.token())
    });
    assert_eq!(result.expect("取消返回 Ok").outcome, RunOutcome::Cancelled);

    let record = &storage.traces()[0].tool_calls[0];
    assert_eq!(record.status, TraceToolStatus::Cancelled);
    assert!(!tool_output_contains_inline_base64(&record.output));
    assert!(matches!(
        record.output.content.as_slice(),
        [ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })]
            if attachment_id == "tool-att-1"
    ));

    let stored = storage.all_messages("sess_tool_drain_ext");
    assert!(
        stored
            .iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    assert_eq!(storage.recorded_tool_attachments()[0].0, stored[2].seq);
}

#[test]
fn tool_dispatch_externalizes_base64_on_after_tool_cancel_and_error_paths() {
    struct AfterToolAbortHook(CoreError);
    impl Hook for AfterToolAbortHook {
        fn after_tool<'a>(
            &'a self,
            _call: &'a ToolCallContext,
            _output: &'a mut ToolOutput,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            Box::pin(std::future::ready(Err(self.0.clone())))
        }
    }

    let make_img_tool = || {
        Arc::new(MockTool {
            name: "shot".into(),
            behavior: ToolBehavior::Ok(ToolOutput {
                content: vec![ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: VALID_1X1_PNG_BASE64.into(),
                })],
                is_error: false,
                display_text: None,
            }),
            call_count: AtomicUsize::new(0),
            order_log: None,
        }) as Arc<dyn Tool>
    };

    // 1. after_tool 返回 CoreError::Cancelled：取消落盘消息与 Cancelled Trace 均必须外置而非留裸 Base64
    let cancel_storage = RecordingStorage::new();
    let cancel_provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[("tu_c", "shot", "{}")],
        PartialUsage::default(),
    )]);
    let cancel_rt = AgentRuntime::new(cancel_provider)
        .with_storage(Arc::clone(&cancel_storage) as Arc<dyn Storage>)
        .with_tools(vec![make_img_tool()])
        .with_hooks(vec![Arc::new(AfterToolAbortHook(CoreError::Cancelled))]);
    let cancel_res = run_sync(
        &cancel_rt,
        TurnRequest::new("sess_after_cancel", "mock-model", vec![user_text("截屏")]),
    )
    .expect("after_tool 取消应收敛为 RunOutcome::Cancelled");
    assert_eq!(cancel_res.outcome, RunOutcome::Cancelled);
    let cancel_msgs = cancel_storage.all_messages("sess_after_cancel");
    assert!(
        cancel_msgs
            .iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    let (cancel_tool_content, _) = tool_result_of(&cancel_msgs[2].message, "tu_c");
    assert!(matches!(
        cancel_tool_content,
        [ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })]
            if attachment_id == "tool-att-1"
    ));
    let cancel_traces = cancel_storage.traces();
    assert_eq!(
        cancel_traces[0].tool_calls[0].status,
        TraceToolStatus::Cancelled
    );
    assert!(!tool_output_contains_inline_base64(
        &cancel_traces[0].tool_calls[0].output
    ));
    assert!(matches!(
        cancel_traces[0].tool_calls[0].output.content.as_slice(),
        [ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })]
            if attachment_id == "tool-att-1"
    ));

    // 2. after_tool 返回非取消 CoreError：persist_partial_on_error 与 Failed Trace 同样不得存裸 Base64
    let err_storage = RecordingStorage::new();
    let err_provider = ScriptedProvider::from_event_batches(vec![tool_use_stream(
        &[("tu_e", "shot", "{}")],
        PartialUsage::default(),
    )]);
    let err_rt = AgentRuntime::new(err_provider)
        .with_storage(Arc::clone(&err_storage) as Arc<dyn Storage>)
        .with_tools(vec![make_img_tool()])
        .with_hooks(vec![Arc::new(AfterToolAbortHook(
            CoreError::PolicyDenied {
                reason: "after hook failed".into(),
            },
        ))]);
    let err = run_sync(
        &err_rt,
        TurnRequest::new("sess_after_err", "mock-model", vec![user_text("截屏")]),
    )
    .expect_err("after_tool 报错应向外传播 CoreError::PolicyDenied");
    assert!(matches!(err, CoreError::PolicyDenied { .. }));
    let err_msgs = err_storage.all_messages("sess_after_err");
    assert_eq!(err_msgs.len(), 3);
    assert!(
        err_msgs
            .iter()
            .all(|m| !message_contains_inline_base64(&m.message))
    );
    let (err_tool_content, _) = tool_result_of(&err_msgs[2].message, "tu_e");
    assert!(matches!(
        err_tool_content,
        [ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })]
            if attachment_id == "tool-att-1"
    ));
    let err_traces = err_storage.traces();
    assert!(!tool_output_contains_inline_base64(
        &err_traces[0].tool_calls[0].output
    ));
    assert!(matches!(
        err_traces[0].tool_calls[0].output.content.as_slice(),
        [ToolResultContent::ImageRef(ToolImageRef::Attachment { attachment_id, .. })]
            if attachment_id == "tool-att-1"
    ));
}

fn encode_test_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[test]
fn tool_dispatch_rejects_svg_spoofed_zero_dim_and_oversized_base64_images() {
    let jpeg_header = [
        0xFFu8, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x02, 0x00, 0x03, 0x01, 0x11, 0x00, 0xFF,
        0xD9,
    ];
    let zero_w_png = [
        0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0,
        0, 0, 0, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0, 0, 0, 0,
    ];
    let zero_h_png = [
        0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0,
        0, 0, 2, 0, 0, 0, 0, 8, 2, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut decoded_oversized = vec![0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    decoded_oversized.resize(agent_core::MAX_IMAGE_FILE_BYTES + 1, 0);
    let max_b64_chars = agent_core::MAX_IMAGE_FILE_BYTES.div_ceil(3) * 4 + 4;

    let cases = [
        (
            "svg_mime",
            "image/svg+xml",
            VALID_1X1_PNG_BASE64.to_owned(),
            "unsupported media type",
        ),
        (
            "non_image_bytes",
            "image/png",
            "SGVsbG8=".to_owned(),
            "invalid image bytes",
        ),
        (
            "header_mismatch",
            "image/png",
            encode_test_base64(&jpeg_header),
            "image header mismatch",
        ),
        (
            "zero_width_png",
            "image/png",
            encode_test_base64(&zero_w_png),
            "invalid image bytes",
        ),
        (
            "zero_height_png",
            "image/png",
            encode_test_base64(&zero_h_png),
            "invalid image bytes",
        ),
        (
            "oversized_decoded",
            "image/png",
            encode_test_base64(&decoded_oversized),
            "limit",
        ),
        (
            "oversized_b64_chars",
            "image/png",
            "A".repeat(max_b64_chars + 4),
            "limit",
        ),
    ];

    let tool = Arc::new(MockTool {
        name: "bad_shot".into(),
        behavior: ToolBehavior::Ok(ToolOutput {
            content: cases
                .iter()
                .map(|(_, media_type, data, _)| {
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: (*media_type).to_owned(),
                        data: data.clone(),
                    })
                })
                .collect(),
            is_error: false,
            display_text: None,
        }),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let storage = RecordingStorage::new();
    let provider = ScriptedProvider::from_event_batches(vec![
        tool_use_stream(&[("tu_bad", "bad_shot", "{}")], PartialUsage::default()),
        text_only_stream("done", PartialUsage::default(), StopReason::EndTurn),
    ]);
    let runtime = AgentRuntime::new(provider)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_tools(vec![tool as Arc<dyn Tool>]);

    let res = run_sync(
        &runtime,
        TurnRequest::new("sess_bad_guards", "mock-model", vec![user_text("检查")]),
    )
    .expect("非法图片应安全降级并完成轮次");
    assert_eq!(res.outcome, RunOutcome::Completed);
    assert!(
        storage.recorded_tool_attachments().is_empty(),
        "全部非法图片不得触发 persist_tool_attachment"
    );

    let msgs = storage.all_messages("sess_bad_guards");
    let (content, _) = tool_result_of(&msgs[2].message, "tu_bad");
    assert_eq!(content.len(), cases.len());
    for (idx, (label, _, _, expected_fragment)) in cases.iter().enumerate() {
        assert!(
            matches!(&content[idx], ToolResultContent::Text(txt) if txt.contains(expected_fragment)),
            "用例 {label} 应降级为包含 {expected_fragment:?} 的文本，实际: {:?}",
            content[idx]
        );
    }
}
