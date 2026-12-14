//! `agent-core` 集成测试共用的 Mock 插件、流与内存存储夹具。

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::thread;
use std::time::Duration;

use agent_core::{
    AgentEvent, ApprovalMode, ApprovalPrompt, BeforeToolCall, BoxFuture, CancelToken,
    CompactionRecord, ContentBlock, Context as ContextPlugin, ContextInput, CoreError,
    FileSnapshotRecord, Hook, Message, ModelProvider, ModelRequest, ModelStream, ModelStreamEvent,
    NewAttachment, PartialUsage, PreparedContext, ProtocolKind, RememberOption, Role,
    SessionAttachmentRecord, SessionRecord, StopReason, Storage, StoredMessage, StreamBlockDelta,
    StreamBlockKind, SystemPrompt, Tool, ToolCallContext, ToolDefinition, ToolHookDecision,
    ToolOutput, ToolProgress, ToolResultContent, TraceEntry, TurnOutcomeRecord,
    inspect_image_bytes, validate_optional_preset_id,
};
use futures_core::Stream;
use serde_json::json;

pub fn user_text(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

pub fn text_only_stream(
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

pub fn tool_use_stream(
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

pub struct VecEventStream(pub VecDeque<Result<ModelStreamEvent, CoreError>>);

impl Stream for VecEventStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.pop_front())
    }
}

pub enum StreamAction {
    Emit(Result<ModelStreamEvent, CoreError>),
    /// 模拟远端流挂起（永远返回 Pending，由取消竞速唤醒退出）。
    HangForever,
}

pub struct ScriptedStream {
    pub actions: VecDeque<StreamAction>,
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

pub enum ProviderStep {
    Stream(Vec<StreamAction>),
    Error(CoreError),
}

pub struct ScriptedProvider {
    id: &'static str,
    check_cancel: bool,
    steps: Mutex<VecDeque<ProviderStep>>,
    recorded_requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    pub fn from_event_batches(batches: Vec<Vec<Result<ModelStreamEvent, CoreError>>>) -> Arc<Self> {
        let steps = batches
            .into_iter()
            .map(|batch| ProviderStep::Stream(batch.into_iter().map(StreamAction::Emit).collect()))
            .collect();
        Arc::new(Self {
            id: "scripted-provider",
            check_cancel: false,
            steps: Mutex::new(steps),
            recorded_requests: Mutex::new(Vec::new()),
        })
    }

    pub fn from_steps(steps: Vec<ProviderStep>) -> Arc<Self> {
        Arc::new(Self {
            id: "scripted-provider",
            check_cancel: false,
            steps: Mutex::new(steps.into()),
            recorded_requests: Mutex::new(Vec::new()),
        })
    }

    pub fn with_id(id: &'static str, steps: Vec<ProviderStep>, check_cancel: bool) -> Arc<Self> {
        Arc::new(Self {
            id,
            check_cancel,
            steps: Mutex::new(steps.into()),
            recorded_requests: Mutex::new(Vec::new()),
        })
    }

    pub fn recorded_requests(&self) -> Vec<ModelRequest> {
        self.recorded_requests
            .lock()
            .expect("provider requests lock")
            .clone()
    }
}

impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        self.id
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
            if self.check_cancel && cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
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
pub struct PendingForever;

impl Future for PendingForever {
    type Output = Result<ToolOutput, CoreError>;

    fn poll(self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        Poll::Pending
    }
}

pub enum ToolBehavior {
    Ok(ToolOutput),
    Err(CoreError),
    EchoArgumentsCancellable,
    HangForever,
    /// 同步阻塞指定时长后返回，用于校验 `Tool::execute` 计时。
    SleepThen(Duration, ToolOutput),
}

pub struct MockTool {
    pub name: String,
    pub behavior: ToolBehavior,
    pub call_count: AtomicUsize,
    pub order_log: Option<Arc<Mutex<Vec<String>>>>,
}

impl MockTool {
    pub fn succeeding(
        name: &str,
        text: &str,
        order_log: Option<Arc<Mutex<Vec<String>>>>,
    ) -> Arc<Self> {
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

    pub fn biz_error(
        name: &str,
        text: &str,
        order_log: Option<Arc<Mutex<Vec<String>>>>,
    ) -> Arc<Self> {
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

    pub fn host_error(name: &str, message: &str) -> Arc<Self> {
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

    pub fn echo_cancellable(name: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::EchoArgumentsCancellable,
            call_count: AtomicUsize::new(0),
            order_log: None,
        })
    }

    pub fn hanging(name: &str, order_log: Option<Arc<Mutex<Vec<String>>>>) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            behavior: ToolBehavior::HangForever,
            call_count: AtomicUsize::new(0),
            order_log,
        })
    }

    pub fn sleeping(name: &str, delay: Duration, text: &str) -> Arc<Self> {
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

    pub fn calls(&self) -> usize {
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
        call: ToolCallContext,
        cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        if let Some(log) = &self.order_log {
            log.lock().expect("order log lock").push(self.name.clone());
        }
        match &self.behavior {
            ToolBehavior::Ok(output) => Box::pin(std::future::ready(Ok(output.clone()))),
            ToolBehavior::Err(err) => Box::pin(std::future::ready(Err(err.clone()))),
            ToolBehavior::EchoArgumentsCancellable => {
                if cancel.is_cancelled() {
                    Box::pin(std::future::ready(Err(CoreError::Cancelled)))
                } else {
                    Box::pin(std::future::ready(Ok(ToolOutput {
                        content: vec![ToolResultContent::Text(call.arguments.to_string())],
                        is_error: false,
                        display_text: None,
                    })))
                }
            }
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
pub struct RecordingStorage {
    pub sessions: Mutex<HashMap<String, SessionRecord>>,
    pub messages: Mutex<HashMap<String, Vec<StoredMessage>>>,
    pub message_log: Mutex<Vec<StoredMessage>>,
    pub append_batches: Mutex<Vec<Vec<StoredMessage>>>,
    pub fail_load: AtomicBool,
    pub cancel_load: AtomicBool,
    pub fail_append_on_call: Mutex<Option<usize>>,
    pub cancel_append_on_call: Mutex<Option<usize>>,
    pub append_call_count: AtomicUsize,
    pub traces: Mutex<Vec<TraceEntry>>,
    pub trace_call_count: AtomicUsize,
    pub fail_append_traces: AtomicBool,
    pub fail_trace_on_call: Mutex<Option<usize>>,
    pub cancel_trace_on_call: Mutex<Option<usize>>,
    pub delay_before_trace_fail: Mutex<Option<Duration>>,
    pub turn_outcomes: Mutex<Vec<TurnOutcomeRecord>>,
    pub turn_outcome_call_count: AtomicUsize,
    pub fail_record_turn_outcome: AtomicBool,
    pub compactions: Mutex<Vec<CompactionRecord>>,
    pub tool_attachments: Mutex<Vec<(u64, SessionAttachmentRecord)>>,
    pub fail_persist_tool_attachment: AtomicBool,
}

impl RecordingStorage {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn recorded_tool_attachments(&self) -> Vec<(u64, SessionAttachmentRecord)> {
        self.tool_attachments
            .lock()
            .expect("storage tool_attachments lock")
            .clone()
    }

    pub fn with_messages(initial: Vec<StoredMessage>) -> Arc<Self> {
        let storage = Self::new();
        {
            let mut by_session = storage.messages.lock().expect("storage messages lock");
            let mut log = storage
                .message_log
                .lock()
                .expect("storage message_log lock");
            for msg in initial {
                by_session
                    .entry(msg.session_id.clone())
                    .or_default()
                    .push(msg.clone());
                log.push(msg);
            }
        }
        storage
    }

    pub fn all_messages(&self, session_id: &str) -> Vec<StoredMessage> {
        self.messages
            .lock()
            .expect("storage messages lock")
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn messages(&self) -> Vec<StoredMessage> {
        self.message_log
            .lock()
            .expect("storage message_log lock")
            .clone()
    }

    pub fn traces(&self) -> Vec<TraceEntry> {
        self.traces.lock().expect("storage traces lock").clone()
    }

    pub fn trace_calls(&self) -> usize {
        self.trace_call_count.load(Ordering::SeqCst)
    }

    pub fn append_batches(&self) -> Vec<Vec<StoredMessage>> {
        self.append_batches
            .lock()
            .expect("storage batches lock")
            .clone()
    }

    pub fn turn_outcomes(&self, session_id: &str) -> Vec<TurnOutcomeRecord> {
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

    pub fn all_turn_outcomes(&self) -> Vec<TurnOutcomeRecord> {
        self.turn_outcomes
            .lock()
            .expect("storage turn_outcomes lock")
            .clone()
    }

    pub fn turn_outcome_calls(&self) -> usize {
        self.turn_outcome_call_count.load(Ordering::SeqCst)
    }

    pub fn compactions(&self) -> Vec<CompactionRecord> {
        self.compactions
            .lock()
            .expect("storage compactions lock")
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
            self.message_log
                .lock()
                .expect("storage message_log lock")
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

    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            if session_id.trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: "session_id 不能为空".into(),
                });
            }
            validate_optional_preset_id(preset_id)?;
            let mut guard = self.sessions.lock().expect("storage sessions lock");
            let Some(record) = guard.get_mut(session_id) else {
                return Ok(None);
            };
            record.preset_id = preset_id.map(str::to_owned);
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
            self.message_log
                .lock()
                .expect("storage message_log lock")
                .retain(|msg| msg.session_id != session_id);
            self.traces
                .lock()
                .expect("storage traces lock")
                .retain(|entry| entry.session_id != session_id);
            self.turn_outcomes
                .lock()
                .expect("storage turn_outcomes lock")
                .retain(|record| record.session_id != session_id);
            self.compactions
                .lock()
                .expect("storage compactions lock")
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
        _snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { Ok(()) })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        _session_id: &'a str,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let res = record.validate().map(|()| {
            self.compactions
                .lock()
                .expect("storage compactions lock")
                .push(record.clone());
        });
        Box::pin(std::future::ready(res))
    }

    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        Box::pin(async move {
            Ok(self
                .compactions
                .lock()
                .expect("storage compactions lock")
                .iter()
                .filter(|record| record.session_id == session_id)
                .cloned()
                .collect())
        })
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
            self.message_log
                .lock()
                .expect("storage message_log lock")
                .retain(|m| m.session_id != session_id || m.seq < from_seq);
            self.traces
                .lock()
                .expect("storage traces lock")
                .retain(|t| t.session_id != session_id || t.turn_seq < from_turn_seq);
            self.turn_outcomes
                .lock()
                .expect("storage turn_outcomes lock")
                .retain(|item| item.session_id != session_id || item.turn_seq < from_turn_seq);
            Ok(record.clone())
        })
    }

    fn persist_tool_attachment<'a>(
        &'a self,
        _session_id: &'a str,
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
            let record = SessionAttachmentRecord {
                sha256: "0".repeat(64),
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

pub struct RecordingContext {
    inputs: Mutex<Vec<ContextInput>>,
    override_system: Option<SystemPrompt>,
    tag_prefix: Option<String>,
    fail_error: Option<CoreError>,
}

impl RecordingContext {
    pub fn new(override_system: Option<&str>, tag_prefix: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            inputs: Mutex::new(Vec::new()),
            override_system: override_system.map(SystemPrompt::from_plain),
            tag_prefix: tag_prefix.map(str::to_owned),
            fail_error: None,
        })
    }

    pub fn failing(message: &str) -> Arc<Self> {
        Arc::new(Self {
            inputs: Mutex::new(Vec::new()),
            override_system: None,
            tag_prefix: None,
            fail_error: Some(CoreError::Context {
                message: message.to_owned(),
            }),
        })
    }

    pub fn recorded_inputs(&self) -> Vec<ContextInput> {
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

pub struct EventCollectorHook {
    events: Mutex<Vec<AgentEvent>>,
}

impl EventCollectorHook {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
        })
    }

    pub fn events(&self) -> Vec<AgentEvent> {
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

pub struct PolicyHook {
    target_tool: Option<String>,
    decision: ToolHookDecision,
}

impl PolicyHook {
    pub fn for_all(decision: ToolHookDecision) -> Arc<Self> {
        Arc::new(Self {
            target_tool: None,
            decision,
        })
    }

    pub fn for_tool(tool_name: &str, decision: ToolHookDecision) -> Arc<Self> {
        Arc::new(Self {
            target_tool: Some(tool_name.to_owned()),
            decision,
        })
    }
}

pub fn approval_decision(reason: &str, remember_options: Vec<RememberOption>) -> ToolHookDecision {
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

pub struct MutatingHook {
    pub append_system: Option<String>,
    pub abort_before_model: Option<CoreError>,
    pub after_tool_replacement: Option<ToolOutput>,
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
            request.system = Some(SystemPrompt::from_plain(sys.clone()));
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
