//! `provider-common` 公共模型列表拉取集成测试：有界读取、重试、`Retry-After` 截止、取消、超时与脱敏。
//!
//! 承载从三协议 `tests/list_models.rs` 下沉的公共 HTTP GET 编排与 OpenAI `/models` 解析测试；
//! Anthropic 游标翻页与 Chat `api_path_prefix` 留在各自协议 crate 测试中。

use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::{CancelSource, CoreError, CredentialStore, ProviderRecoveryAction};
use provider_common::test_support::{
    MemoryCredentials, MockReply, no_proxy_client, read_http, spawn_http_server,
};
use provider_common::{
    MAX_MODEL_ID_CHARS, ProviderRequestContext, RetryConfig, build_bearer_headers,
    fetch_openai_models,
};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::Notify;

async fn call_fetch_models(
    client: &reqwest::Client,
    creds: &dyn CredentialStore,
    key: &str,
    endpoint: &str,
    retry: RetryConfig,
    (page_timeout, total_timeout): (Duration, Duration),
    cancel: &agent_core::CancelToken,
) -> Result<Vec<String>, CoreError> {
    fetch_openai_models(
        ProviderRequestContext {
            client,
            credentials: creds,
            credential_key: key,
            endpoint,
            retry,
        },
        page_timeout,
        total_timeout,
        cancel,
        |secret| build_bearer_headers(&[], key, secret, "application/json"),
    )
    .await
}

#[tokio::test]
async fn fetches_normalizes_and_deduplicates_models_with_bearer_header() {
    let too_long = "x".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max = "y".repeat(MAX_MODEL_ID_CHARS);
    let body = json!({
        "object": "list",
        "data": [
            { "id": "  gpt-4o  ", "object": "model", "unknown": true },
            { "id": "" },
            { "id": "   " },
            { "id": "bad\tmodel" },
            { "id": too_long },
            { "id": exact_max },
            { "id": "gpt-4o" },
            { "id": "o4-mini" }
        ]
    })
    .to_string();
    let (base_url, reqs) = spawn_http_server(vec![MockReply::json(body)]).await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-models-list-123");

    let models = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        RetryConfig::default(),
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect("拉取模型列表应成功");

    assert_eq!(models, vec!["gpt-4o", &exact_max, "o4-mini"]);
    let guard = reqs.lock().unwrap();
    assert_eq!(guard.len(), 1);
    assert_eq!(guard[0].request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        guard[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        guard[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-models-list-123")
    );
}

#[tokio::test]
async fn rejects_oversized_content_length_and_chunked_stream() {
    let (base_url_cl, _) = spawn_http_server(vec![MockReply::raw(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        2 * 1024 * 1024 + 5
    ))])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-oversize");
    let no_retry = RetryConfig {
        max_retries: 0,
        ..RetryConfig::default()
    };

    let err_cl = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url_cl}/v1/models"),
        no_retry,
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("超过 2 MiB Content-Length 必须拒绝");
    assert!(matches!(
        err_cl,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        } if c == "response_too_large"
    ));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _ = read_http(&mut sock).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(head.as_bytes()).await;
        let payload = vec![b'a'; 64 * 1024];
        let hdr = format!("{:x}\r\n", payload.len());
        for _ in 0..40 {
            if sock.write_all(hdr.as_bytes()).await.is_err()
                || sock.write_all(&payload).await.is_err()
                || sock.write_all(b"\r\n").await.is_err()
            {
                break;
            }
        }
    });

    let err_chunked = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("http://{addr}/v1/models"),
        no_retry,
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("流式累计超过 2 MiB 必须拒绝");
    server.abort();
    assert!(matches!(
        err_chunked,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        } if c == "response_too_large"
    ));
}

#[tokio::test]
async fn bounds_error_body_to_4kb_and_redacts_secret_on_non_json_401() {
    let secret = "gw-custom-models-secret-9999";
    let huge_non_json = format!("invalid secret {secret} {}", "X".repeat(32 * 1024));
    let raw_401 = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{huge_non_json}",
        huge_non_json.len()
    );
    let (base_url, reqs) = spawn_http_server(vec![MockReply::raw(raw_401)]).await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("gw", secret);

    let err = call_fetch_models(
        &client,
        creds.as_ref(),
        "gw",
        &format!("{base_url}/v1/models"),
        RetryConfig::default(),
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("401 必须报错");

    assert_eq!(reqs.lock().unwrap().len(), 1);
    let rendered = format!("{err}");
    assert!(!rendered.contains(secret));
    assert!(rendered.contains("[REDACTED]"));
    assert!(
        rendered.len() <= 5000,
        "错误体未被 4 KiB 截断: {}",
        rendered.len()
    );
    assert!(matches!(
        err,
        CoreError::Provider {
            status_code: Some(401),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        }
    ));
}

#[tokio::test]
async fn does_not_retry_501_or_505_and_extracts_numeric_error_code() {
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::error(
            501,
            r#"{"error":{"code":5015,"type":"not_implemented","message":"unsupported"}}"#,
        ),
        MockReply::error(
            505,
            r#"{"error":{"type":"version_not_supported","message":"bad version"}}"#,
        ),
    ])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-501");
    let retry = RetryConfig {
        max_retries: 2,
        initial_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(10),
    };

    let err_501 = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        retry,
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("501 必须立即报错");
    assert_eq!(reqs.lock().unwrap().len(), 1);
    assert!(matches!(
        err_501,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            status_code: Some(501),
            ..
        } if c == "5015"
    ));

    let err_505 = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        retry,
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("505 必须立即报错");
    assert_eq!(reqs.lock().unwrap().len(), 2);
    assert!(matches!(
        err_505,
        CoreError::Provider {
            recovery: ProviderRecoveryAction::Fatal,
            status_code: Some(505),
            ..
        }
    ));
}

#[tokio::test]
async fn retries_transient_error_and_aborts_when_retry_after_exceeds_deadline() {
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::raw(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        ),
        MockReply::json(json!({ "data": [{ "id": "gpt-4o" }] }).to_string()),
        MockReply::raw(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        ),
    ])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-retry");
    let retry = RetryConfig {
        max_retries: 2,
        initial_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(20),
    };

    let models = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        retry,
        (Duration::from_secs(5), Duration::from_secs(10)),
        &CancelSource::new().token(),
    )
    .await
    .expect("429 重试应成功");
    assert_eq!(models, vec!["gpt-4o"]);

    let t0 = Instant::now();
    let err = call_fetch_models(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        retry,
        (Duration::from_secs(5), Duration::from_millis(250)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("Retry-After 超总超时必须立即终止");
    assert!(t0.elapsed() < Duration::from_secs(1));
    assert_eq!(reqs.lock().unwrap().len(), 3);
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "timeout"
    ));
}

#[tokio::test]
async fn honors_pre_cancel_inflight_cancel_and_page_timeout() {
    let client = no_proxy_client();
    let creds_pre = MemoryCredentials::with_key("k", "sk-cancel");
    let pre = CancelSource::new();
    pre.cancel();
    let err_pre = call_fetch_models(
        &client,
        creds_pre.as_ref(),
        "k",
        "http://127.0.0.1:9/v1/models",
        RetryConfig::default(),
        (Duration::from_secs(5), Duration::from_secs(10)),
        &pre.token(),
    )
    .await
    .expect_err("预取消必须返回 Cancelled");
    assert_eq!(err_pre, CoreError::Cancelled);
    assert_eq!(creds_pre.read_count(), 0);

    let arrived = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![
        MockReply::HangUntilDrop {
            arrived: None,
            disconnected: None,
        },
        MockReply::HangUntilDrop {
            arrived: Some(Arc::clone(&arrived)),
            disconnected: None,
        },
    ])
    .await;
    let no_retry = RetryConfig {
        max_retries: 0,
        ..RetryConfig::default()
    };

    // 2. 单页慢响应超时
    let t0 = Instant::now();
    let err_to = call_fetch_models(
        &client,
        creds_pre.as_ref(),
        "k",
        &format!("{base_url}/v1/models"),
        no_retry,
        (Duration::from_millis(80), Duration::from_millis(200)),
        &CancelSource::new().token(),
    )
    .await
    .expect_err("慢响应必须超时");
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(matches!(
        err_to,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "timeout"
    ));

    // 3. 挂起途中取消
    let cancel_in = CancelSource::new();
    let trigger = cancel_in.clone();
    let client_c = client.clone();
    let creds_c = MemoryCredentials::with_key("k", "sk-mid-cancel");
    let url_c = format!("{base_url}/v1/models");
    let handle = tokio::spawn(async move {
        call_fetch_models(
            &client_c,
            creds_c.as_ref(),
            "k",
            &url_c,
            no_retry,
            (Duration::from_secs(5), Duration::from_secs(10)),
            &cancel_in.token(),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived.notified())
        .await
        .expect("等待请求到达超时");
    let tc = Instant::now();
    trigger.cancel();
    let err_c = handle
        .await
        .expect("任务 panic")
        .expect_err("途中取消必须报错");
    assert_eq!(err_c, CoreError::Cancelled);
    assert!(tc.elapsed() < Duration::from_millis(500));
}
