use agent_core::{
    ContentBlock, Message, Role, SessionRecord, StopReason, StoredMessage, TokenUsage, ToolOutput,
    ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
};
use serde_json::{Value, json};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::webview::InvokeRequest;

use crate::common::TempDir;

pub(super) fn temp_config_dir(tag: &str) -> TempDir {
    TempDir::created("ipc-contract", tag, None)
}

pub(super) fn local_origin() -> tauri::Url {
    if cfg!(any(windows, target_os = "android")) {
        "http://tauri.localhost/"
    } else {
        "tauri://localhost/"
    }
    .parse()
    .expect("本地测试 Origin 应合法")
}

pub(super) fn remote_origin() -> tauri::Url {
    "https://evil.example.com/"
        .parse()
        .expect("远端测试 Origin 应合法")
}

pub(super) fn make_invoke(cmd: &str, origin: tauri::Url, body: Value) -> InvokeRequest {
    InvokeRequest {
        cmd: cmd.to_owned(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: origin,
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: tauri::test::INVOKE_KEY.to_owned(),
    }
}

pub(super) fn sorted_keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("期望 JSON 对象")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

pub(super) fn golden_fixture() -> Value {
    const GOLDEN_RAW: &str = include_str!("../../../src/test/fixtures/session-ipc-golden.json");
    serde_json::from_str(GOLDEN_RAW).expect("黄金 DTO JSON 必须合法")
}

pub(super) fn stored(id: &str, seq: u64, role: Role, content: Vec<ContentBlock>) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: "sess-golden-3".into(),
        seq,
        message: Message { role, content },
        created_at_ms: 1_733_200_000_000 + i64::try_from(seq).unwrap_or_default(),
    }
}

pub(super) fn text_output(text: &str, is_error: bool) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text.into())],
        is_error,
        display_text: None,
    }
}

pub(super) struct TraceSpec<'a> {
    pub(super) run: &'a str,
    pub(super) turn: u64,
    pub(super) step: u32,
    pub(super) status: TraceStepStatus,
    pub(super) stop: Option<StopReason>,
    pub(super) tool_use_ids: &'a [&'a str],
    pub(super) created: i64,
}

pub(super) fn trace_from(spec: &TraceSpec<'_>) -> TraceEntry {
    TraceEntry {
        id: format!("{}:step:{}", spec.run, spec.step),
        session_id: "sess-golden-3".into(),
        run_id: spec.run.into(),
        turn_seq: spec.turn,
        step_index: spec.step,
        status: spec.status,
        error: (spec.status == TraceStepStatus::Failed).then(|| "boom".to_owned()),
        request_model: None,
        model: None,
        duration_ms: 1,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: spec.stop.clone(),
        usage: TokenUsage::default(),
        tool_calls: spec
            .tool_use_ids
            .iter()
            .map(|id| TraceToolRecord {
                tool_use_id: (*id).into(),
                tool_name: "read_file".into(),
                arguments: json!({}),
                output: text_output("x", spec.status == TraceStepStatus::Failed),
                duration_ms: 1,
                status: if spec.status == TraceStepStatus::Failed {
                    TraceToolStatus::Error
                } else {
                    TraceToolStatus::Completed
                },
            })
            .collect(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        context_fingerprint: None,
        cost_micro_usd: None,
        created_at_ms: spec.created,
    }
}

pub(super) fn plain_session() -> SessionRecord {
    SessionRecord {
        id: "sess-golden-3".into(),
        title: "t".into(),
        model: None,
        workspace_root: None,
        created_at_ms: 0,
        updated_at_ms: 0,
        approval_mode: Default::default(),
    }
}

pub(super) fn user_q(id: &str, seq: u64) -> StoredMessage {
    stored(
        id,
        seq,
        Role::User,
        vec![ContentBlock::Text { text: "q".into() }],
    )
}

/// B 运行的 Assistant：推理“B思考” + 工具 tu_b；配套 Tool 结果。
pub(super) fn retry_messages_with_reasoning(seq: u64) -> Vec<StoredMessage> {
    vec![
        stored(
            "b-assistant",
            seq,
            Role::Assistant,
            vec![
                ContentBlock::Thinking {
                    text: "B思考".into(),
                    opaque: None,
                },
                ContentBlock::ToolUse {
                    id: "tu_b".into(),
                    name: "read_file".into(),
                    input: json!({}),
                },
            ],
        ),
        stored(
            "b-tool",
            seq + 1,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu_b".into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
    ]
}

pub(super) fn assert_no_json_null(value: &Value, path: &str) {
    match value {
        Value::Null => panic!("禁止序列化为 JSON null（路径：{path}）"),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                assert_no_json_null(item, &format!("{path}[{idx}]"));
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                assert_no_json_null(item, &format!("{path}.{key}"));
            }
        }
        Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

pub(super) fn assert_no_empty_usage_object(value: &Value, path: &str) {
    match value {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                assert_no_empty_usage_object(item, &format!("{path}[{idx}]"));
            }
        }
        Value::Object(map) => {
            if let Some(Value::Object(usage_map)) = map.get("usage") {
                assert!(
                    !usage_map.is_empty(),
                    "禁止序列化为空对象 \"usage\": {{}}（路径：{path}.usage）"
                );
            }
            for (key, item) in map {
                assert_no_empty_usage_object(item, &format!("{path}.{key}"));
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
