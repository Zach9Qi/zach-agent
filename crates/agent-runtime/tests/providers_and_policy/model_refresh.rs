use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use agent_runtime::{
    AuthModeDto, ChatRuntime, DeleteProviderProfileInput, IpcErrorCode, ModelRefDto,
    ProviderPresetIdDto, RefreshProviderModelsInput, SetActiveModelInput, SetModelFavoriteInput,
    profile_credential_key,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, json_ok_http_response, spawn_http_server};
use crate::common::{FaultDriver, MockCredDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    custom_anthropic_profile_input, custom_chat_profile_input, custom_responses_profile_input,
    make_runtime, preset_profile_input, temp_dir,
};

#[tokio::test]
async fn refresh_provider_models_validates_preconditions_missing_key_and_cred_fault() {
    let service = "zach-agent-t059-precond";
    let tmp = temp_dir("t059-precond");
    let (runtime, driver) = make_runtime(&tmp, service);

    runtime
        .save_provider_profile(preset_profile_input(
            "zhipu-1",
            "智谱",
            ProviderPresetIdDto::Zhipu,
            &[],
            &["glm-5.4"],
            Some("sk-zhipu-unused"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "dashscope-1",
            "通义",
            ProviderPresetIdDto::Dashscope,
            &[],
            &["qwen4-max"],
            Some("sk-dashscope-unused"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "deepseek-nokey",
            "DeepSeek 无密钥",
            ProviderPresetIdDto::Deepseek,
            &[],
            &[],
            None,
        ))
        .await
        .unwrap();

    driver.get_calls.store(0, Ordering::SeqCst);
    for invalid_id in [
        "",
        "bad id",
        "bad/id",
        "not-found",
        "zhipu-1",
        "dashscope-1",
    ] {
        let err = runtime
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: invalid_id.into(),
            })
            .await
            .expect_err(&format!("`{invalid_id}` 必须返回 INVALID_INPUT"));
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(driver.get_calls.load(Ordering::SeqCst), 0);

    // 无密钥与纯空白密钥 -> MISSING_API_KEY。
    assert_eq!(
        runtime
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "deepseek-nokey".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );
    driver
        .set_password(service, &profile_credential_key("deepseek-nokey"), "   \t ")
        .unwrap();
    assert_eq!(
        runtime
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "deepseek-nokey".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::MissingApiKey
    );

    // 钥匙串故障 -> CREDENTIAL_ERROR 且不发请求。
    let (unused_url, unused_reqs) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "m-unused" }] }).to_string(),
    ))])
    .await;
    let fault_tmp = temp_dir("t059-cred-fault");
    fs::create_dir_all(fault_tmp.config_dir()).unwrap();
    fs::write(
        fault_tmp.providers_path(),
        serde_json::to_string_pretty(&json!({
            "activeProfileId": "fault-prof",
            "activeModel": "m-old",
            "profiles": [{
                "id": "fault-prof",
                "name": "故障钥匙串配置",
                "preset": "custom",
                "custom": { "protocol": "openai_chat_completions", "baseUrl": unused_url },
                "syncedModels": ["m-old"],
                "customModels": []
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let fault_runtime = ChatRuntime::with_components(
        fault_tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-t059-fault",
            Arc::new(FaultDriver::platform_failure()),
        )),
        no_proxy_client(),
    )
    .unwrap();
    assert_eq!(
        fault_runtime
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "fault-prof".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::CredentialError
    );
    assert!(unused_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn refresh_provider_models_writes_back_and_converges_active_and_custom_models() {
    let tmp = temp_dir("t059-writeback-1");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t059-writeback-1");
    let (mock_url, mock_reqs) = spawn_http_server(vec![
        MockReply::raw(json_ok_http_response(
            &json!({ "data": [{ "id": "deepseek-v4-pro" }, { "id": "deepseek-flash" }] })
                .to_string(),
        )),
        MockReply::raw(json_ok_http_response(
            &json!({ "data": [{ "id": "deepseek-v5" }, { "id": "deepseek-flash" }] }).to_string(),
        )),
        MockReply::raw(json_ok_http_response(
            &json!({ "data": [{ "id": "deepseek-v5b" }] }).to_string(),
        )),
    ])
    .await;

    let mut empty_in = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url.clone(),
        &[],
        &[],
        Some("sk-refresh-key-1"),
    );
    empty_in.activate = Some(true);
    let initial = runtime.save_provider_profile(empty_in).await.unwrap();
    assert_eq!(initial.active_profile_id.as_deref(), Some("refresh-main"));
    assert_eq!(initial.active_model, None);

    // 第 1 次刷新：activeModel 由 None 变为首个模型并落盘。
    let r1 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r1.active_profile_id.as_deref(), Some("refresh-main"));
    assert_eq!(r1.active_model.as_deref(), Some("deepseek-v4-pro"));
    let p1 = r1.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p1.synced_models, vec!["deepseek-v4-pro", "deepseek-flash"]);
    assert!(p1.custom_models.is_empty());
    let disk: Value =
        serde_json::from_str(&fs::read_to_string(tmp.providers_path()).unwrap()).unwrap();
    assert_eq!(disk["activeModel"], "deepseek-v4-pro");
    let disk_p1 = disk["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "refresh-main")
        .unwrap();
    assert_eq!(
        disk_p1["syncedModels"],
        json!(["deepseek-v4-pro", "deepseek-flash"])
    );

    // 添加 customModels 与收藏，切到 deepseek-flash。
    let mut with_custom = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url,
        &["deepseek-v4-pro", "deepseek-flash"],
        &["manual-keep"],
        None,
    );
    with_custom.activate = Some(true);
    with_custom.preferred_model = Some("deepseek-flash".into());
    runtime.save_provider_profile(with_custom).await.unwrap();
    for model in ["deepseek-v4-pro", "manual-keep"] {
        runtime
            .set_model_favorite(SetModelFavoriteInput {
                profile_id: "refresh-main".into(),
                model: model.into(),
                favorite: true,
            })
            .await
            .unwrap();
    }
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "refresh-main".into(),
            model: "deepseek-flash".into(),
        })
        .await
        .unwrap();

    // 第 2 次刷新：保留 activeModel、customModels，同步剪除消失的收藏。
    let r2 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r2.active_model.as_deref(), Some("deepseek-flash"));
    assert_eq!(
        r2.favorite_models,
        vec![ModelRefDto {
            profile_id: "refresh-main".into(),
            model: "manual-keep".into(),
        }]
    );
    assert!(r2.recent_models.is_empty());
    let p2 = r2.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p2.synced_models, vec!["deepseek-v5", "deepseek-flash"]);
    assert_eq!(p2.custom_models, vec!["manual-keep"]);

    // 第 3 次刷新：activeModel 位于 customModels 时不被覆盖。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "refresh-main".into(),
            model: "manual-keep".into(),
        })
        .await
        .unwrap();
    let r3 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r3.active_model.as_deref(), Some("manual-keep"));
    let p3 = r3.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p3.synced_models, vec!["deepseek-v5b"]);
    assert_eq!(p3.custom_models, vec!["manual-keep"]);

    let reqs = mock_reqs.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-refresh-key-1")
    );
}

#[tokio::test]
async fn refresh_provider_models_falls_back_to_synced_custom_or_none_on_disappearance() {
    let tmp = temp_dir("t059-writeback-2");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t059-writeback-2");
    let (mock_url, _) = spawn_http_server(vec![
        MockReply::raw(json_ok_http_response(
            &json!({ "data": [{ "id": "deepseek-v6" }] }).to_string(),
        )),
        MockReply::raw(json_ok_http_response(&json!({ "data": [] }).to_string())),
        MockReply::raw(json_ok_http_response(&json!({ "data": [] }).to_string())),
    ])
    .await;

    let mut prof = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url.clone(),
        &["deepseek-v5b"],
        &["manual-keep"],
        Some("sk-refresh-key-2"),
    );
    prof.activate = Some(true);
    prof.preferred_model = Some("deepseek-v5b".into());
    runtime.save_provider_profile(prof).await.unwrap();

    // activeModel 消失且新列表非空 -> 顺延到首个 synced 模型 deepseek-v6。
    let r4 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r4.active_model.as_deref(), Some("deepseek-v6"));
    let p4 = r4.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert_eq!(p4.synced_models, vec!["deepseek-v6"]);
    assert_eq!(p4.custom_models, vec!["manual-keep"]);

    // 上游返回空列表但有 customModels -> 回退至 customModels 首项 manual-keep。
    let r5 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r5.active_model.as_deref(), Some("manual-keep"));
    let p5 = r5.profiles.iter().find(|p| p.id == "refresh-main").unwrap();
    assert!(p5.synced_models.is_empty());
    assert_eq!(p5.custom_models, vec!["manual-keep"]);

    // 清空 customModels 后上游返回空数组 -> activeModel 收敛为 None。
    let mut clear_custom = custom_chat_profile_input(
        "refresh-main",
        "刷新主配置",
        mock_url,
        &["deepseek-v6"],
        &[],
        None,
    );
    clear_custom.activate = Some(true);
    clear_custom.preferred_model = Some("deepseek-v6".into());
    runtime.save_provider_profile(clear_custom).await.unwrap();
    let r6 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "refresh-main".into(),
        })
        .await
        .unwrap();
    assert_eq!(r6.active_profile_id.as_deref(), Some("refresh-main"));
    assert_eq!(r6.active_model, None);
    assert!(
        r6.profiles
            .iter()
            .find(|p| p.id == "refresh-main")
            .unwrap()
            .synced_models
            .is_empty()
    );
}

#[tokio::test]
async fn refresh_provider_models_is_lock_free_during_network_and_preserves_non_tuple_edits() {
    let tmp = temp_dir("t059-lockfree");
    let (rt_raw, _) = make_runtime(&tmp, "zach-agent-t059-lockfree");
    let runtime = Arc::new(rt_raw);

    let arrived_nonblock = Arc::new(Notify::new());
    let gate_nonblock = Arc::new(Notify::new());
    let (mock_url, _) = spawn_http_server(vec![MockReply::raw_gated(
        json_ok_http_response(&json!({ "data": [{ "id": "bg-fresh-model" }] }).to_string()),
        Some(Arc::clone(&arrived_nonblock)),
        Some(Arc::clone(&gate_nonblock)),
    )])
    .await;

    let mut p_bg_in = custom_chat_profile_input(
        "p-bg",
        "后台刷新配置",
        mock_url,
        &["old-bg-model"],
        &["keep-bg-custom"],
        Some("sk-bg-key"),
    );
    p_bg_in.activate = Some(true);
    p_bg_in.preferred_model = Some("old-bg-model".into());
    runtime.save_provider_profile(p_bg_in).await.unwrap();
    runtime
        .save_provider_profile(preset_profile_input(
            "p-other",
            "另一个配置",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();

    // 1. 网络挂起期间不阻塞 set_active_model；刷新写回保留已切走的激活配置。
    let rt_bg = Arc::clone(&runtime);
    let refresh_task = tokio::spawn(async move {
        rt_bg
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-bg".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_nonblock.notified())
        .await
        .expect("刷新请求应抵达 mock");
    let switched = tokio::time::timeout(
        Duration::from_secs(2),
        runtime.set_active_model(SetActiveModelInput {
            profile_id: "p-other".into(),
            model: "claude-sonnet-4-5".into(),
        }),
    )
    .await
    .expect("不得阻塞 set_active_model")
    .unwrap();
    assert_eq!(switched.active_profile_id.as_deref(), Some("p-other"));
    assert_eq!(switched.active_model.as_deref(), Some("claude-sonnet-4-5"));

    gate_nonblock.notify_one();
    let refreshed = refresh_task.await.unwrap().unwrap();
    assert_eq!(refreshed.active_profile_id.as_deref(), Some("p-other"));
    assert_eq!(refreshed.active_model.as_deref(), Some("claude-sonnet-4-5"));
    let p_bg = refreshed.profiles.iter().find(|p| p.id == "p-bg").unwrap();
    assert_eq!(p_bg.synced_models, vec!["bg-fresh-model"]);
    assert_eq!(p_bg.custom_models, vec!["keep-bg-custom"]);

    // 2. 同步期间仅修改非四元组字段（name/maxOutputTokens/customModels）：写回成功并保留新字段（含 Anthropic Bearer）。
    let arrived_nt = Arc::new(Notify::new());
    let gate_nt = Arc::new(Notify::new());
    let (ant_url, ant_reqs) = spawn_http_server(vec![MockReply::raw_gated(
        json_ok_http_response(
            &json!({ "data": [{ "id": "claude-v5" }], "has_more": false }).to_string(),
        ),
        Some(Arc::clone(&arrived_nt)),
        Some(Arc::clone(&gate_nt)),
    )])
    .await;
    let mut ant_in = custom_anthropic_profile_input(
        "ant-refresh",
        "原名",
        ant_url.clone(),
        AuthModeDto::Bearer,
        &["claude-old"],
        &[],
        Some("sk-ant-bearer-refresh-1"),
    );
    ant_in.max_output_tokens = Some(4096);
    runtime.save_provider_profile(ant_in).await.unwrap();

    let rt_nt = Arc::clone(&runtime);
    let ant_task = tokio::spawn(async move {
        rt_nt
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "ant-refresh".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), arrived_nt.notified())
        .await
        .expect("Anthropic 刷新请求应抵达 mock");
    let mut ant_edit = custom_anthropic_profile_input(
        "ant-refresh",
        "同步期间改名",
        ant_url,
        AuthModeDto::Bearer,
        &["claude-old"],
        &["claude-manual-added"],
        None,
    );
    ant_edit.max_output_tokens = Some(8192);
    runtime.save_provider_profile(ant_edit).await.unwrap();

    gate_nt.notify_one();
    let merged = ant_task.await.unwrap().unwrap();
    let ant_prof = merged
        .profiles
        .iter()
        .find(|p| p.id == "ant-refresh")
        .unwrap();
    assert_eq!(ant_prof.name, "同步期间改名");
    assert_eq!(ant_prof.max_output_tokens, Some(8192));
    assert_eq!(ant_prof.synced_models, vec!["claude-v5"]);
    assert_eq!(ant_prof.custom_models, vec!["claude-manual-added"]);
    assert_eq!(
        ant_reqs.lock().unwrap()[0]
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer sk-ant-bearer-refresh-1")
    );
}

#[tokio::test]
async fn refresh_provider_models_rejects_mid_flight_delete_url_and_protocol_mutations() {
    let tmp = temp_dir("t059-conflicts");
    let (rt_raw, _) = make_runtime(&tmp, "zach-agent-t059-conflicts");
    let runtime = Arc::new(rt_raw);

    let (arr_del, gate_del) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (arr_url, gate_url) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (arr_proto, gate_proto) = (Arc::new(Notify::new()), Arc::new(Notify::new()));

    let (mock_url, _) = spawn_http_server(vec![
        MockReply::raw_gated(
            json_ok_http_response(&json!({ "data": [{ "id": "stale-del" }] }).to_string()),
            Some(Arc::clone(&arr_del)),
            Some(Arc::clone(&gate_del)),
        ),
        MockReply::raw_gated(
            json_ok_http_response(&json!({ "data": [{ "id": "stale-url" }] }).to_string()),
            Some(Arc::clone(&arr_url)),
            Some(Arc::clone(&gate_url)),
        ),
        MockReply::raw_gated(
            json_ok_http_response(&json!({ "data": [{ "id": "stale-proto" }] }).to_string()),
            Some(Arc::clone(&arr_proto)),
            Some(Arc::clone(&gate_proto)),
        ),
    ])
    .await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-del",
            "待删配置",
            mock_url.clone(),
            &["m-del"],
            &[],
            Some("sk-del-key"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-bg",
            "后台刷新配置",
            mock_url.clone(),
            &["bg-fresh-model"],
            &["keep-bg-custom"],
            Some("sk-bg-key"),
        ))
        .await
        .unwrap();

    // 1. 挂起期间删除配置。
    let rt1 = Arc::clone(&runtime);
    let t1 = tokio::spawn(async move {
        rt1.refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-del".into(),
        })
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), arr_del.notified())
        .await
        .unwrap();
    runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p-del".into(),
        })
        .await
        .unwrap();
    let disk_del = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_del.notify_one();
    let err1 = t1.await.unwrap().unwrap_err();
    assert_eq!(err1.code, IpcErrorCode::InvalidInput);
    assert_eq!(err1.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(fs::read_to_string(tmp.providers_path()).unwrap(), disk_del);

    // 2. 挂起期间修改 baseUrl。
    let rt2 = Arc::clone(&runtime);
    let t2 = tokio::spawn(async move {
        rt2.refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-bg".into(),
        })
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), arr_url.notified())
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-bg",
            "后台刷新配置",
            format!("{mock_url}/changed-path"),
            &["bg-fresh-model"],
            &["keep-bg-custom"],
            None,
        ))
        .await
        .unwrap();
    let disk_url = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_url.notify_one();
    let err2 = t2.await.unwrap().unwrap_err();
    assert_eq!(err2.code, IpcErrorCode::InvalidInput);
    assert_eq!(err2.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(fs::read_to_string(tmp.providers_path()).unwrap(), disk_url);

    // 3. 挂起期间修改 protocol。
    let rt3 = Arc::clone(&runtime);
    let t3 = tokio::spawn(async move {
        rt3.refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-bg".into(),
        })
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), arr_proto.notified())
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_responses_profile_input(
            "p-bg",
            "后台刷新配置",
            format!("{mock_url}/changed-path"),
            &["bg-fresh-model"],
            &["keep-bg-custom"],
            None,
        ))
        .await
        .unwrap();
    let disk_proto = fs::read_to_string(tmp.providers_path()).unwrap();
    gate_proto.notify_one();
    let err3 = t3.await.unwrap().unwrap_err();
    assert_eq!(err3.code, IpcErrorCode::InvalidInput);
    assert_eq!(err3.message, "连接配置在同步期间已变更，请重试");
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_proto
    );
}

#[tokio::test]
async fn refresh_provider_models_redacts_401_and_rejects_oversize_without_disk_write() {
    let tmp = temp_dir("t059-errors");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t059-errors");

    let err_body = json!({
        "error": {
            "code": "invalid_api_key",
            "message": "bad key sk-secret-leak-t059-9999999999999"
        }
    })
    .to_string();
    let raw_401 = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err_body}",
        err_body.len()
    );
    let raw_oversize = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: application/json\r\n",
        "Content-Length: 3000000\r\n",
        "Connection: close\r\n\r\n"
    );
    let (mock_url, _) =
        spawn_http_server(vec![MockReply::raw(raw_401), MockReply::raw(raw_oversize)]).await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-err",
            "错误配置",
            mock_url,
            &["m-1"],
            &[],
            Some("sk-secret-leak-t059-9999999999999"),
        ))
        .await
        .unwrap();
    let disk_before = fs::read_to_string(tmp.providers_path()).unwrap();

    let err_401 = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-err".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err_401.code, IpcErrorCode::ProviderError);
    assert!(
        !err_401
            .message
            .contains("sk-secret-leak-t059-9999999999999")
    );
    assert!(err_401.message.contains("[REDACTED]"));
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before
    );

    let err_oversize = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-err".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err_oversize.code, IpcErrorCode::ProviderError);
    assert_eq!(
        fs::read_to_string(tmp.providers_path()).unwrap(),
        disk_before
    );
}
