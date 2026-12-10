//! 集成测试：验证 `AgentRuntime` 挂载 `ContextBudgetPlugin` 后，
//! 多轮对话与多步 ReAct 工具循环按窗口裁剪发给模型的请求，且 `Storage` 完整保留未裁剪历史。

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, CancelToken, ContentBlock, CoreError, Message,
    ModelProvider, ModelRequest, ModelStream, ModelStreamEvent, ProtocolKind, Role, RunOutcome,
    SessionRecord, StopReason, Storage, StoredMessage, StreamBlockDelta, StreamBlockKind, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolResultContent, TraceEntry, TurnRequest,
};
use context_budget::{ContextBudgetConfig, ContextBudgetPlugin, estimate_request_tokens};
use futures_core::Stream;
use serde_json::json;

/// 零运行时依赖的极简同步 executor（与 `agent-core` 单测保持一致）。
fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = TaskContext::from_waker(waker);
    let mut pinned = Box::pin(future);
    loop {
        if let Poll::Ready(output) = pinned.as_mut().poll(&mut cx) {
            return output;
        }
        std::thread::yield_now();
    }
}

struct VecStream {
    items: VecDeque<Result<ModelStreamEvent, CoreError>>,
}

impl Stream for VecStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.items.pop_front())
    }
}

struct ScriptedProvider {
    scripts: Mutex<VecDeque<Vec<ModelStreamEvent>>>,
    seen_requests: Arc<Mutex<Vec<ModelRequest>>>,
}

impl ScriptedProvider {
    fn new(scripts: Vec<Vec<ModelStreamEvent>>) -> (Self, Arc<Mutex<Vec<ModelRequest>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                scripts: Mutex::new(scripts.into()),
                seen_requests: Arc::clone(&seen),
            },
            seen,
        )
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
            .expect("seen_requests 锁中毒")
            .push(request);
        let events = self
            .scripts
            .lock()
            .expect("scripts 锁中毒")
            .pop_front()
            .unwrap_or_default();
        let stream: ModelStream = Box::pin(VecStream {
            items: events.into_iter().map(Ok).collect(),
        });
        Box::pin(std::future::ready(Ok(stream)))
    }
}

#[derive(Default)]
struct MemoryStorage {
    sessions: Mutex<HashMap<String, SessionRecord>>,
    messages: Mutex<HashMap<String, Vec<StoredMessage>>>,
    traces: Mutex<HashMap<String, Vec<TraceEntry>>>,
}

impl Storage for MemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        self.sessions
            .lock()
            .expect("sessions 锁中毒")
            .insert(session.id.clone(), session);
        Box::pin(std::future::ready(Ok(())))
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        let found = self
            .sessions
            .lock()
            .expect("sessions 锁中毒")
            .get(session_id)
            .cloned();
        Box::pin(std::future::ready(Ok(found)))
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        let list = self
            .sessions
            .lock()
            .expect("sessions 锁中毒")
            .values()
            .cloned()
            .collect();
        Box::pin(std::future::ready(Ok(list)))
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.messages
            .lock()
            .expect("messages 锁中毒")
            .entry(session_id.to_owned())
            .or_default()
            .extend(messages.iter().cloned());
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        let list = self
            .messages
            .lock()
            .expect("messages 锁中毒")
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        Box::pin(std::future::ready(Ok(list)))
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.traces
            .lock()
            .expect("traces 锁中毒")
            .entry(session_id.to_owned())
            .or_default()
            .extend(entries.iter().cloned());
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        let list = self
            .traces
            .lock()
            .expect("traces 锁中毒")
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        Box::pin(std::future::ready(Ok(list)))
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        let mut guard = self.sessions.lock().expect("sessions 锁中毒");
        let updated = guard.get_mut(session_id).map(|rec| {
            rec.title = title.to_owned();
            rec.clone()
        });
        Box::pin(std::future::ready(Ok(updated)))
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        let mut guard = self.sessions.lock().expect("sessions 锁中毒");
        let updated = guard.get_mut(session_id).map(|rec| {
            rec.workspace_root = workspace_root.map(str::to_owned);
            rec.clone()
        });
        Box::pin(std::future::ready(Ok(updated)))
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        let existed = self
            .sessions
            .lock()
            .expect("sessions 锁中毒")
            .remove(session_id)
            .is_some();
        self.messages
            .lock()
            .expect("messages 锁中毒")
            .remove(session_id);
        self.traces
            .lock()
            .expect("traces 锁中毒")
            .remove(session_id);
        Box::pin(std::future::ready(Ok(existed)))
    }

    fn record_turn_outcome<'a>(
        &'a self,
        _record: &'a agent_core::TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::TurnOutcomeRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_file_snapshots<'a>(
        &'a self,
        _session_id: &'a str,
        _snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        _session_id: &'a str,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn append_compaction<'a>(
        &'a self,
        _record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn load_compactions<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        let mut sessions = self.sessions.lock().expect("sessions 锁中毒");
        let result = match sessions.get_mut(session_id) {
            Some(record) => {
                if let Some(msgs) = self
                    .messages
                    .lock()
                    .expect("messages 锁中毒")
                    .get_mut(session_id)
                {
                    msgs.retain(|m| m.seq < from_seq);
                }
                if let Some(traces) = self
                    .traces
                    .lock()
                    .expect("traces 锁中毒")
                    .get_mut(session_id)
                {
                    traces.retain(|t| t.turn_seq < from_turn_seq);
                }
                Ok(record.clone())
            }
            None => Err(CoreError::InvalidInput {
                message: format!("会话 `{session_id}` 不存在"),
            }),
        };
        Box::pin(std::future::ready(result))
    }
}

struct EchoChunkTool;

impl Tool for EchoChunkTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "read_chunk".into(),
            description: "返回指定编号的数据块".into(),
            input_schema: json!({
                "type": "object",
                "properties": { "chunk": { "type": "string" } },
                "required": ["chunk"]
            }),
            strict: None,
        }
    }

    fn execute(
        &self,
        call: ToolCallContext,
        _cancel: CancelToken,
        _progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let label = call
            .arguments
            .get("chunk")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        // 每个数据块产出一大段可识别内容，触发后续步骤按原子工具组裁剪。
        let body = format!("[{label}] {}", "工作区数据内容片段".repeat(35));
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text(body)],
            is_error: false,
        })))
    }
}

fn tool_call_script(id: &str, chunk: &str) -> Vec<ModelStreamEvent> {
    vec![
        ModelStreamEvent::MessageStart {
            response_id: Some(format!("resp_{id}")),
            model: Some("mock-model".into()),
            usage: None,
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: id.into(),
                name: "read_chunk".into(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(format!(r#"{{"chunk":"{chunk}"}}"#)),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ]
}

fn final_text_script(text: &str) -> Vec<ModelStreamEvent> {
    vec![
        ModelStreamEvent::MessageStart {
            response_id: Some("resp_final".into()),
            model: Some("mock-model".into()),
            usage: None,
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(text.into()),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ]
}

#[test]
fn react_multi_step_prunes_older_tool_groups_while_storage_keeps_full_history() {
    let storage = Arc::new(MemoryStorage::default());
    let (provider, seen_requests) = ScriptedProvider::new(vec![
        tool_call_script("call_step1", "STEP_ONE"),
        tool_call_script("call_step2", "STEP_TWO"),
        final_text_script("最终总结"),
    ]);

    let context = Arc::new(ContextBudgetPlugin::new(ContextBudgetConfig::default()));
    let runtime = AgentRuntime::new(Arc::new(provider))
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>)
        .with_context(context)
        .with_tools(vec![Arc::new(EchoChunkTool)]);

    // 预先写入一轮很长的旧历史对话，测试跨轮 + 末轮多步双重裁剪。
    let old_turn = vec![
        StoredMessage {
            id: "msg_1".into(),
            session_id: "sess_1".into(),
            seq: 1,
            created_at_ms: 1,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: format!("OLD_TURN_USER {}", "旧历史问句".repeat(80)),
                }],
            },
        },
        StoredMessage {
            id: "msg_2".into(),
            session_id: "sess_1".into(),
            seq: 2,
            created_at_ms: 2,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: format!("OLD_TURN_ASST {}", "旧历史回复".repeat(80)),
                }],
            },
        },
    ];
    block_on(storage.append_messages("sess_1", &old_turn)).expect("写入旧历史失败");

    let mut req = TurnRequest::new(
        "sess_1",
        "mock-model",
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "CURRENT_ANCHOR_USER 请分两步读取数据块并总结".into(),
            }],
        }],
    );
    req.system = Some("你是严格遵循工具结果的代码助手".into());
    // 窗口 1200 -> 25% 封顶预留 300 -> 输入预算 900：
    // 足以容纳 [anchor_user + 1 组工具交互]，装不下旧轮次或同时 2 组工具交互。
    req.max_context_tokens = Some(1_200);

    let cancel = CancelSource::new();
    let result = block_on(runtime.run_turn(req, cancel.token())).expect("运行成功");
    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 3);

    let requests = seen_requests.lock().expect("seen_requests 锁中毒");
    assert_eq!(requests.len(), 3);

    // 第 1 步：旧历史轮次应已被裁掉，仅剩当前用户提问。
    assert_eq!(requests[0].messages.len(), 1);
    assert_eq!(requests[0].messages[0].role, Role::User);
    let step0_json = serde_json::to_string(&requests[0].messages).expect("序列化失败");
    assert!(!step0_json.contains("OLD_TURN_USER"));
    assert!(step0_json.contains("CURRENT_ANCHOR_USER"));

    // 第 3 步（2 轮工具调用之后）：anchor_user 必须固定在首条，第 1 组工具交互应整组裁掉，
    // 仅保留最新第 2 组配对的 ToolUse("call_step2") + ToolResult("call_step2")。
    let step2 = &requests[2];
    assert_eq!(step2.messages[0].role, Role::User);
    let step2_json = serde_json::to_string(&step2.messages).expect("序列化失败");
    assert!(step2_json.contains("CURRENT_ANCHOR_USER"));
    assert!(
        !step2_json.contains("call_step1"),
        "旧原子工具组应整组被裁掉"
    );
    assert!(
        step2_json.contains("call_step2"),
        "最新原子工具组应完整保留"
    );
    assert!(step2_json.contains("STEP_TWO"));
    assert!(
        estimate_request_tokens(step2.system.as_deref(), &step2.tools, &step2.messages) <= 900,
        "发往模型的请求必须落在输入预算 900 以内"
    );

    // 关键不变量：Storage 必须完整保留旧轮次 + 全部 2 步工具调用 + 最终回复（共 2 + 1 + 2 + 2 + 1 = 8 条）。
    let persisted = block_on(storage.load_messages("sess_1")).expect("读取持久化历史失败");
    assert_eq!(persisted.len(), 8);
    let persisted_json = serde_json::to_string(&persisted).expect("序列化持久化历史失败");
    assert!(persisted_json.contains("OLD_TURN_USER"));
    assert!(persisted_json.contains("OLD_TURN_ASST"));
    assert!(persisted_json.contains("call_step1"));
    assert!(persisted_json.contains("call_step2"));
    assert!(persisted_json.contains("最终总结"));
}
