//! OpenAI Chat Completions `/v1/models` 模型同步本地 mock HTTP server 集成测试（ADR-0013 第 1 节）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{BoxFuture, CancelSource, CoreError, CredentialStore, SecretString};
use provider_openai_chat::{MAX_MODEL_ID_CHARS, OpenAiChatConfig, OpenAiChatProvider};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

struct MemoryCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    get_count: AtomicUsize,
}

impl MemoryCredentials {
    fn with_key(key: &str, secret: &str) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(key.to_owned(), SecretString::new(secret));
        Arc::new(Self {
            entries: Mutex::new(map),
            get_count: AtomicUsize::new(0),
        })
    }
}

impl CredentialStore for MemoryCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            self.get_count.fetch_add(1, Ordering::SeqCst);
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

#[derive(Debug, Clone)]
struct RecordedRequest {
    request_line: String,
    headers: HashMap<String, String>,
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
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
    let head = std::str::from_utf8(&buf[..header_end]).expect("请求头非 UTF-8");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("缺少请求行").to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    RecordedRequest {
        request_line,
        headers,
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 HTTP 客户端失败")
}

#[tokio::test]
async fn list_models_fetches_and_normalizes_openai_chat_models() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(None::<RecordedRequest>));
    let recorded_srv = Arc::clone(&recorded);

    let too_long = "x".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max = "y".repeat(MAX_MODEL_ID_CHARS);
    let exact_max_expected = exact_max.clone();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut sock).await;
        *recorded_srv.lock().await = Some(req);
        let body = json!({
            "object": "list",
            "data": [
                { "id": "  gpt-4o  ", "object": "model", "owned_by": "openai" },
                { "id": "" },
                { "id": "   " },
                { "id": "bad\tmodel" },
                { "id": too_long },
                { "id": exact_max },
                { "id": "gpt-4o" },
                { "id": "deepseek-chat" }
            ]
        })
        .to_string();
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = sock.write_all(raw.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let creds = MemoryCredentials::with_key("profile:chat-1", "sk-chat-test-12345");
    let cfg = OpenAiChatConfig {
        base_url: format!("http://{addr}/"),
        credential_key: "profile:chat-1".into(),
        ..OpenAiChatConfig::default()
    };
    let provider = OpenAiChatProvider::with_client(cfg, creds, no_proxy_client());
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    server.await.unwrap();

    assert_eq!(
        models,
        vec![
            "gpt-4o".to_owned(),
            exact_max_expected,
            "deepseek-chat".to_owned(),
        ]
    );
    let req = recorded.lock().await.clone().expect("应收到一次请求");
    assert_eq!(req.request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        req.headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        req.headers.get("authorization").map(String::as_str),
        Some("Bearer sk-chat-test-12345")
    );
}

#[tokio::test]
async fn list_models_rejects_oversized_content_length_and_chunked_stream() {
    // 1. Content-Length 超过 2 MiB 直接拒绝。
    let listener_cl = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_cl = listener_cl.local_addr().unwrap();
    let server_cl = tokio::spawn(async move {
        let (mut sock, _) = listener_cl.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            2 * 1024 * 1024 + 5
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let creds_cl = MemoryCredentials::with_key("chat", "sk-chat-cl-big-12345");
    let provider_cl = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr_cl}"),
            credential_key: "chat".into(),
            max_retries: 0,
            ..OpenAiChatConfig::default()
        },
        creds_cl,
        no_proxy_client(),
    );
    let err_cl = provider_cl
        .list_models(CancelSource::new().token())
        .await
        .expect_err("超过 2 MiB 的 Content-Length 必须拒绝");
    server_cl.await.unwrap();
    assert!(matches!(
        err_cl,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));

    // 2. 超过 2 MiB 的 chunked 成功响应体被拒。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(head.as_bytes()).await;
        let chunk = vec![b'z'; 64 * 1024];
        let header = format!("{:x}\r\n", chunk.len());
        for _ in 0..40 {
            if sock.write_all(header.as_bytes()).await.is_err()
                || sock.write_all(&chunk).await.is_err()
                || sock.write_all(b"\r\n").await.is_err()
            {
                break;
            }
        }
        let _ = sock.shutdown().await;
    });

    let creds = MemoryCredentials::with_key("chat", "sk-chat-big-12345");
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "chat".into(),
            max_retries: 0,
            ..OpenAiChatConfig::default()
        },
        creds,
        no_proxy_client(),
    );
    let err = provider
        .list_models(CancelSource::new().token())
        .await
        .expect_err("超过 2 MiB 必须拒绝");
    server.abort();
    assert!(matches!(
        err,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));
}

#[tokio::test]
async fn list_models_bounds_error_body_and_redacts_secret() {
    // 401 超大错误体有界读取且脱敏。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let secret = "gw-chat-secret-8888";
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(head.as_bytes()).await;
        let first = format!("unauthorized token {secret} ");
        let _ = sock
            .write_all(format!("{:x}\r\n{first}\r\n", first.len()).as_bytes())
            .await;
        let pad = vec![b'E'; 4096];
        for _ in 0..6 {
            if sock
                .write_all(format!("{:x}\r\n", pad.len()).as_bytes())
                .await
                .is_err()
                || sock.write_all(&pad).await.is_err()
                || sock.write_all(b"\r\n").await.is_err()
            {
                break;
            }
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.shutdown().await;
    });

    let creds2 = MemoryCredentials::with_key("chat", secret);
    let provider2 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr2}"),
            credential_key: "chat".into(),
            ..OpenAiChatConfig::default()
        },
        creds2,
        no_proxy_client(),
    );
    let err2 = provider2
        .list_models(CancelSource::new().token())
        .await
        .expect_err("401 必须报错");
    server2.abort();
    let rendered = format!("{err2}");
    assert!(!rendered.contains(secret), "错误消息泄漏密钥: {rendered}");
    assert!(rendered.contains("[REDACTED]"));
    assert!(rendered.len() <= 5000);
}

#[tokio::test]
async fn list_models_honors_cancel_and_timeout() {
    let creds_pre = MemoryCredentials::with_key("chat", "sk-chat-cancel-12345");
    let provider_pre = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: "http://127.0.0.1:9".into(),
            credential_key: "chat".into(),
            ..OpenAiChatConfig::default()
        },
        Arc::clone(&creds_pre) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );
    let cancel_pre = CancelSource::new();
    cancel_pre.cancel();
    assert!(matches!(
        provider_pre.list_models(cancel_pre.token()).await,
        Err(CoreError::Cancelled)
    ));
    assert_eq!(creds_pre.get_count.load(Ordering::SeqCst), 0);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let creds_to = MemoryCredentials::with_key("chat", "sk-chat-timeout-12345");
    let provider_to = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "chat".into(),
            max_retries: 0,
            ..OpenAiChatConfig::default()
        },
        creds_to,
        no_proxy_client(),
    );
    let t0 = Instant::now();
    let err = provider_to
        .list_models_with_timeouts(
            CancelSource::new().token(),
            Duration::from_millis(80),
            Duration::from_millis(200),
        )
        .await
        .expect_err("超时必须报错");
    server.abort();
    assert!(matches!(err, CoreError::Provider { .. }));
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn list_models_retries_transient_error_and_aborts_on_retry_after_exceeding_deadline() {
    // 1. 429/503 重试成功。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let server = tokio::spawn(async move {
        let (mut sock1, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock1).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let raw503 = "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let _ = sock1.write_all(raw503.as_bytes()).await;
        let _ = sock1.shutdown().await;

        let (mut sock2, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock2).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = json!({ "object": "list", "data": [{ "id": "deepseek-chat" }] }).to_string();
        let raw200 = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = sock2.write_all(raw200.as_bytes()).await;
        let _ = sock2.shutdown().await;
    });

    let creds = MemoryCredentials::with_key("chat", "sk-chat-retry-12345");
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "chat".into(),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
            ..OpenAiChatConfig::default()
        },
        creds,
        no_proxy_client(),
    );
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .expect("503 重试后应成功");
    server.await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(models, vec!["deepseek-chat"]);

    // 2. Retry-After 超总超时提前终止。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let hits2 = Arc::new(AtomicUsize::new(0));
    let hits2_srv = Arc::clone(&hits2);
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        hits2_srv.fetch_add(1, Ordering::SeqCst);
        let raw429 = "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let _ = sock.write_all(raw429.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let creds2 = MemoryCredentials::with_key("chat", "sk-chat-ra-12345");
    let provider2 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr2}"),
            credential_key: "chat".into(),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        creds2,
        no_proxy_client(),
    );
    let t0 = Instant::now();
    let err = provider2
        .list_models_with_timeouts(
            CancelSource::new().token(),
            Duration::from_secs(5),
            Duration::from_millis(250),
        )
        .await
        .expect_err("Retry-After 超出总超时必须立即终止");
    server2.await.unwrap();
    assert_eq!(hits2.load(Ordering::SeqCst), 1);
    assert!(t0.elapsed() < Duration::from_secs(1));
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref code),
            retryable: true,
            ..
        } if code == "timeout"
    ));
}

#[tokio::test]
async fn list_models_cancels_mid_flight_without_hanging() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let creds = MemoryCredentials::with_key("chat", "sk-chat-mid-cancel-12345");
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "chat".into(),
            max_retries: 0,
            ..OpenAiChatConfig::default()
        },
        creds,
        no_proxy_client(),
    );
    let cancel = CancelSource::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        trigger.cancel();
    });
    let t0 = Instant::now();
    let err = provider
        .list_models(cancel.token())
        .await
        .expect_err("途中取消必须返回 Cancelled");
    server.abort();
    assert!(matches!(err, CoreError::Cancelled));
    assert!(t0.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn list_models_does_not_retry_501_or_505_and_extracts_numeric_error_code() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let cases = [
            (
                "501 Not Implemented",
                r#"{"error":{"code":5011,"type":"not_implemented","message":"models not supported"}}"#,
            ),
            (
                "505 HTTP Version Not Supported",
                r#"{"error":{"type":"version_not_supported","message":"bad version"}}"#,
            ),
        ];
        for (status, body) in cases {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let raw = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(raw.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "chat".into(),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("chat", "sk-chat-501-models"),
        no_proxy_client(),
    );

    let err_501 = provider
        .list_models(CancelSource::new().token())
        .await
        .expect_err("501 必须立即报错");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 501 不得重试");
    match err_501 {
        CoreError::Provider {
            code,
            retryable,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("5011"));
            assert!(!retryable);
            assert_eq!(status_code, Some(501));
        }
        other => panic!("预期 Provider(501)，实际：{other:?}"),
    }

    let err_505 = provider
        .list_models(CancelSource::new().token())
        .await
        .expect_err("505 必须立即报错");
    assert_eq!(hits.load(Ordering::SeqCst), 2, "HTTP 505 不得重试");
    assert!(matches!(
        err_505,
        CoreError::Provider {
            retryable: false,
            status_code: Some(505),
            ..
        }
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn list_models_applies_api_path_prefix() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let cases = [
        ("", "GET /models HTTP/1.1"),
        ("/v1", "GET /v1/models HTTP/1.1"),
        ("/v4", "GET /v4/models HTTP/1.1"),
    ];

    let server = tokio::spawn(async move {
        let body = json!({ "object": "list", "data": [{ "id": "deepseek-chat" }] }).to_string();
        for _ in 0..cases.len() {
            let (mut sock, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut sock).await;
            recorded_srv.lock().await.push(req);
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(raw.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    for (prefix, _) in cases {
        let provider = OpenAiChatProvider::with_client(
            OpenAiChatConfig {
                base_url: format!("http://{addr}"),
                api_path_prefix: prefix.to_owned(),
                credential_key: "chat".into(),
                ..OpenAiChatConfig::default()
            },
            MemoryCredentials::with_key("chat", "sk-prefix-models"),
            no_proxy_client(),
        );
        let models = provider
            .list_models(CancelSource::new().token())
            .await
            .expect("带路径前缀拉取模型应成功");
        assert_eq!(models, vec!["deepseek-chat"]);
    }

    server.await.unwrap();

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), cases.len());
    for ((_, expected_line), req) in cases.iter().zip(reqs.iter()) {
        assert_eq!(req.request_line, *expected_line);
    }
}
