//! Anthropic `/v1/models` 专有游标翻页、percent-encoding、防环与 20 页上限集成测试。
//!
//! 通用有界体、重试、取消、超时与脱敏已在 `provider-common/tests/list_models.rs` 覆盖。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use agent_core::CancelSource;
use provider_anthropic::{
    ANTHROPIC_VERSION, AnthropicConfig, AnthropicProvider, AuthMode, MAX_MODEL_ID_CHARS,
};
use provider_common::test_support::{
    MemoryCredentials, MockReply, no_proxy_client, read_http, spawn_http_server,
    write_json_response,
};
use serde_json::json;
use tokio::net::TcpListener;

#[tokio::test]
async fn list_models_paginates_percent_encodes_cursor_and_normalizes_ids() {
    let too_long_id = "m".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max_id = "n".repeat(MAX_MODEL_ID_CHARS);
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
    let page2 = json!({
        "data": [
            { "id": "claude-opus-4-1" },
            { "id": "claude-sonnet-4-5" }
        ],
        "has_more": false,
        "last_id": "claude-opus-4-1"
    })
    .to_string();

    let (base_url, recorded) =
        spawn_http_server(vec![MockReply::json(page1), MockReply::json(page2)]).await;
    let creds = MemoryCredentials::with_key("profile:ant-1", "sk-ant-list-test-12345");
    let cfg = AnthropicConfig {
        base_url: format!("{base_url}/"),
        credential_key: "profile:ant-1".into(),
        auth_mode: AuthMode::Bearer,
        ..AnthropicConfig::default()
    };
    let provider = AnthropicProvider::with_client(cfg, creds, no_proxy_client());

    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    assert_eq!(
        models,
        vec![
            "claude-sonnet-4-5".to_owned(),
            exact_max_id,
            "claude-opus-4-1".to_owned(),
        ]
    );

    let reqs = recorded.lock().unwrap();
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
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::json(
            json!({ "data": [{"id": "m1"}], "has_more": true, "last_id": "cur-A" }).to_string(),
        ),
        MockReply::json(
            json!({ "data": [{"id": "m2"}], "has_more": true, "last_id": "cur-B" }).to_string(),
        ),
        MockReply::json(
            json!({ "data": [{"id": "m3"}], "has_more": true, "last_id": "cur-A" }).to_string(),
        ),
        MockReply::json(
            json!({ "data": [{"id": "m-only"}], "has_more": true, "last_id": "   " }).to_string(),
        ),
    ])
    .await;

    let creds = MemoryCredentials::with_key("ant", "sk-ant-cycle-12345");
    let cfg = AnthropicConfig {
        base_url,
        credential_key: "ant".into(),
        ..AnthropicConfig::default()
    };
    let provider = AnthropicProvider::with_client(cfg, creds, no_proxy_client());

    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    assert_eq!(reqs.lock().unwrap().len(), 3);
    assert_eq!(models, vec!["m1", "m2", "m3"]);

    let models2 = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();
    assert_eq!(reqs.lock().unwrap().len(), 4);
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
            let _ = read_http(&mut sock).await;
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
