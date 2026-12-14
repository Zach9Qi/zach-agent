use std::collections::BTreeMap;
use std::sync::Arc;

use agent_core::SecretString;
use agent_runtime::{
    AuthModeDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CompactSessionInput,
    CompactSessionOutcomeDto, CustomConnectionDto, FlatModelPricingDto, ModelOverrideDto,
    ProtocolKindDto, ProviderPresetIdDto, RenameSessionInput, RewindSessionInput,
    SaveProviderProfileInput, SendMessageInput, SessionCostSummaryDto, SessionIdInput,
    SetActiveModelInput, SetSessionWorkspaceInput, TraceStepStatusDto,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, capture_channel, spawn_http_server, sse_event};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{TEST_CUSTOM_PROFILE_ID, TEST_PROFILE_NAME, make_runtime, temp_dir};

fn pricing_sse(model: Option<&str>, input: u64, output: u64, text: &str) -> String {
    [
        sse_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": "msg_bill",
                    "model": model,
                    "usage": { "input_tokens": input, "output_tokens": 0 }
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
                "usage": { "output_tokens": output }
            }),
        ),
        sse_event("message_stop", &json!({ "type": "message_stop" })),
    ]
    .concat()
}

fn override_with_price(in_pm: f64, out_pm: f64) -> ModelOverrideDto {
    ModelOverrideDto {
        context_window: None,
        max_output_tokens: None,
        pricing: Some(FlatModelPricingDto {
            input_per_million: in_pm,
            output_per_million: out_pm,
            cache_read_per_million: None,
            cache_write_per_million: None,
        }),
    }
}

async fn save_billing_profile(
    runtime: &ChatRuntime,
    base_url: String,
    preferred_model: &str,
    overrides: BTreeMap<String, ModelOverrideDto>,
    api_key: Option<&str>,
) {
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: TEST_CUSTOM_PROFILE_ID.to_owned(),
            name: TEST_PROFILE_NAME.to_owned(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![
                "billed-alias".to_owned(),
                "totally-unknown-billing-model".to_owned(),
                "free-custom-model".to_owned(),
                "unpriced-custom-model".to_owned(),
            ],
            api_key: api_key.map(SecretString::new),
            clear_api_key: false,
            model_overrides: overrides,
        })
        .await
        .expect("保存测试计费配置失败");
    runtime
        .set_active_model(agent_runtime::SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.to_owned(),
            model: preferred_model.to_owned(),
        })
        .await
        .expect("激活测试计费模型失败");
}

async fn run_turn_and_collect(
    runtime: &Arc<ChatRuntime>,
    session_id: Option<&str>,
    content: &str,
) -> (String, Vec<ChatStreamEnvelope>) {
    let (ch, cap) = capture_channel(Some(Arc::clone(runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: session_id.map(str::to_owned),
                content: content.into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("发送测试消息失败");
    (ack.session_id, cap.wait_finished().await)
}

#[tokio::test]
async fn billing_locks_snapshot_across_mid_run_override_edit() {
    let tmp = temp_dir("billing-snapshot");
    let (runtime, _) = make_runtime(&tmp);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let turn1_first = [
        sse_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": "msg_turn1",
                    "model": "claude-sonnet-4-5-20250929",
                    "usage": { "input_tokens": 1000, "output_tokens": 0 }
                }
            }),
        ),
        sse_event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
        ),
        sse_event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "首轮答复" } }),
        ),
    ]
    .concat();
    let turn1_tail = [
        sse_event(
            "content_block_stop",
            &json!({ "type": "content_block_stop", "index": 0 }),
        ),
        sse_event(
            "message_delta",
            &json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 500 } }),
        ),
        sse_event("message_stop", &json!({ "type": "message_stop" })),
    ]
    .concat();
    let (base_url, _) = spawn_http_server(vec![MockReply::GatedSse {
        first_chunk: turn1_first,
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        tail_chunk: turn1_tail,
    }])
    .await;

    let initial_overrides =
        BTreeMap::from([("billed-alias".to_owned(), override_with_price(10.0, 20.0))]);
    save_billing_profile(
        &runtime,
        base_url.clone(),
        "billed-alias",
        initial_overrides,
        Some("sk-ant-valid-key-snap"),
    )
    .await;

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "快照隔离测试".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    entered.notified().await;

    // 运行中途改写 providers.json 为极高单价 ($999/$999)，不得影响进行中的 Turn 1（须仍为 20_000）
    let mid_overrides =
        BTreeMap::from([("billed-alias".to_owned(), override_with_price(999.0, 999.0))]);
    save_billing_profile(&runtime, base_url, "billed-alias", mid_overrides, None).await;
    release.notify_one();

    let envs = cap1.wait_finished().await;
    assert!(envs.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::ModelFinished {
            cost_micro_usd: Some(20_000),
            ..
        }
    )));
    assert!(envs.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::StepFinished {
            cost_micro_usd: Some(20_000),
            ..
        }
    )));
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id,
        })
        .await
        .expect("读取详情失败");
    assert_eq!(detail.session.cost_micro_usd, Some(20_000));
}

#[tokio::test]
async fn billing_aggregates_compaction_mixed_steps_session_ops_and_rewind() {
    let tmp = temp_dir("billing-mixed");
    let (runtime, _) = make_runtime(&tmp);
    let replies = vec![
        MockReply::sse(pricing_sse(
            Some("claude-sonnet-4-5-20250929"),
            1000,
            500,
            "首轮",
        )),
        MockReply::sse(pricing_sse(
            Some("totally-unknown-billing-model"),
            200,
            50,
            "未定价",
        )),
        MockReply::Error {
            status: 401,
            body: r#"{"error":{"type":"authentication_error","message":"bad key"}}"#.into(),
        },
        MockReply::sse(pricing_sse(
            Some("claude-sonnet-4-5-20250929"),
            400,
            100,
            "## 当前目标与约束\n核对计费\n## 已完成进展与关键决策\n无\n## 涉及文件与变更\n无\n## 未解决问题与下一步\n无\n## 用户指定保留重点\n无",
        )),
    ];
    let (base_url, _) = spawn_http_server(replies).await;
    let initial_overrides =
        BTreeMap::from([("billed-alias".to_owned(), override_with_price(10.0, 20.0))]);
    save_billing_profile(
        &runtime,
        base_url.clone(),
        "billed-alias",
        initial_overrides,
        Some("sk-ant-valid-key-mix"),
    )
    .await;

    let (sid, _) = run_turn_and_collect(&runtime, None, "第1轮").await;
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.to_owned(),
            model: "totally-unknown-billing-model".to_owned(),
        })
        .await
        .unwrap();
    let (_, envs2) = run_turn_and_collect(&runtime, Some(&sid), "第2轮").await;
    assert!(envs2.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::StepFinished {
            cost_micro_usd: None,
            ..
        }
    )));
    let _ = run_turn_and_collect(&runtime, Some(&sid), "第3轮报错").await;

    let cmp_overrides =
        BTreeMap::from([("billed-alias".to_owned(), override_with_price(1.0, 2.0))]);
    save_billing_profile(&runtime, base_url, "billed-alias", cmp_overrides, None).await;
    let cmp_res = runtime
        .compact_session(CompactSessionInput {
            session_id: sid.clone(),
            focus: None,
        })
        .await
        .expect("手动压缩失败");
    assert_eq!(cmp_res.status, CompactSessionOutcomeDto::Compacted);
    assert_eq!(
        cmp_res.compaction.expect("应返回压缩").cost_micro_usd,
        Some(600)
    );

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: sid.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        detail.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 20_600,
            priced_steps: 1,
            unpriced_steps: 1,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );
    assert_eq!(detail.session.cost_micro_usd, Some(20_600));
    assert_eq!(
        detail.messages[5].steps[0].status,
        TraceStepStatusDto::Failed
    );
    assert_eq!(detail.messages[5].steps[0].cost_micro_usd, None);

    assert_eq!(
        runtime.list_sessions().await.unwrap()[0].cost_micro_usd,
        Some(20_600)
    );
    let renamed = runtime
        .rename_session(RenameSessionInput {
            session_id: sid.clone(),
            title: "计费核对".into(),
        })
        .await
        .unwrap();
    assert_eq!(renamed.cost_micro_usd, Some(20_600));
    let ws = runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: sid.clone(),
            workspace_root: None,
        })
        .await
        .unwrap();
    assert_eq!(ws.cost_micro_usd, Some(20_600));

    let rw = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid,
            message_id: detail.messages[2].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(rw.detail.session.cost_micro_usd, Some(20_000));
    assert_eq!(
        rw.detail.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 20_000,
            priced_steps: 1,
            unpriced_steps: 0,
            priced_compactions: 0,
            unpriced_compactions: 0,
        })
    );
}

#[tokio::test]
async fn billing_distinguishes_free_zero_cost_from_unpriced_none_across_ipc() {
    let tmp = temp_dir("billing-free-vs-unpriced");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-billing-zero",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造测试 ChatRuntime 失败"),
    );

    let replies = vec![
        MockReply::sse(pricing_sse(Some("free-custom-model"), 500, 100, "免费回复")),
        MockReply::sse(pricing_sse(
            Some("unpriced-custom-model"),
            500,
            100,
            "未定价回复",
        )),
    ];
    let (base_url, _) = spawn_http_server(replies).await;
    let overrides = BTreeMap::from([(
        "free-custom-model".to_owned(),
        override_with_price(0.0, 0.0),
    )]);
    save_billing_profile(
        &runtime,
        base_url,
        "free-custom-model",
        overrides,
        Some("sk-ant-valid-key-zero"),
    )
    .await;

    let (free_sid, _) = run_turn_and_collect(&runtime, None, "免费测试").await;
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.to_owned(),
            model: "unpriced-custom-model".to_owned(),
        })
        .await
        .unwrap();
    let (unpriced_sid, _) = run_turn_and_collect(&runtime, None, "未定价测试").await;

    let free_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: free_sid.clone(),
        })
        .await
        .unwrap();
    assert_eq!(free_detail.session.cost_micro_usd, Some(0));
    assert_eq!(
        free_detail.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 0,
            priced_steps: 1,
            unpriced_steps: 0,
            priced_compactions: 0,
            unpriced_compactions: 0,
        })
    );
    assert_eq!(free_detail.messages[1].steps[0].cost_micro_usd, Some(0));

    let unpriced_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: unpriced_sid.clone(),
        })
        .await
        .unwrap();
    assert_eq!(unpriced_detail.session.cost_micro_usd, None);
    assert_eq!(unpriced_detail.cost_summary, None);

    let list = runtime.list_sessions().await.unwrap();
    assert_eq!(
        list.iter()
            .find(|s| s.id == free_sid)
            .unwrap()
            .cost_micro_usd,
        Some(0)
    );
    assert_eq!(
        list.iter()
            .find(|s| s.id == unpriced_sid)
            .unwrap()
            .cost_micro_usd,
        None
    );
}
