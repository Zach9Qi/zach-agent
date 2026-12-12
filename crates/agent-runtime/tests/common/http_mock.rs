//! `agent-runtime` 集成测试共享夹具：透传 `provider_common::test_support` 通用 HTTP/SSE Mock，
//! 并保留本层专有的 `ChatRuntime` 流事件捕获器（`CapturedStream` / `capture_channel` / `collect_text`）。

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_runtime::{ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, StreamSink};
use tokio::sync::Notify;

pub use provider_common::test_support::{
    MockReply, RecordedHttp, anthropic_sse_text, anthropic_sse_thinking_and_text,
    anthropic_sse_tool_use, json_ok_http_response, openai_chat_sse_text, openai_responses_sse_text,
    spawn_http_server, spawn_sse_server, sse_event,
};

use super::CallbackSink;

pub struct CapturedStream {
    pub envelopes: Arc<Mutex<Vec<ChatStreamEnvelope>>>,
    pub raw_jsons: Arc<Mutex<Vec<String>>>,
    approval_notify: Arc<Notify>,
    finished: Arc<Notify>,
    pub lock_active_at_finish: Arc<AtomicBool>,
}

impl CapturedStream {
    pub fn snapshot(&self) -> Vec<ChatStreamEnvelope> {
        self.envelopes.lock().expect("捕获信封锁中毒").clone()
    }

    pub async fn wait_for_approval(&self, expected_count: usize) -> ChatStreamEnvelope {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.approval_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let guard = self.envelopes.lock().expect("捕获信封锁中毒");
                let approvals: Vec<&ChatStreamEnvelope> = guard
                    .iter()
                    .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
                    .collect();
                if approvals.len() >= expected_count {
                    return approvals[expected_count - 1].clone();
                }
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("等待 approval_requested 事件超时");
        }
    }

    pub async fn wait_finished(&self) -> Vec<ChatStreamEnvelope> {
        self.wait_finished_with_timeout(Duration::from_secs(10))
            .await
    }

    pub async fn wait_finished_with_timeout(&self, timeout: Duration) -> Vec<ChatStreamEnvelope> {
        let notified = self.finished.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let already_done = self
            .envelopes
            .lock()
            .expect("读取捕获信封锁中毒")
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }));
        if !already_done {
            tokio::time::timeout(timeout, notified)
                .await
                .expect("等待 run_finished 超时");
        }
        self.snapshot()
    }
}

pub fn capture_channel(
    runtime: Option<Arc<ChatRuntime>>,
) -> (Arc<dyn StreamSink>, Arc<CapturedStream>) {
    let cap = Arc::new(CapturedStream {
        envelopes: Arc::new(Mutex::new(Vec::new())),
        raw_jsons: Arc::new(Mutex::new(Vec::new())),
        approval_notify: Arc::new(Notify::new()),
        finished: Arc::new(Notify::new()),
        lock_active_at_finish: Arc::new(AtomicBool::new(false)),
    });
    let cap_cb = Arc::clone(&cap);
    let sink: Arc<dyn StreamSink> = Arc::new(CallbackSink(move |parsed: ChatStreamEnvelope| {
        let raw = serde_json::to_string(&parsed).expect("序列化流信封失败");
        let is_approval = matches!(parsed.event, ChatStreamEvent::ApprovalRequested { .. });
        let is_finish = matches!(parsed.event, ChatStreamEvent::RunFinished { .. });
        if is_finish
            && let Some(rt) = &runtime
            && rt.is_session_active(&parsed.session_id)
        {
            cap_cb.lock_active_at_finish.store(true, Ordering::SeqCst);
        }
        cap_cb.raw_jsons.lock().expect("捕获原始流锁中毒").push(raw);
        cap_cb
            .envelopes
            .lock()
            .expect("捕获信封锁中毒")
            .push(parsed);
        if is_approval {
            cap_cb.approval_notify.notify_waiters();
        }
        if is_finish {
            cap_cb.finished.notify_waiters();
        }
        Ok(())
    }));
    (sink, cap)
}

pub fn collect_text(events: &[ChatStreamEnvelope]) -> String {
    let mut out = String::new();
    for env in events {
        if let ChatStreamEvent::TextDelta { delta, .. } = &env.event {
            out.push_str(delta);
        }
    }
    out
}
