//! OpenAI Responses 模型列表专有集成测试（`/v1/models` 与 Bearer 认证接线）。
//!
//! 通用有界体、重试、取消、超时与脱敏已在 `provider-common/tests/list_models.rs` 覆盖。

use agent_core::CancelSource;
use provider_common::test_support::{
    MemoryCredentials, MockReply, no_proxy_client, spawn_http_server,
};
use provider_openai_responses::{
    MAX_MODEL_ID_CHARS, OpenAiResponsesConfig, OpenAiResponsesProvider,
};
use serde_json::json;

#[tokio::test]
async fn list_models_fetches_and_normalizes_openai_responses_models() {
    let too_long = "r".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max = "q".repeat(MAX_MODEL_ID_CHARS);
    let body = json!({
        "object": "list",
        "data": [
            { "id": "  gpt-5  ", "object": "model", "unknown": true },
            { "id": "" },
            { "id": "   " },
            { "id": "bad\rmodel" },
            { "id": too_long },
            { "id": exact_max },
            { "id": "gpt-5" },
            { "id": "o4-mini" }
        ]
    })
    .to_string();

    let (base_url, recorded) = spawn_http_server(vec![MockReply::json(body)]).await;
    let creds = MemoryCredentials::with_key("profile:resp-1", "sk-resp-test-12345");
    let cfg = OpenAiResponsesConfig {
        base_url: format!("{base_url}/"),
        credential_key: "profile:resp-1".into(),
        ..OpenAiResponsesConfig::default()
    };
    let provider = OpenAiResponsesProvider::with_client(cfg, creds, no_proxy_client());
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();

    assert_eq!(
        models,
        vec!["gpt-5".to_owned(), exact_max, "o4-mini".to_owned()]
    );
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-resp-test-12345")
    );
}
