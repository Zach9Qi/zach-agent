//! 通过 `AgentRuntime::with_storage` 注入 `SqliteStorage`：多步工具循环与工具期取消后重启恢复。
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, CancelToken, ContentBlock, CoreError, Message,
    ModelProvider, ModelRequest, ModelStream, ModelStreamEvent, PartialUsage, ProtocolKind, Role,
    RunOutcome, StopReason, Storage, StreamBlockDelta, StreamBlockKind, Tool, ToolCallContext,
    ToolDefinition, ToolOutput, ToolResultContent, TurnRequest,
};
use common::{session, temp_db};
use futures_core::Stream;
use serde_json::json;
use storage_sqlite::SqliteStorage;
use tokio::sync::Notify;

type Events = Vec<ModelStreamEvent>;

struct VecStream(VecDeque<ModelStreamEvent>);

impl Stream for VecStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.pop_front().map(Ok))
    }
}

struct ScriptedProvider {
    steps: Mutex<VecDeque<Events>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    fn new(steps: Vec<Events>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            requests: Mutex::new(Vec::new()),
        })
    }
}

impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        self.requests.lock().unwrap().push(request);
        let events = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .expect("脚本步骤不足");
        Box::pin(async move {
            let stream: ModelStream = Box::pin(VecStream(events.into()));
            Ok(stream)
        })
    }
}

fn usage(input: u64, output: u64) -> PartialUsage {
    PartialUsage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        ..PartialUsage::default()
    }
}

fn tool_step(id: &str, name: &str, args: &str) -> Events {
    vec![
        ModelStreamEvent::MessageStart {
            response_id: None,
            model: Some("mock".to_owned()),
            usage: Some(usage(10, 2)),
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: id.to_owned(),
                name: name.to_owned(),
            },
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(args.to_owned()),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ]
}

fn text_step(text: &str) -> Events {
    vec![
        ModelStreamEvent::MessageStart {
            response_id: None,
            model: Some("mock".to_owned()),
            usage: Some(usage(10, 3)),
        },
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(text.to_owned()),
        },
        ModelStreamEvent::BlockStop { index: 0 },
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        },
        ModelStreamEvent::MessageStop,
    ]
}

/// `echo` 立即回显入参；`hang` 通知已开始后永久挂起，等待取消。
struct TestTool {
    name: &'static str,
    started: Arc<Notify>,
}

impl Tool for TestTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.to_owned(),
            description: format!("测试工具 {}", self.name),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        call: ToolCallContext,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        if self.name == "hang" {
            self.started.notify_one();
            return Box::pin(std::future::pending());
        }
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text(format!("echo:{}", call.arguments))],
            is_error: false,
        })))
    }
}

fn user(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn tool_use_ids(message: &Message) -> Vec<String> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

fn tool_result_ids(message: &Message) -> Vec<(String, bool)> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                is_error,
                ..
            } => Some((tool_use_id.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn runtime_tool_loop_and_tool_cancel_survive_restart() {
    let db = temp_db();
    let started = Arc::new(Notify::new());
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(TestTool {
            name: "echo",
            started: Arc::clone(&started),
        }),
        Arc::new(TestTool {
            name: "hang",
            started: Arc::clone(&started),
        }),
    ];

    {
        let storage = Arc::new(SqliteStorage::open(&db.path).unwrap());
        storage
            .create_session(session("sess_rt", 1, 1))
            .await
            .unwrap();

        // 第 1 轮：两步工具循环后文本收尾。
        let provider = ScriptedProvider::new(vec![
            tool_step("tu_1", "echo", r#"{"n":1}"#),
            tool_step("tu_2", "echo", r#"{"n":2}"#),
            text_step("完成"),
        ]);
        let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
            .with_tools(tools.clone())
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let result = runtime
            .run_turn(
                TurnRequest::new("sess_rt", "mock", vec![user("开始")]),
                CancelSource::new().token(),
            )
            .await
            .unwrap();
        assert_eq!(result.outcome, RunOutcome::Completed);
        assert_eq!(result.steps_completed, 3);
    }

    {
        // 重启后第 2 轮：历史从磁盘加载，工具执行期被取消。
        let storage = Arc::new(SqliteStorage::open(&db.path).unwrap());
        let provider = ScriptedProvider::new(vec![tool_step("tu_3", "hang", "{}")]);
        let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
            .with_tools(tools.clone())
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let source = CancelSource::new();
        let run = runtime.run_turn(
            TurnRequest::new("sess_rt", "mock", vec![user("再来")]),
            source.token(),
        );
        let cancel_after_start = async {
            started.notified().await;
            source.cancel();
        };
        let (result, ()) = tokio::join!(run, cancel_after_start);
        let result = result.unwrap();
        assert_eq!(result.outcome, RunOutcome::Cancelled);

        let first_request = &provider.requests.lock().unwrap()[0];
        assert_eq!(first_request.messages.len(), 7, "6 条历史 + 本轮用户输入");
    }

    let storage = SqliteStorage::open(&db.path).unwrap();
    let loaded = storage.load_messages("sess_rt").await.unwrap();
    let roles: Vec<Role> = loaded.iter().map(|m| m.message.role).collect();
    assert_eq!(
        roles,
        [
            Role::User,
            Role::Assistant,
            Role::Tool,
            Role::Assistant,
            Role::Tool,
            Role::Assistant,
            Role::User,
            Role::Assistant,
            Role::Tool,
        ]
    );
    for (idx, m) in loaded.iter().enumerate() {
        assert_eq!(m.seq, idx as u64, "seq 跨重启连续递增");
        assert_eq!(m.session_id, "sess_rt");
    }
    assert_eq!(tool_use_ids(&loaded[1].message), ["tu_1"]);
    assert_eq!(
        tool_result_ids(&loaded[2].message),
        [("tu_1".to_owned(), false)]
    );
    assert_eq!(tool_use_ids(&loaded[3].message), ["tu_2"]);
    assert_eq!(
        tool_result_ids(&loaded[4].message),
        [("tu_2".to_owned(), false)]
    );
    assert_eq!(
        loaded[5].message.content,
        [ContentBlock::Text {
            text: "完成".to_owned()
        }]
    );
    assert_eq!(tool_use_ids(&loaded[7].message), ["tu_3"]);
    assert_eq!(
        tool_result_ids(&loaded[8].message),
        [("tu_3".to_owned(), true)],
        "取消的工具必须以错误结果配对落盘"
    );

    let record = storage.get_session("sess_rt").await.unwrap().unwrap();
    let newest = loaded.iter().map(|m| m.created_at_ms).max().unwrap();
    assert_eq!(record.updated_at_ms, newest, "updated_at_ms 跟随最新消息批");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_first_batch_waits_for_lock_leaves_no_orphan_message() {
    let db = temp_db();
    let storage = Arc::new(SqliteStorage::open(&db.path).unwrap());
    storage
        .create_session(session("sess_lock", 1, 1))
        .await
        .unwrap();

    let blocker = common::raw_conn(&db.path);
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    {
        // 首批用户输入写入被另一连接的写锁挡住时取消：内核按“未落盘”收尾。
        let provider = ScriptedProvider::new(Vec::new());
        let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
            .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
        let source = CancelSource::new();
        let run = runtime.run_turn(
            TurnRequest::new("sess_lock", "mock", vec![user("第一次")]),
            source.token(),
        );
        let cancel_later = async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            source.cancel();
        };
        let (result, ()) = tokio::join!(run, cancel_later);
        let result = result.unwrap();
        assert_eq!(result.outcome, RunOutcome::Cancelled);
        assert!(result.messages.is_empty());
        assert!(
            provider.requests.lock().unwrap().is_empty(),
            "未进入模型步骤"
        );
    }
    blocker.execute_batch("ROLLBACK").unwrap();
    assert!(
        storage.load_messages("sess_lock").await.unwrap().is_empty(),
        "数据库与 RunOutcome 一致：被取消的首批不得落盘"
    );

    // 用户重发：历史里只有一条用户消息，seq 从 0 开始。
    let provider = ScriptedProvider::new(vec![text_step("好的")]);
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let result = runtime
        .run_turn(
            TurnRequest::new("sess_lock", "mock", vec![user("第一次")]),
            CancelSource::new().token(),
        )
        .await
        .unwrap();
    assert_eq!(result.outcome, RunOutcome::Completed);
    let loaded = SqliteStorage::open(&db.path)
        .unwrap()
        .load_messages("sess_lock")
        .await
        .unwrap();
    let roles: Vec<Role> = loaded.iter().map(|m| m.message.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant]);
    assert_eq!(loaded[0].seq, 0);
}
