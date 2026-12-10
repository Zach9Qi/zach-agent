//! `src-tauri` 集成测试共享本地 HTTP/SSE Mock 服务器与协议 SSE 构造器。

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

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
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求头失败");
        assert!(n > 0, "客户端在发送完整请求头前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 请求头非 UTF-8");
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
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "客户端在发送完整请求体前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    RecordedHttp {
        request_line,
        headers,
        body,
    }
}

pub async fn spawn_sse_server(responses: Vec<String>) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地监听地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(responses)));

    tokio::spawn(async move {
        loop {
            let next = { queue.lock().await.pop_front() };
            let Some(sse) = next else { break };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let rec = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let req = read_http(&mut socket).await;
                rec.lock().expect("记录锁中毒").push(req);
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = socket.write_all(raw.as_bytes()).await;
            });
        }
    });

    (base_url, recorded)
}

pub fn sse_event(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

pub fn anthropic_sse_text(text: &str) -> String {
    [
        sse_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": "msg_desktop",
                    "model": "claude-sonnet-4-5",
                    "usage": { "input_tokens": 10, "output_tokens": 0 }
                }
            }),
        ),
        sse_event(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "text", "text": "" }
            }),
        ),
        sse_event(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": text }
            }),
        ),
        sse_event(
            "content_block_stop",
            &json!({ "type": "content_block_stop", "index": 0 }),
        ),
        sse_event(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": { "stop_reason": "end_turn" },
                "usage": { "output_tokens": 5 }
            }),
        ),
        sse_event("message_stop", &json!({ "type": "message_stop" })),
    ]
    .concat()
}

pub fn openai_chat_sse_text(model: &str, text: &str) -> String {
    let chunk1 = json!({
        "id": "chatcmpl_1",
        "model": model,
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }]
    });
    let chunk2 = json!({
        "id": "chatcmpl_1",
        "model": model,
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 12, "completion_tokens": 4, "total_tokens": 16 }
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}
