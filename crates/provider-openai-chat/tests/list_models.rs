//! OpenAI Chat Completions 模型列表专有集成测试（`/v1/models` 与 `api_path_prefix` 接线）。
//!
//! 通用有界体、重试、取消、超时与脱敏已在 `provider-common/tests/list_models.rs` 覆盖。

use agent_core::CancelSource;
use provider_common::test_support::{
    MemoryCredentials, MockReply, no_proxy_client, spawn_http_server,
};
use provider_openai_chat::{MAX_MODEL_ID_CHARS, OpenAiChatConfig, OpenAiChatProvider};
use serde_json::json;

#[tokio::test]
async fn list_models_fetches_and_normalizes_openai_chat_models() {
    let too_long = "x".repeat(MAX_MODEL_ID_CHARS + 1);
    let exact_max = "y".repeat(MAX_MODEL_ID_CHARS);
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

    let (base_url, recorded) = spawn_http_server(vec![MockReply::json(body)]).await;
    let creds = MemoryCredentials::with_key("profile:chat-1", "sk-chat-test-12345");
    let cfg = OpenAiChatConfig {
        base_url: format!("{base_url}/"),
        credential_key: "profile:chat-1".into(),
        ..OpenAiChatConfig::default()
    };
    let provider = OpenAiChatProvider::with_client(cfg, creds, no_proxy_client());
    let models = provider
        .list_models(CancelSource::new().token())
        .await
        .unwrap();

    assert_eq!(
        models,
        vec!["gpt-4o".to_owned(), exact_max, "deepseek-chat".to_owned(),]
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
        Some("Bearer sk-chat-test-12345")
    );
}

#[tokio::test]
async fn list_models_applies_api_path_prefix() {
    let cases = [
        ("", "GET /models HTTP/1.1"),
        ("/v1", "GET /v1/models HTTP/1.1"),
        ("/v4", "GET /v4/models HTTP/1.1"),
    ];
    let body = json!({ "object": "list", "data": [{ "id": "deepseek-chat" }] }).to_string();
    let (base_url, recorded) = spawn_http_server(
        cases
            .iter()
            .map(|_| MockReply::json(body.clone()))
            .collect(),
    )
    .await;

    for (prefix, _) in cases {
        let provider = OpenAiChatProvider::with_client(
            OpenAiChatConfig {
                base_url: base_url.clone(),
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

    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), cases.len());
    for ((_, expected_line), req) in cases.iter().zip(reqs.iter()) {
        assert_eq!(req.request_line, *expected_line);
    }
}
