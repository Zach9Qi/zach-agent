//! 集成测试共用的记录构造器与原生 SQLite 直连辅助。
#![allow(dead_code, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use agent_core::{
    ContentBlock, ImageSource, Message, ProtocolKind, ReasoningOpaque, Role, SessionRecord,
    StopReason, StoredMessage, TokenUsage, ToolOutput, ToolResultContent, TraceEntry,
    TraceToolRecord,
};
use serde_json::json;

/// 临时目录及其中的数据库文件路径；离开作用域时整个目录被删除。
pub struct TempDb {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
}

pub fn temp_db() -> TempDb {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("zach-agent.db");
    TempDb { _dir: dir, path }
}

pub fn raw_conn(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

pub fn session(id: &str, created_at_ms: i64, updated_at_ms: i64) -> SessionRecord {
    SessionRecord {
        id: id.to_owned(),
        title: format!("会话 {id}"),
        model: Some("claude-test".to_owned()),
        created_at_ms,
        updated_at_ms,
    }
}

pub fn text_message(session_id: &str, seq: u64, text: &str, created_at_ms: i64) -> StoredMessage {
    StoredMessage {
        id: format!("{session_id}:msg:{seq}"),
        session_id: session_id.to_owned(),
        seq,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        },
        created_at_ms,
    }
}

/// 覆盖 Text / Image / ToolUse / ToolResult / Thinking（带协议与 item_id）/ RedactedThinking 的一组消息。
pub fn rich_messages(session_id: &str, first_seq: u64, created_at_ms: i64) -> Vec<StoredMessage> {
    let messages = [
        Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "看看这张图".to_owned(),
                },
                ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: "image/png".to_owned(),
                        data: "iVBORw0KGgoAAAANSUhEUgAKIAsk-AIzaQ+/=".to_owned(),
                    },
                },
                ContentBlock::Image {
                    source: ImageSource::Url {
                        url: "https://example.com/a.png".to_owned(),
                    },
                },
            ],
        },
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "先读文件".to_owned(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "gAAAAABencrypted-sk-not-a-key==".to_owned(),
                        item_id: Some("rs_001".to_owned()),
                    }),
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "EuYBCkQYAiJA-opaque-signature".to_owned(),
                        item_id: None,
                    },
                },
                ContentBlock::ToolUse {
                    id: "tu_1".to_owned(),
                    name: "read_file".to_owned(),
                    input: json!({ "path": "README.md", "limit": 10 }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".to_owned(),
                content: vec![
                    ToolResultContent::Text("# zach-agent".to_owned()),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/jpeg".to_owned(),
                        data: "/9j/4AAQSkZJRgABAQ==".to_owned(),
                    }),
                ],
                is_error: false,
            }],
        },
    ];
    messages
        .into_iter()
        .zip(first_seq..)
        .map(|(message, seq)| StoredMessage {
            id: format!("{session_id}:msg:{seq}"),
            session_id: session_id.to_owned(),
            seq,
            message,
            created_at_ms,
        })
        .collect()
}

pub fn trace(session_id: &str, id: &str, step_index: u32, created_at_ms: i64) -> TraceEntry {
    TraceEntry {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        step_index,
        model: Some("claude-test".to_owned()),
        duration_ms: 1_234,
        stop_reason: Some(StopReason::ToolUse),
        usage: TokenUsage {
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: Some(80),
            cache_creation_tokens: None,
            reasoning_tokens: Some(5),
            total_tokens: Some(120),
        },
        tool_calls: vec![TraceToolRecord {
            tool_use_id: format!("tu_{step_index}"),
            tool_name: "read_file".to_owned(),
            arguments: json!({ "path": "README.md" }),
            output: ToolOutput {
                content: vec![ToolResultContent::Text("ok".to_owned())],
                is_error: false,
            },
            duration_ms: 42,
        }],
        created_at_ms,
    }
}

pub fn assert_storage_err<T: std::fmt::Debug>(result: Result<T, agent_core::CoreError>) {
    match result {
        Err(agent_core::CoreError::Storage { .. }) => {}
        other => panic!("预期 CoreError::Storage，实际：{other:?}"),
    }
}

pub fn assert_invalid_input<T: std::fmt::Debug>(result: Result<T, agent_core::CoreError>) {
    match result {
        Err(agent_core::CoreError::InvalidInput { .. }) => {}
        other => panic!("预期 CoreError::InvalidInput，实际：{other:?}"),
    }
}
