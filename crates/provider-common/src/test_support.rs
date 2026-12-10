//! 仅限测试使用的多协议 HTTP/SSE 本地 Mock 公共夹具（由各 `provider-*` crate 通过 `dev-dependencies` 的 `test-support` feature 启用）。
//!
//! 收口三协议集成测试（`http_stream.rs`、`list_models.rs`）中重复编写的 `MemoryCredentials`、
//! `RecordedRequest`、`read_http_request`、`write_json_response`、`no_proxy_client`、
//! `next_event` 与 `expect_stream_err`（D-005）。

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_core::{
    BoxFuture, CoreError, CredentialStore, ModelStream, ModelStreamEvent, SecretString,
    ignore_cleanup_err,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

/// 内存凭据存储测试替身，记录 `get_secret` 读取次数用于验证短路与防越界读取。
#[derive(Debug)]
pub struct MemoryCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    reads: AtomicUsize,
}

impl MemoryCredentials {
    /// 构造预置单个键值对的凭据存储。
    #[must_use]
    pub fn with_key(key: &str, secret: &str) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(key.to_owned(), SecretString::new(secret));
        Arc::new(Self {
            entries: Mutex::new(map),
            reads: AtomicUsize::new(0),
        })
    }

    /// 构造空凭据存储。
    #[must_use]
    pub fn empty() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            reads: AtomicUsize::new(0),
        })
    }

    /// 返回累计触发 `get_secret` 的次数。
    #[must_use]
    pub fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl CredentialStore for MemoryCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let guard = self.entries.lock().await;
            Ok(guard.get(key).cloned())
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.insert(key.to_owned(), secret);
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.remove(key);
            Ok(())
        })
    }
}

/// 本地 TCP Mock 服务器捕获到的原始 HTTP/1.1 请求。
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub request_line: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// 从本地 TCP 连接读取完整 HTTP/1.1 请求头与按 `Content-Length` 界定的请求体。
pub async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut temp).await.expect("读取客户端请求失败");
        assert!(n > 0, "客户端未发完 HTTP 请求头即关闭连接");
        buf.extend_from_slice(&temp[..n]);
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
        let n = socket.read(&mut temp).await.expect("读取请求体失败");
        assert!(n > 0, "客户端未发完 HTTP 请求体即关闭连接");
        buf.extend_from_slice(&temp[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_length].to_vec())
        .expect("请求体非 UTF-8");
    RecordedRequest {
        request_line,
        headers,
        body,
    }
}

/// 向本地 TCP 连接写出单次 JSON HTTP/1.1 响应并关闭写半部。
pub async fn write_json_response(socket: &mut TcpStream, status: &str, body: &str) {
    let raw = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    ignore_cleanup_err(socket.write_all(raw.as_bytes()).await);
    ignore_cleanup_err(socket.shutdown().await);
}

/// 构造禁用系统代理的测试用 `reqwest::Client`，避免宿主机代理劫持 `127.0.0.1` 回环流量。
#[must_use]
pub fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试用 reqwest::Client 失败")
}

/// 驱动 `ModelStream` 拉取下一条流事件。
pub async fn next_event(stream: &mut ModelStream) -> Option<Result<ModelStreamEvent, CoreError>> {
    poll_fn(|cx| stream.as_mut().poll_next(cx)).await
}

/// 断言建流结果必须失败并返回内部 `CoreError`。
pub fn expect_stream_err(res: Result<ModelStream, CoreError>, msg: &str) -> CoreError {
    match res {
        Ok(_) => panic!("{msg}"),
        Err(err) => err,
    }
}
