//! Anthropic `/v1/models` 模型同步本地 mock HTTP server 集成测试（ADR-0013 第 1 节）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{BoxFuture, CancelSource, CoreError, CredentialStore, SecretString};
use provider_anthropic::{
    ANTHROPIC_VERSION, AnthropicConfig, AnthropicProvider, AuthMode, MAX_MODEL_ID_CHARS,
};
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

async fn write_json_response(socket: &mut TcpStream, status: &str, body: &str) {
    let raw = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(raw.as_bytes()).await;
    let _ = socket.shutdown().await;
}

#[tokio::test]
async fn list_models_paginates_percent_encodes_cursor_and_normalizes_ids() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let too_long_id = "m".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max_id = "n".repeat(MAX_MODEL_ID_CHARS);
    let exact_max_expected = exact_max_id.clone();

    let server = tokio::spawn(async move {
        // 第 1 页：含首尾空白、重复、控制字符、超长 ID、未知字段，以及含特殊字符的游标 last_id。
        let (mut sock1, _) = listener.accept().await.unwrap();
        let req1 = read_http_request(&mut sock1).await;
        recorded_srv.lock().await.push(req1);
        let page1 = json!({
            "data": [
                { "id": "  claude-sonnet-4-5  ", "display_name": "Claude Sonnet", "extra_field": 1 },
                { "id": "" },
                { "id": "   " },
                { "id": "bad\nmodel" },
                { "id": too_long_id },
                { "id": exact_max_id },
                { "id": "claude-sonnet-4-5" }
            ],
            "has_more": true,
            "first_id": "claude-sonnet-4-5",
            "last_id": "cur/1+2?a=b&c=3"
        })
        .to_string();
        write_json_response(&mut sock1, "200 OK", &page1).await;

        // 第 2 页：验证 after_id 经 RFC 3986 percent-encoding 传输。
        let (mut sock2, _) = listener.accept().await.unwrap();
        let req2 = read_http_request(&mut sock2).await;
        recorded_srv.lock().await.push(req2);
        let page2 = json!({
            "data": [
                { "id": "claude-opus-4-1" },
                { "id": "claude-sonnet-4-5" }
            ],
            "has_more": false,
            "last_id": "claude-opus-4-1"
        })
        .to_string();
        write_json_response(&mut sock2, "200 OK", &page2).await;
    });

    let creds = MemoryCredentials::with_key("profile:ant-1", "sk-ant-list-test-12345");
    let cfg = AnthropicConfig {
        base_url: format!("http://{addr}/"),
        credential_key: "profile:ant-1".into(),
        auth_mode: AuthMode::Bearer,
        ..AnthropicConfig::default()
    };
    let provider = AnthropicProvider::with_client(cfg, creds, no_proxy_client());

    let cancel = CancelSource::new();
    let models = provider.list_models(cancel.token()).await.unwrap();
    server.await.unwrap();

    assert_eq!(
        models,
        vec![
            "claude-sonnet-4-5".to_owned(),
            exact_max_expected,
            "claude-opus-4-1".to_owned(),
        ]
    );

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "GET /v1/models?limit=100 HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        reqs[0].headers.get("anthropic-version").map(String::as_str),
        Some(ANTHROPIC_VERSION)
    );
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-ant-list-test-12345")
    );
    assert_eq!(
        reqs[1].request_line,
        "GET /v1/models?limit=100&after_id=cur%2F1%2B2%3Fa%3Db%26c%3D3 HTTP/1.1"
    );
}

#[tokio::test]
async fn list_models_breaks_on_multi_page_cursor_cycle_and_blank_cursor() {
    // 场景 1：A -> B -> A 循环游标在第 3 页立即停翻，绝不拉满 20 页。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let responses = [
            json!({ "data": [{"id": "m1"}], "has_more": true, "last_id": "cur-A" }).to_string(),
            json!({ "data": [{"id": "m2"}], "has_more": true, "last_id": "cur-B" }).to_string(),
            json!({ "data": [{"id": "m3"}], "has_more": true, "last_id": "cur-A" }).to_string(),
        ];
        for body in responses {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            write_json_response(&mut sock, "200 OK", &body).await;
        }
    });

    let creds = MemoryCredentials::with_key("ant", "sk-ant-cycle-12345");
    let cfg = AnthropicConfig {
        base_url: format!("http://{addr}"),
        credential_key: "ant".into(),
        ..AnthropicConfig::default()
    };
    let provider = AnthropicProvider::with_client(cfg, creds, no_proxy_client());
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    server.await.unwrap();

    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert_eq!(models, vec!["m1", "m2", "m3"]);

    // 场景 2：has_more=true 但 last_id 为空白时停翻。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let body = json!({ "data": [{"id": "m-only"}], "has_more": true, "last_id": "   " });
        write_json_response(&mut sock, "200 OK", &body.to_string()).await;
    });
    let creds2 = MemoryCredentials::with_key("ant", "sk-ant-blank-12345");
    let cfg2 = AnthropicConfig {
        base_url: format!("http://{addr2}"),
        credential_key: "ant".into(),
        ..AnthropicConfig::default()
    };
    let provider2 = AnthropicProvider::with_client(cfg2, creds2, no_proxy_client());
    let models2 = provider2
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    server2.await.unwrap();
    assert_eq!(models2, vec!["m-only"]);
}

#[tokio::test]
async fn list_models_caps_pagination_at_twenty_pages() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        for i in 0..25usize {
            let Ok(Ok((mut sock, _))) =
                tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
            else {
                break;
            };
            let _ = read_http_request(&mut sock).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = json!({
                "data": [{ "id": format!("model-{i}") }],
                "has_more": true,
                "last_id": format!("cursor-{i}")
            })
            .to_string();
            write_json_response(&mut sock, "200 OK", &body).await;
        }
    });

    let creds = MemoryCredentials::with_key("ant", "sk-ant-pages-12345");
    let cfg = AnthropicConfig {
        base_url: format!("http://{addr}"),
        credential_key: "ant".into(),
        ..AnthropicConfig::default()
    };
    let provider = AnthropicProvider::with_client(cfg, creds, no_proxy_client());
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    server.abort();

    assert_eq!(hits.load(Ordering::SeqCst), 20);
    assert_eq!(models.len(), 20);
    assert_eq!(models[0], "model-0");
    assert_eq!(models[19], "model-19");
}

#[tokio::test]
async fn list_models_rejects_oversized_content_length_and_chunked_stream() {
    // 1. Content-Length 超过 2 MiB 直接拒绝。
    let listener1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = listener1.local_addr().unwrap();
    let server1 = tokio::spawn(async move {
        let (mut sock, _) = listener1.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            2 * 1024 * 1024 + 1
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let creds1 = MemoryCredentials::with_key("ant", "sk-ant-size-12345");
    let provider1 = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr1}"),
            credential_key: "ant".into(),
            max_retries: 0,
            ..AnthropicConfig::default()
        },
        creds1,
        no_proxy_client(),
    );
    let err1 = provider1
        .list_models(CancelSource::new().token())
        .await
        .expect_err("超过 2 MiB 的 Content-Length 必须拒绝");
    server1.await.unwrap();
    assert!(matches!(
        err1,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));

    // 2. 无 Content-Length 的 chunked 流累计超过 2 MiB 截断报错。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(head.as_bytes()).await;
        let chunk_payload = vec![b'a'; 64 * 1024];
        let chunk_header = format!("{:x}\r\n", chunk_payload.len());
        for _ in 0..40 {
            if sock.write_all(chunk_header.as_bytes()).await.is_err() {
                break;
            }
            if sock.write_all(&chunk_payload).await.is_err() {
                break;
            }
            if sock.write_all(b"\r\n").await.is_err() {
                break;
            }
        }
        let _ = sock.shutdown().await;
    });

    let creds2 = MemoryCredentials::with_key("ant", "sk-ant-stream-size-12345");
    let provider2 = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr2}"),
            credential_key: "ant".into(),
            max_retries: 0,
            ..AnthropicConfig::default()
        },
        creds2,
        no_proxy_client(),
    );
    let err2 = provider2
        .list_models(CancelSource::new().token())
        .await
        .expect_err("流式超过 2 MiB 必须拒绝");
    server2.abort();
    assert!(matches!(
        err2,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));
}

#[tokio::test]
async fn list_models_bounds_error_body_and_redacts_secret() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "gw-custom-ant-secret-9999";

    let server = tokio::spawn(async move {
        // 第 1 个请求：401 带超大非 JSON 错误体且头部回显密钥，验证 4096 B 有界读取与脱敏、不重试。
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        let head = "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(head.as_bytes()).await;
        let first_chunk = format!("invalid secret {secret} ");
        let _ = sock
            .write_all(format!("{:x}\r\n{first_chunk}\r\n", first_chunk.len()).as_bytes())
            .await;
        let filler = vec![b'X'; 4096];
        for _ in 0..8 {
            if sock
                .write_all(format!("{:x}\r\n", filler.len()).as_bytes())
                .await
                .is_err()
            {
                break;
            }
            if sock.write_all(&filler).await.is_err() {
                break;
            }
            if sock.write_all(b"\r\n").await.is_err() {
                break;
            }
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.shutdown().await;
    });

    let creds = MemoryCredentials::with_key("ant", secret);
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "ant".into(),
            ..AnthropicConfig::default()
        },
        creds,
        no_proxy_client(),
    );
    let err = provider
        .list_models(CancelSource::new().token())
        .await
        .expect_err("401 必须返回错误");
    server.abort();

    let rendered = format!("{err}");
    assert!(!rendered.contains(secret), "错误消息泄漏密钥: {rendered}");
    assert!(rendered.contains("[REDACTED]"));
    assert!(
        rendered.len() <= 5000,
        "超大错误体未被 4096 B 有界截断，长度={}",
        rendered.len()
    );
    assert!(matches!(
        err,
        CoreError::Provider {
            status_code: Some(401),
            retryable: false,
            ..
        }
    ));
}

#[tokio::test]
async fn list_models_retries_transient_error_and_aborts_on_retry_after_exceeding_deadline() {
    // 1. 429 瞬时限流后重试成功（且 503 同样可重试）。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut sock1, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock1).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let raw429 = "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let _ = sock1.write_all(raw429.as_bytes()).await;
        let _ = sock1.shutdown().await;

        let (mut sock2, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock2).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = json!({
            "data": [{ "id": "claude-sonnet-4-5" }],
            "has_more": false,
            "last_id": "claude-sonnet-4-5"
        })
        .to_string();
        write_json_response(&mut sock2, "200 OK", &body).await;
    });

    let creds = MemoryCredentials::with_key("ant", "sk-ant-retry-12345");
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "ant".into(),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
            ..AnthropicConfig::default()
        },
        creds,
        no_proxy_client(),
    );
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .expect("429 重试后应成功返回模型列表");
    server.await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(models, vec!["claude-sonnet-4-5"]);

    // 2. Retry-After 超出剩余总超时时立即提前返回 timeout，不等待 30 秒且不发起第 2 次请求。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let hits2 = Arc::new(AtomicUsize::new(0));
    let hits2_srv = Arc::clone(&hits2);
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        hits2_srv.fetch_add(1, Ordering::SeqCst);
        let raw = "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let _ = sock.write_all(raw.as_bytes()).await;
        let _ = sock.shutdown().await;
    });

    let creds2 = MemoryCredentials::with_key("ant", "sk-ant-retry-after-12345");
    let provider2 = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr2}"),
            credential_key: "ant".into(),
            max_retries: 2,
            ..AnthropicConfig::default()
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
        .expect_err("Retry-After 超过总超时必须立即终止");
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

    let creds = MemoryCredentials::with_key("ant", "sk-ant-mid-cancel-12345");
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "ant".into(),
            max_retries: 0,
            ..AnthropicConfig::default()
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
async fn list_models_honors_pre_cancel_inflight_cancel_and_timeouts() {
    // 1. 建连前已取消：零凭据访问、零网络请求。
    let creds_pre = MemoryCredentials::with_key("ant", "sk-ant-cancel-12345");
    let provider_pre = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: "http://127.0.0.1:9".into(),
            credential_key: "ant".into(),
            ..AnthropicConfig::default()
        },
        Arc::clone(&creds_pre) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );
    let cancel_pre = CancelSource::new();
    cancel_pre.cancel();
    let err_pre = provider_pre
        .list_models(cancel_pre.token())
        .await
        .expect_err("预取消必须返回 Cancelled");
    assert!(matches!(err_pre, CoreError::Cancelled));
    assert_eq!(creds_pre.get_count.load(Ordering::SeqCst), 0);

    // 2. 慢响应触发超时。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let creds_to = MemoryCredentials::with_key("ant", "sk-ant-timeout-12345");
    let provider_to = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "ant".into(),
            max_retries: 0,
            ..AnthropicConfig::default()
        },
        creds_to,
        no_proxy_client(),
    );
    let start = Instant::now();
    let err_to = provider_to
        .list_models_with_timeouts(
            CancelSource::new().token(),
            Duration::from_millis(80),
            Duration::from_millis(200),
        )
        .await
        .expect_err("慢响应必须超时");
    server.abort();
    assert!(matches!(err_to, CoreError::Provider { .. }));
    assert!(start.elapsed() < Duration::from_secs(2));

    // 3. 挂起响应途中取消，200ms 内返回 Cancelled。
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let server2 = tokio::spawn(async move {
        let (mut sock, _) = listener2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let creds_c = MemoryCredentials::with_key("ant", "sk-ant-inflight-12345");
    let provider_c = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr2}"),
            credential_key: "ant".into(),
            max_retries: 0,
            ..AnthropicConfig::default()
        },
        creds_c,
        no_proxy_client(),
    );
    let cancel_in = CancelSource::new();
    let cancel_trigger = cancel_in.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancel_trigger.cancel();
    });
    let t0 = Instant::now();
    let err_c = provider_c
        .list_models(cancel_in.token())
        .await
        .expect_err("途中取消必须返回 Cancelled");
    server2.abort();
    assert!(matches!(err_c, CoreError::Cancelled));
    assert!(t0.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn list_models_does_not_retry_501_or_505() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        for status in ["501 Not Implemented", "505 HTTP Version Not Supported"] {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body =
                r#"{"type":"error","error":{"type":"not_supported","message":"unsupported"}}"#;
            write_json_response(&mut sock, status, body).await;
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "ant".into(),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("ant", "sk-ant-501-models"),
        no_proxy_client(),
    );

    for (idx, expected_status) in [501u16, 505u16].into_iter().enumerate() {
        let err = provider
            .list_models(CancelSource::new().token())
            .await
            .expect_err("501/505 必须立即报错");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            idx + 1,
            "HTTP {expected_status} 不得重试"
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                retryable: false,
                status_code: Some(s),
                ..
            } if s == expected_status
        ));
    }
    server.await.unwrap();
}
