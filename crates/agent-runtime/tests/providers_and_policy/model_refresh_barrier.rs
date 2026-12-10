use std::sync::Arc;
use std::time::Duration;

use agent_core::CredentialStore;
use agent_runtime::{
    AuthModeDto, ChatRuntime, DeleteProviderProfileInput, IpcErrorCode, RefreshProviderModelsInput,
    profile_credential_key,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, json_ok_http_response, spawn_http_server};
use crate::common::no_proxy_client;

use super::support::{
    GatedCredentialStore, custom_anthropic_profile_input, custom_chat_profile_input, temp_dir,
};

#[tokio::test]
async fn refresh_provider_models_write_lock_barrier_blocks_keychain_toctou() {
    let tmp = temp_dir("t059-toctou-barrier");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "should-never-be-called" }] }).to_string(),
    ))])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "new-host-unused" }] }).to_string(),
    ))])
    .await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-race",
            "跨源竞态配置",
            old_url,
            &["m-old"],
            &[],
            Some("sk-old-relay"),
        ))
        .await
        .unwrap();

    let race_key = profile_credential_key("p-race");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let save_task = tokio::spawn(async move {
        rt_save
            .save_provider_profile(custom_chat_profile_input(
                "p-race",
                "切到新主机",
                new_url,
                &["m-old"],
                &[],
                Some("sk-new-official"),
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .expect("save_provider_profile 应已写新密钥并挂起");

    let rt_refresh = Arc::clone(&runtime);
    let refresh_task = tokio::spawn(async move {
        rt_refresh
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-race".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .expect("refresh 应已读出新密钥并进入写锁屏障");

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!refresh_task.is_finished());
    assert!(old_reqs.lock().unwrap().is_empty());

    set_release.notify_waiters();
    save_task.await.unwrap().unwrap();
    let race_err = refresh_task.await.unwrap().unwrap_err();
    assert_eq!(race_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(race_err.message, "连接配置在同步期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn refresh_provider_models_blocks_mid_read_delete_and_auth_mode_change() {
    let tmp = temp_dir("t059-toctou-midread");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "unused" }] }).to_string(),
    ))])
    .await;

    // get_secret 挂起期间删除配置（读前与读后两条路径）。
    for (idx, read_before_wait) in [false, true].into_iter().enumerate() {
        let pid = format!("p-get-del-{idx}");
        runtime
            .save_provider_profile(custom_chat_profile_input(
                &pid,
                "读密钥期删除",
                old_url.clone(),
                &["m-1"],
                &[],
                Some("sk-del-key"),
            ))
            .await
            .unwrap();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        creds.arm_get_block(
            &profile_credential_key(&pid),
            read_before_wait,
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let rt_del = Arc::clone(&runtime);
        let pid_task = pid.clone();
        let del_task = tokio::spawn(async move {
            rt_del
                .refresh_provider_models(RefreshProviderModelsInput {
                    profile_id: pid_task,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        runtime
            .delete_provider_profile(DeleteProviderProfileInput { profile_id: pid })
            .await
            .unwrap();
        release.notify_waiters();
        let del_err = del_task.await.unwrap().unwrap_err();
        assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
        assert_eq!(del_err.message, "连接配置在同步期间已变更，请重试");
        assert!(old_reqs.lock().unwrap().is_empty());
    }

    // get_secret 挂起期间同源修改 Anthropic authMode。
    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "p-get-auth",
            "读密钥期改认证模式",
            old_url.clone(),
            AuthModeDto::ApiKey,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-ant-auth-1"),
        ))
        .await
        .unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    creds.arm_get_block(
        &profile_credential_key("p-get-auth"),
        true,
        Arc::clone(&entered),
        Arc::clone(&release),
    );
    let rt_auth = Arc::clone(&runtime);
    let auth_task = tokio::spawn(async move {
        rt_auth
            .refresh_provider_models(RefreshProviderModelsInput {
                profile_id: "p-get-auth".into(),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "p-get-auth",
            "读密钥期改认证模式",
            old_url,
            AuthModeDto::Bearer,
            &["claude-sonnet-4-5"],
            &[],
            None,
        ))
        .await
        .unwrap();
    release.notify_waiters();
    let auth_err = auth_task.await.unwrap().unwrap_err();
    assert_eq!(auth_err.code, IpcErrorCode::InvalidInput);
    assert_eq!(auth_err.message, "连接配置在同步期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
}
