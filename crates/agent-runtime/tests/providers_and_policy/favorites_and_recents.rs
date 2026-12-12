use std::fs;
use std::sync::Arc;

use agent_runtime::{
    ChatRuntime, DeleteProviderProfileInput, IpcErrorCode, MAX_RECENT_MODELS, ModelRefDto,
    ProviderPresetIdDto, SendMessageInput, SetActiveModelInput, SetModelFavoriteInput,
    load_provider_store_or_default,
};
use serde_json::json;

use crate::common::http_mock::{
    MockReply, capture_channel, openai_chat_sse_text, spawn_http_server,
};
use crate::common::{MockCredDriver, TestCredentialStore, no_proxy_client};

use super::support::{custom_chat_profile_input, make_runtime, preset_profile_input, temp_dir};

#[tokio::test]
async fn favorite_models_legacy_load_dedup_validation_and_mutation_convergence() {
    let tmp = temp_dir("model-favorites");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-favorites");

    // 1. 兼容加载不含 favoriteModels / recentModels 键的既有 providers.json。
    fs::create_dir_all(tmp.config_dir()).unwrap();
    fs::write(
        tmp.providers_path(),
        serde_json::to_string_pretty(&json!({
            "activeProfileId": "ant-1",
            "activeModel": "claude-sonnet-4-5",
            "profiles": [{
                "id": "ant-1",
                "name": "Anthropic 官方",
                "preset": "anthropic",
                "syncedModels": ["claude-sonnet-4-5", "claude-opus-4-1"],
                "customModels": []
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let legacy_loaded = load_provider_store_or_default(&tmp.providers_path());
    assert_eq!(legacy_loaded.profiles.len(), 1);
    assert!(legacy_loaded.favorite_models.is_empty());
    assert!(legacy_loaded.recent_models.is_empty());

    // 2. 收藏幂等追加、取消、非法输入拒绝不写盘与移除模型收敛。
    runtime
        .save_provider_profile(preset_profile_input(
            "ant-1",
            "Anthropic 官方",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5", "claude-opus-4-1"],
            &[],
            None,
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "oa-1",
            "OpenAI",
            ProviderPresetIdDto::Openai,
            &["model-03"],
            &[],
            None,
        ))
        .await
        .unwrap();

    let f1 = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        })
        .await
        .unwrap();
    let f2 = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "oa-1".into(),
            model: "model-03".into(),
            favorite: true,
        })
        .await
        .unwrap();
    let f2_dup = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        })
        .await
        .unwrap();
    assert_eq!(f1.favorite_models.len(), 1);
    assert_eq!(
        f2.favorite_models,
        vec![
            ModelRefDto {
                profile_id: "ant-1".into(),
                model: "claude-opus-4-1".into(),
            },
            ModelRefDto {
                profile_id: "oa-1".into(),
                model: "model-03".into(),
            },
        ]
    );
    assert_eq!(f2_dup.favorite_models, f2.favorite_models);

    let disk_before_err = fs::read_to_string(tmp.providers_path()).unwrap();
    for bad in [
        SetModelFavoriteInput {
            profile_id: "missing-prof".into(),
            model: "claude-opus-4-1".into(),
            favorite: true,
        },
        SetModelFavoriteInput {
            profile_id: "ant-1".into(),
            model: "ghost-model".into(),
            favorite: true,
        },
    ] {
        assert_eq!(
            runtime.set_model_favorite(bad).await.unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
    }
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before_err
    );

    let unfav = runtime
        .set_model_favorite(SetModelFavoriteInput {
            profile_id: "oa-1".into(),
            model: "model-03".into(),
            favorite: false,
        })
        .await
        .unwrap();
    assert_eq!(
        unfav.favorite_models,
        vec![ModelRefDto {
            profile_id: "ant-1".into(),
            model: "claude-opus-4-1".into(),
        }]
    );

    let after_edit = runtime
        .save_provider_profile(preset_profile_input(
            "ant-1",
            "Anthropic 官方",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    assert!(after_edit.favorite_models.is_empty());
}

#[tokio::test]
async fn recent_models_record_only_on_send_enforce_lru_cap_and_clean_on_delete() {
    let tmp = temp_dir("model-recents");
    let (runtime, driver) = make_runtime(&tmp, "zach-agent-recents");

    let models_many: Vec<String> = (1..=12).map(|i| format!("model-{i:02}")).collect();
    let model_refs: Vec<&str> = models_many.iter().map(String::as_str).collect();
    let sse_replies: Vec<MockReply> = (0..13)
        .map(|i| MockReply::sse(openai_chat_sse_text("model", &format!("ok-{i}"))))
        .collect();
    let (mock_url, _) = spawn_http_server(sse_replies).await;

    let mut oa_nokey = custom_chat_profile_input(
        "oa-1",
        "OpenAI 网关",
        mock_url.clone(),
        &model_refs,
        &[],
        None,
    );
    oa_nokey.activate = Some(true);
    let saved = runtime.save_provider_profile(oa_nokey).await.unwrap();
    assert!(saved.recent_models.is_empty());

    // 未配置密钥发送失败、仅切换模型均不得写入最近使用。
    let (ch_fail, _) = capture_channel(None);
    assert_eq!(
        runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: "缺密钥发送".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch_fail,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );
    assert!(runtime.get_runtime_status().await.recent_models.is_empty());
    let switched = runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "oa-1".into(),
            model: "model-01".into(),
        })
        .await
        .unwrap();
    assert!(switched.recent_models.is_empty());

    // 配密钥后用 12 个模型发送消息：上限 10 个，LRU 淘汰 model-01 / model-02。
    let mut oa_keyed = custom_chat_profile_input(
        "oa-1",
        "OpenAI 网关",
        mock_url,
        &model_refs,
        &[],
        Some("sk-recent-key"),
    );
    oa_keyed.activate = Some(true);
    runtime.save_provider_profile(oa_keyed).await.unwrap();

    for model in &models_many {
        runtime
            .set_active_model(SetActiveModelInput {
                profile_id: "oa-1".into(),
                model: model.clone(),
            })
            .await
            .unwrap();
        let (ch, _) = capture_channel(None);
        let (_ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: format!("使用 {model}"),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch,
            )
            .await
            .unwrap();
        handle.await.unwrap();
    }
    let latest = runtime.get_runtime_status().await;
    assert_eq!(MAX_RECENT_MODELS, 10);
    assert_eq!(latest.recent_models.len(), MAX_RECENT_MODELS);
    assert_eq!(latest.recent_models[0].model, "model-12");
    assert_eq!(
        latest.recent_models[MAX_RECENT_MODELS - 1].model,
        "model-03"
    );

    // 再次使用已存在的 model-05：去重置顶到队首，总数仍为 10。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "oa-1".into(),
            model: "model-05".into(),
        })
        .await
        .unwrap();
    let (ch_promote, _) = capture_channel(None);
    let (_ack, h_promote) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "再次使用 model-05".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_promote,
        )
        .await
        .unwrap();
    h_promote.await.unwrap();
    let promoted = runtime.get_runtime_status().await;
    assert_eq!(promoted.recent_models.len(), MAX_RECENT_MODELS);
    assert_eq!(promoted.recent_models[0].model, "model-05");
    assert_eq!(promoted.recent_models[1].model, "model-12");
    assert_eq!(
        promoted
            .recent_models
            .iter()
            .filter(|item| item.model == "model-05")
            .count(),
        1
    );

    // 删除服务商后自动清理最近使用记录，并持久一致。
    let after_del = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "oa-1".into(),
        })
        .await
        .unwrap();
    assert!(
        after_del
            .recent_models
            .iter()
            .all(|item| item.profile_id != "oa-1")
    );

    let reloaded = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-recents",
            Arc::clone(&driver) as Arc<dyn MockCredDriver>,
        )),
        no_proxy_client(),
    )
    .unwrap()
    .get_runtime_status()
    .await;
    assert_eq!(reloaded.favorite_models, after_del.favorite_models);
    assert_eq!(reloaded.recent_models, after_del.recent_models);
}
