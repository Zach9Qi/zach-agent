#![cfg(test)]

use std::sync::{Arc, Mutex};

use agent_core::{ToolOutputChannel, ToolOutputDelta, ToolProgress};
use serde_json::json;
use terminal_pty::{DEFAULT_READ_LINES, MAX_READ_LINES};
use tokio::sync::mpsc;

use super::spawn_delta_forwarder;
use crate::aux_tools::{TerminalsAction, parse_terminals_args};
use crate::output::MAX_STREAM_CAPTURE_BYTES;

#[tokio::test]
async fn delta_forwarder_preserves_safe_sgr_and_latches_capture_cap() {
    let recorded: Arc<Mutex<Vec<ToolOutputDelta>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let progress = ToolProgress::from_fn(move |delta| {
        sink.lock().expect("delta lock").push(delta);
    });

    let (tx, rx) = mpsc::channel(16);
    let handle = spawn_delta_forwarder(rx, progress);

    tx.send("\x1b[32mok\x1b[0m\n".to_owned()).await.unwrap();
    tx.send("x".repeat(MAX_STREAM_CAPTURE_BYTES - 12))
        .await
        .unwrap();
    // 剩余 1 字节时发入带 SGR 与中文的块，必须完整锁死上限并立即关闭接收端，后续块不再发出。
    let _ = tx.send("\x1b[31m中\x1b[0m".to_owned()).await;
    let _ = tx.send("after-cap".to_owned()).await;
    drop(tx);
    handle.await.expect("转发任务应正常退出");

    let list = recorded.lock().expect("delta lock").clone();
    assert!(list.iter().all(|d| d.channel == ToolOutputChannel::Stdout));
    let merged: String = list.into_iter().map(|d| d.text).collect();
    assert!(merged.starts_with("\x1b[32mok\x1b[0m\n"));
    assert!(merged.len() <= MAX_STREAM_CAPTURE_BYTES);
    assert!(!merged.contains("after-cap"), "达上限后后续块不得插队");
    assert!(!merged.ends_with('\x1b'));
}

#[test]
fn parse_terminals_args_validates_bounds_unknown_keys_and_clamps_max_lines() {
    assert_eq!(
        parse_terminals_args(&json!({})).expect("空对象应进入列举态"),
        TerminalsAction::List
    );
    assert_eq!(
        parse_terminals_args(&json!({ "id": "term_1" })).expect("默认行数"),
        TerminalsAction::Read {
            id: "term_1".to_owned(),
            lines: DEFAULT_READ_LINES,
        }
    );
    assert_eq!(
        parse_terminals_args(&json!({ "id": "term_1", "lines": 9999 })).expect("超大行数应钳位"),
        TerminalsAction::Read {
            id: "term_1".to_owned(),
            lines: MAX_READ_LINES,
        }
    );
    for bad in [
        json!("not-object"),
        json!({ "lines": 10 }),
        json!({ "id": "   " }),
        json!({ "id": "term 1" }),
        json!({ "id": "term_1", "lines": 0 }),
        json!({ "id": "term_1", "lines": -5 }),
        json!({ "id": "term_1", "lines": 1.5 }),
        json!({ "id": "term_1", "lines": "80" }),
        json!({ "id": "term_1", "extra": true }),
    ] {
        assert!(
            parse_terminals_args(&bad).is_err(),
            "非法入参必须拒绝：{bad}"
        );
    }
}
