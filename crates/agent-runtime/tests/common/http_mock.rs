//! `agent-runtime` 集成测试共享本地 HTTP/SSE Mock 服务器、协议 SSE 构造器与流捕获夹具。

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_runtime::{ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, StreamSink};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use super::CallbackSink;

#[derive(Debug, Clone)]
pub struct RecordedHttp {
    pub request_line: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl RecordedHttp {
    pub fn body_json(&self) -> Value {
        serde_json::from_str(&self.body).expect("HTTP 请求体应为合法 JSON")
    }
}

pub async fn read_http(socket: &mut TcpStream) -> RecordedHttp {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 头失败");
        assert!(n > 0, "客户端提前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 头非 UTF-8");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("缺少请求行").to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 体失败");
        assert!(n > 0, "HTTP 体未发完即关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 体非 UTF-8");
    RecordedHttp {
        request_line,
        headers,
        body,
    }
}

pub enum MockReply {
    Http {
        content_type: &'static str,
        body: String,
        arrived: Option<Arc<Notify>>,
        gate: Option<Arc<Notify>>,
    },
    Raw {
        raw_response: String,
        arrived: Option<Arc<Notify>>,
        gate: Option<Arc<Notify>>,
    },
    Error {
        status: u16,
        body: String,
    },
    /// 发送完 `first_chunk` 后立刻断开连接，模拟流中途断连。
    MidStreamDrop(String),
    /// 发送完 `first_chunk` 后等待信号放行，用于并发重入、取消与 abort 测试。
    GatedSse {
        first_chunk: String,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        tail_chunk: String,
    },
}

impl MockReply {
    pub fn sse(body: impl Into<String>) -> Self {
        Self::Http {
            content_type: "text/event-stream",
            body: body.into(),
            arrived: None,
            gate: None,
        }
    }

    pub fn sse_gated(body: impl Into<String>, gate: Arc<Notify>) -> Self {
        Self::Http {
            content_type: "text/event-stream",
            body: body.into(),
            arrived: None,
            gate: Some(gate),
        }
    }

    pub fn json(body: impl Into<String>) -> Self {
        Self::Http {
            content_type: "application/json",
            body: body.into(),
            arrived: None,
            gate: None,
        }
    }

    pub fn error(status: u16, body: impl Into<String>) -> Self {
        Self::Error {
            status,
            body: body.into(),
        }
    }

    pub fn raw(raw_response: impl Into<String>) -> Self {
        Self::Raw {
            raw_response: raw_response.into(),
            arrived: None,
            gate: None,
        }
    }

    pub fn raw_gated(
        raw_response: impl Into<String>,
        arrived: Option<Arc<Notify>>,
        gate: Option<Arc<Notify>>,
    ) -> Self {
        Self::Raw {
            raw_response: raw_response.into(),
            arrived,
            gate,
        }
    }
}

async fn write_mock_reply(mut socket: TcpStream, reply: MockReply) {
    match reply {
        MockReply::Http {
            content_type,
            body,
            arrived,
            gate,
        } => {
            if let Some(a) = arrived {
                a.notify_one();
            }
            if let Some(g) = gate {
                g.notified().await;
            }
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(raw.as_bytes()).await;
        }
        MockReply::Raw {
            raw_response,
            arrived,
            gate,
        } => {
            if let Some(a) = arrived {
                a.notify_one();
            }
            if let Some(g) = gate {
                g.notified().await;
            }
            let _ = socket.write_all(raw_response.as_bytes()).await;
        }
        MockReply::Error { status, body } => {
            let raw = format!(
                "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(raw.as_bytes()).await;
        }
        MockReply::MidStreamDrop(first_chunk) => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let chunk = format!("{:x}\r\n{first_chunk}\r\n", first_chunk.len());
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(chunk.as_bytes()).await;
            let _ = socket.flush().await;
            drop(socket);
        }
        MockReply::GatedSse {
            first_chunk,
            entered,
            release,
            tail_chunk,
        } => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let first = format!("{:x}\r\n{first_chunk}\r\n", first_chunk.len());
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(first.as_bytes()).await;
            let _ = socket.flush().await;
            entered.notify_one();
            release.notified().await;
            let tail = format!("{:x}\r\n{tail_chunk}\r\n0\r\n\r\n", tail_chunk.len());
            let _ = socket.write_all(tail.as_bytes()).await;
        }
    }
}

pub async fn spawn_http_server(replies: Vec<MockReply>) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地测试端口失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地测试端口地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_srv = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(replies)));

    tokio::spawn(async move {
        loop {
            let next = { queue.lock().await.pop_front() };
            let Some(reply) = next else { break };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_srv);
            tokio::spawn(async move {
                let req = read_http(&mut socket).await;
                rec.lock().expect("锁中毒").push(req);
                write_mock_reply(socket, reply).await;
            });
        }
    });

    (base_url, recorded)
}

pub async fn spawn_sse_server(responses: Vec<String>) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
    spawn_http_server(responses.into_iter().map(MockReply::sse).collect()).await
}

pub fn json_ok_http_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn sse_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

pub fn anthropic_sse_text(text: &str) -> String {
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_a\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        delta = delta
    )
}

pub fn anthropic_sse_tool_use(tool_use_id: &str, tool_name: &str, input: Value) -> String {
    let start = json!({
        "type": "content_block_start",
        "index": 0,
        "content_block": {
            "type": "tool_use",
            "id": tool_use_id,
            "name": tool_name,
            "input": {}
        }
    });
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": {
            "type": "input_json_delta",
            "partial_json": input.to_string()
        }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_u\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":8,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {start}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":4}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        start = start,
        delta = delta
    )
}

pub fn anthropic_sse_thinking_and_text(
    thinking: &str,
    signature: &str,
    redacted_data: &str,
    text: &str,
) -> String {
    let thinking_delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "thinking_delta", "thinking": thinking }
    });
    let signature_delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "signature_delta", "signature": signature }
    });
    let redacted_start = json!({
        "type": "content_block_start",
        "index": 1,
        "content_block": { "type": "redacted_thinking", "data": redacted_data }
    });
    let text_delta = json!({
        "type": "content_block_delta",
        "index": 2,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_think\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":15,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {thinking_delta}\n\n",
            "event: content_block_delta\n",
            "data: {signature_delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: content_block_start\n",
            "data: {redacted_start}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":1}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":2,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {text_delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":2}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":25}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        thinking_delta = thinking_delta,
        signature_delta = signature_delta,
        redacted_start = redacted_start,
        text_delta = text_delta,
    )
}

pub fn openai_chat_sse_text(model: &str, text: &str) -> String {
    let chunk1 = json!({
        "id": "chatcmpl-1",
        "model": model,
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-1",
        "model": model,
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12 }
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}

pub fn openai_responses_sse_text(model: &str, text: &str) -> String {
    let created = json!({
        "type": "response.created",
        "response": { "id": "resp_1", "model": model, "status": "in_progress" }
    });
    let added = json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [] }
    });
    let part = json!({
        "type": "response.content_part.added",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": "" }
    });
    let delta = json!({
        "type": "response.output_text.delta",
        "output_index": 0,
        "content_index": 0,
        "delta": text
    });
    let done = json!({
        "type": "response.content_part.done",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": text }
    });
    let item_done = json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }
    });
    let completed = json!({
        "type": "response.completed",
        "response": {
            "id": "resp_1",
            "model": model,
            "status": "completed",
            "output": [{ "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }],
            "usage": { "input_tokens": 10, "output_tokens": 5, "total_tokens": 15 }
        }
    });
    format!(
        "event: response.created\ndata: {created}\n\n\
         event: response.output_item.added\ndata: {added}\n\n\
         event: response.content_part.added\ndata: {part}\n\n\
         event: response.output_text.delta\ndata: {delta}\n\n\
         event: response.content_part.done\ndata: {done}\n\n\
         event: response.output_item.done\ndata: {item_done}\n\n\
         event: response.completed\ndata: {completed}\n\n"
    )
}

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
