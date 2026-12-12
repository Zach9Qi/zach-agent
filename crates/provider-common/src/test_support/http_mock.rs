//! 统一本地 HTTP/SSE Mock 服务器与请求读取/响应写出辅助。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use agent_core::ignore_cleanup_err;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// 本地 TCP Mock 服务器捕获到的原始 HTTP/1.1 请求。
#[derive(Debug, Clone)]
pub struct RecordedHttp {
    pub request_line: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// 与 `provider-*` 集成测试既有命名的兼容别名。
pub type RecordedRequest = RecordedHttp;

impl RecordedHttp {
    /// 将请求体解析为 JSON，供断言请求荷载使用。
    #[must_use]
    pub fn body_json(&self) -> Value {
        serde_json::from_str(&self.body).expect("HTTP 请求体应为合法 JSON")
    }
}

/// 从本地 TCP 连接读取完整 HTTP/1.1 请求头与按 `Content-Length` 界定的请求体。
pub async fn read_http(socket: &mut TcpStream) -> RecordedHttp {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 头失败");
        assert!(n > 0, "客户端未发完 HTTP 请求头即关闭连接");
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
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    while buf.len() - header_end < content_length {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "客户端未发完 HTTP 请求体即关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_length].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    RecordedHttp {
        request_line,
        headers,
        body,
    }
}

/// 既有 `read_http_request` 命名的别名。
pub use read_http as read_http_request;

/// 向本地 TCP 连接写出单次 JSON HTTP/1.1 响应并关闭写半部。
pub async fn write_json_response(socket: &mut TcpStream, status: &str, body: &str) {
    let raw = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    ignore_cleanup_err(socket.write_all(raw.as_bytes()).await);
    ignore_cleanup_err(socket.shutdown().await);
}

/// 构造 `200 OK` JSON HTTP/1.1 原始响应文本。
#[must_use]
pub fn json_ok_http_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// 构造禁用系统代理的测试用 `reqwest::Client`，避免宿主机代理劫持 `127.0.0.1` 回环流量。
#[must_use]
pub fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试用 reqwest::Client 失败")
}

/// 本地 HTTP/SSE Mock 响应剧本。
#[derive(Debug)]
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
    /// 按固定字节步长分片写出响应体，用于验证多字节 UTF-8 跨分片解码。
    ChunkedBytes {
        content_type: &'static str,
        body: Vec<u8>,
        chunk_size: usize,
    },
    /// 读完请求后挂起直到客户端断开（用于测试等待响应头阶段取消与连接释放）。
    HangUntilDrop {
        arrived: Option<Arc<Notify>>,
        disconnected: Option<Arc<Notify>>,
    },
}

impl MockReply {
    #[must_use]
    pub fn sse(body: impl Into<String>) -> Self {
        Self::Http {
            content_type: "text/event-stream",
            body: body.into(),
            arrived: None,
            gate: None,
        }
    }

    #[must_use]
    pub fn sse_gated(body: impl Into<String>, gate: Arc<Notify>) -> Self {
        Self::Http {
            content_type: "text/event-stream",
            body: body.into(),
            arrived: None,
            gate: Some(gate),
        }
    }

    #[must_use]
    pub fn json(body: impl Into<String>) -> Self {
        Self::Http {
            content_type: "application/json",
            body: body.into(),
            arrived: None,
            gate: None,
        }
    }

    #[must_use]
    pub fn error(status: u16, body: impl Into<String>) -> Self {
        Self::Error {
            status,
            body: body.into(),
        }
    }

    #[must_use]
    pub fn raw(raw_response: impl Into<String>) -> Self {
        Self::Raw {
            raw_response: raw_response.into(),
            arrived: None,
            gate: None,
        }
    }

    #[must_use]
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
            ignore_cleanup_err(socket.write_all(raw.as_bytes()).await);
            ignore_cleanup_err(socket.shutdown().await);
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
            ignore_cleanup_err(socket.write_all(raw_response.as_bytes()).await);
            ignore_cleanup_err(socket.shutdown().await);
        }
        MockReply::Error { status, body } => {
            let raw = format!(
                "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            ignore_cleanup_err(socket.write_all(raw.as_bytes()).await);
            ignore_cleanup_err(socket.shutdown().await);
        }
        MockReply::MidStreamDrop(first_chunk) => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let chunk = format!("{:x}\r\n{first_chunk}\r\n", first_chunk.len());
            ignore_cleanup_err(socket.write_all(head.as_bytes()).await);
            ignore_cleanup_err(socket.write_all(chunk.as_bytes()).await);
            ignore_cleanup_err(socket.flush().await);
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
            ignore_cleanup_err(socket.write_all(head.as_bytes()).await);
            ignore_cleanup_err(socket.write_all(first.as_bytes()).await);
            ignore_cleanup_err(socket.flush().await);
            entered.notify_one();
            release.notified().await;
            let tail = format!("{:x}\r\n{tail_chunk}\r\n0\r\n\r\n", tail_chunk.len());
            ignore_cleanup_err(socket.write_all(tail.as_bytes()).await);
            ignore_cleanup_err(socket.shutdown().await);
        }
        MockReply::ChunkedBytes {
            content_type,
            body,
            chunk_size,
        } => {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
            );
            ignore_cleanup_err(socket.write_all(header.as_bytes()).await);
            ignore_cleanup_err(socket.flush().await);
            for chunk in body.chunks(chunk_size.max(1)) {
                ignore_cleanup_err(socket.write_all(chunk).await);
                ignore_cleanup_err(socket.flush().await);
            }
            ignore_cleanup_err(socket.shutdown().await);
        }
        MockReply::HangUntilDrop {
            arrived,
            disconnected,
        } => {
            if let Some(a) = arrived {
                a.notify_one();
            }
            let mut sink = [0u8; 16];
            ignore_cleanup_err(socket.read(&mut sink).await);
            if let Some(d) = disconnected {
                d.notify_one();
            }
        }
    }
}

/// 启动按队列顺序回复的本地 HTTP Mock 服务器，返回 `(base_url, recorded_requests)`。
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
                rec.lock().expect("记录锁中毒").push(req);
                write_mock_reply(socket, reply).await;
            });
        }
    });

    (base_url, recorded)
}

/// 启动只返回 200 SSE 响应队列的本地 Mock 服务器。
pub async fn spawn_sse_server(responses: Vec<String>) -> (String, Arc<Mutex<Vec<RecordedHttp>>>) {
    spawn_http_server(responses.into_iter().map(MockReply::sse).collect()).await
}
