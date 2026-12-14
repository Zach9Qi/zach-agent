use std::fs;
use std::sync::Arc;

use agent_runtime::{
    AuthModeDto, ChatRuntime, DefaultModelModeDto, DeleteProviderProfileInput, IpcErrorCode,
    ModelRefDto, ProtocolKindDto, ProviderPresetIdDto, ReasoningEffortDto,
    RefreshProviderModelsInput, SendMessageInput, SetActiveModelInput, SetDefaultModelPolicyInput,
    SetDefaultReasoningEffortInput, SetReasoningEffortInput,
};
use serde_json::{Value, json};

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, capture_channel, json_ok_http_response, openai_chat_sse_text,
    spawn_http_server,
};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    custom_anthropic_profile_input, custom_chat_profile_input, make_runtime, preset_profile_input,
    temp_dir,
};

#[tokio::test]
async fn fresh_runtime_defaults_to_recent_and_high_without_disk_writes_and_isolates_memory_effort()
{
    let tmp = temp_dir("t147-effort-isolation");
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t147-effort");

    // 1. 空目录启动默认 recent / null / high / high，零磁盘写入。
    let initial = runtime.get_runtime_status().await;
    assert_eq!(initial.default_model_mode, DefaultModelModeDto::Recent);
    assert_eq!(initial.default_model, None);
    assert_eq!(
        initial.default_reasoning_effort,
        Some(ReasoningEffortDto::High)
    );
    assert_eq!(initial.reasoning_effort, Some(ReasoningEffortDto::High));
    assert!(!tmp.providers_path().exists());
    assert!(!tmp.settings_path().exists());

    // 2. set_reasoning_effort 仅修改内存态，不写 settings.json 且不影响 defaultReasoningEffort。
    let mem_low = runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Low),
        })
        .await
        .unwrap();
    assert_eq!(mem_low.reasoning_effort, Some(ReasoningEffortDto::Low));
    assert_eq!(
        mem_low.default_reasoning_effort,
        Some(ReasoningEffortDto::High)
    );
    assert!(
        !tmp.settings_path().exists(),
        "set_reasoning_effort 不得写盘 settings.json"
    );

    // 3. set_default_reasoning_effort 只写 settings.json，不跨写 providers.json 且不覆盖运行态思考等级。
    for bad in [ReasoningEffortDto::Off, ReasoningEffortDto::Minimal] {
        assert_eq!(
            runtime
                .set_default_reasoning_effort(SetDefaultReasoningEffortInput { effort: Some(bad) })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert!(!tmp.settings_path().exists());

    let updated_default = runtime
        .set_default_reasoning_effort(SetDefaultReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Medium),
        })
        .await
        .unwrap();
    assert_eq!(
        updated_default.default_reasoning_effort,
        Some(ReasoningEffortDto::Medium)
    );
    assert_eq!(
        updated_default.reasoning_effort,
        Some(ReasoningEffortDto::Low),
        "修改默认思考等级不得强改进行中会话的当前思考等级"
    );
    assert!(!tmp.providers_path().exists());
    let disk_settings: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_settings["defaultReasoningEffort"], json!("medium"));

    // 4. apply_chat_defaults 将内存态重置为持久化默认思考等级，且空 providers 不写盘。
    let applied = runtime.apply_chat_defaults().await.unwrap();
    assert_eq!(applied.reasoning_effort, Some(ReasoningEffortDto::Medium));
    assert!(!tmp.providers_path().exists());

    // 5. 显式设为关闭（null）并在重启后由新运行时继承。
    let default_off = runtime
        .set_default_reasoning_effort(SetDefaultReasoningEffortInput { effort: None })
        .await
        .unwrap();
    assert_eq!(default_off.default_reasoning_effort, None);
    let (reloaded, _) = make_runtime(&tmp, "zach-agent-t147-effort-reload");
    let reloaded_status = reloaded.get_runtime_status().await;
    assert_eq!(reloaded_status.default_reasoning_effort, None);
    assert_eq!(reloaded_status.reasoning_effort, None);
}

#[tokio::test]
async fn send_message_reads_in_memory_reasoning_effort_and_resets_on_apply_chat_defaults() {
    let tmp = temp_dir("t147-turn-effort");
    let (url, recorded) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("turn-low")),
        MockReply::sse(anthropic_sse_text("turn-default-high")),
    ])
    .await;

    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t147-turn-effort",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).unwrap();

    runtime
        .save_provider_profile(custom_anthropic_profile_input(
            "ant-1",
            "Anthropic",
            url,
            AuthModeDto::ApiKey,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-ant-t147"),
        ))
        .await
        .unwrap();

    // 运行态切到 low（不写盘），发起一轮验证请求体带 low。
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::Low),
        })
        .await
        .unwrap();
    assert!(!tmp.settings_path().exists());

    let (ch1, _) = capture_channel(None);
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第一轮".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();
    h1.await.unwrap();

    // 模拟新建对话调用 apply_chat_defaults：恢复默认思考等级 high。
    let reset = runtime.apply_chat_defaults().await.unwrap();
    assert_eq!(reset.reasoning_effort, Some(ReasoningEffortDto::High));

    let (ch2, _) = capture_channel(None);
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第二轮".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    h2.await.unwrap();

    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].body_json()["output_config"]["effort"], "low");
    assert_eq!(reqs[1].body_json()["output_config"]["effort"], "high");
}

#[tokio::test]
async fn default_model_policy_validation_startup_apply_and_no_hijack_on_new_profile() {
    let tmp = temp_dir("t147-policy-routing");
    let (chat_url, _) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "gpt-5",
        "recent-used",
    ))])
    .await;
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t147-policy");

    // 1. 首次接入含模型服务商自动补齐活跃模型；新增第 2 个服务商不得抢切活跃模型。
    let s1 = runtime
        .save_provider_profile(preset_profile_input(
            "p1",
            "P1",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5", "claude-opus-4-1"],
            &[],
            Some("sk-p1"),
        ))
        .await
        .unwrap();
    assert_eq!(s1.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(s1.active_model.as_deref(), Some("claude-sonnet-4-5"));

    let s2 = runtime
        .save_provider_profile(custom_chat_profile_input(
            "p2",
            "P2",
            chat_url,
            &["gpt-5"],
            &[],
            Some("sk-p2"),
        ))
        .await
        .unwrap();
    assert_eq!(s2.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(
        s2.active_model.as_deref(),
        Some("claude-sonnet-4-5"),
        "新增服务商不得自动抢切当前活跃模型"
    );

    // 2. set_default_model_policy 入参校验。
    for bad in [
        SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: None,
        },
        SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: Some(ModelRefDto {
                profile_id: "p1".into(),
                model: "not-exist".into(),
            }),
        },
        SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Recent,
            default_model: Some(ModelRefDto {
                profile_id: "p1".into(),
                model: "claude-sonnet-4-5".into(),
            }),
        },
    ] {
        assert_eq!(
            runtime
                .set_default_model_policy(bad)
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }

    // 3. 在 recent 模式下用 p2/gpt-5 发送一轮记入 recentModels，再临时切回 p1；apply_chat_defaults 与重启均切回 recentModels[0]。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p2".into(),
            model: "gpt-5".into(),
        })
        .await
        .unwrap();
    let (ch, _) = capture_channel(None);
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "记录最近模型".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    handle.await.unwrap();

    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p1".into(),
            model: "claude-opus-4-1".into(),
        })
        .await
        .unwrap();
    let (restarted_recent, _) = make_runtime(&tmp, "zach-agent-t147-policy-recent-reload");
    let st_recent = restarted_recent.get_runtime_status().await;
    assert_eq!(st_recent.active_profile_id.as_deref(), Some("p2"));
    assert_eq!(st_recent.active_model.as_deref(), Some("gpt-5"));

    let applied_recent = runtime.apply_chat_defaults().await.unwrap();
    assert_eq!(applied_recent.active_profile_id.as_deref(), Some("p2"));
    assert_eq!(applied_recent.active_model.as_deref(), Some("gpt-5"));

    // 4. 切换为 manual 指定 p1/claude-opus-4-1：不抢切已有活跃模型 p2/gpt-5，但在 apply_chat_defaults 与重启后套用。
    let set_manual = runtime
        .set_default_model_policy(SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: Some(ModelRefDto {
                profile_id: "p1".into(),
                model: "claude-opus-4-1".into(),
            }),
        })
        .await
        .unwrap();
    assert_eq!(set_manual.default_model_mode, DefaultModelModeDto::Manual);
    assert_eq!(set_manual.active_profile_id.as_deref(), Some("p2"));
    assert_eq!(set_manual.active_model.as_deref(), Some("gpt-5"));

    let (restarted_manual, _) = make_runtime(&tmp, "zach-agent-t147-policy-manual-reload");
    let st_manual = restarted_manual.get_runtime_status().await;
    assert_eq!(st_manual.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(st_manual.active_model.as_deref(), Some("claude-opus-4-1"));

    let applied_manual = runtime.apply_chat_defaults().await.unwrap();
    assert_eq!(applied_manual.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(
        applied_manual.active_model.as_deref(),
        Some("claude-opus-4-1")
    );
}

#[tokio::test]
async fn manual_default_invalidation_clears_without_fallback_across_delete_edit_refresh_and_restart()
 {
    let tmp = temp_dir("t147-manual-invalidation");
    let (refresh_url, _) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "m-new-only" }] }).to_string(),
    ))])
    .await;
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t147-manual-inv");

    runtime
        .save_provider_profile(preset_profile_input(
            "p-keep",
            "保留服务商",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-keep"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-target",
            "手工目标网关",
            refresh_url.clone(),
            &["m-old", "m-other"],
            &[],
            Some("sk-target"),
        ))
        .await
        .unwrap();

    // 1. 绑定 manual -> p-target/m-old，经 refresh_provider_models 下线 m-old -> 清空绑定与活跃模型，绝不回退到 m-new-only 或 p-keep。
    runtime
        .set_default_model_policy(SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: Some(ModelRefDto {
                profile_id: "p-target".into(),
                model: "m-old".into(),
            }),
        })
        .await
        .unwrap();
    runtime.apply_chat_defaults().await.unwrap();

    let after_refresh = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-target".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        after_refresh.default_model_mode,
        DefaultModelModeDto::Manual
    );
    assert_eq!(after_refresh.default_model, None);
    assert_eq!(after_refresh.active_profile_id, None);
    assert_eq!(after_refresh.active_model, None);

    // 失效态下新增其他服务商、执行 apply_chat_defaults 或重启均不得静默回退。
    let after_add = runtime
        .save_provider_profile(preset_profile_input(
            "p-extra",
            "新增服务商",
            ProviderPresetIdDto::Openai,
            &["gpt-5"],
            &[],
            Some("sk-extra"),
        ))
        .await
        .unwrap();
    assert_eq!(after_add.active_profile_id, None);
    assert_eq!(after_add.active_model, None);

    let after_apply = runtime.apply_chat_defaults().await.unwrap();
    assert_eq!(after_apply.active_profile_id, None);
    assert_eq!(after_apply.active_model, None);

    let (restarted, _) = make_runtime(&tmp, "zach-agent-t147-manual-inv-reload");
    let reloaded = restarted.get_runtime_status().await;
    assert_eq!(reloaded.default_model_mode, DefaultModelModeDto::Manual);
    assert_eq!(reloaded.default_model, None);
    assert_eq!(reloaded.active_profile_id, None);
    assert_eq!(reloaded.active_model, None);

    // 2. 重新手工指定到 p-target/m-new-only：因为当前活跃槽位为空，顺带补齐活跃模型。
    let rebound = runtime
        .set_default_model_policy(SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: Some(ModelRefDto {
                profile_id: "p-target".into(),
                model: "m-new-only".into(),
            }),
        })
        .await
        .unwrap();
    assert_eq!(rebound.active_profile_id.as_deref(), Some("p-target"));
    assert_eq!(rebound.active_model.as_deref(), Some("m-new-only"));

    // 3. 删除 p-target -> 清空绑定与活跃模型，不回退 p-keep / p-extra。
    let after_delete = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p-target".into(),
        })
        .await
        .unwrap();
    assert_eq!(after_delete.default_model_mode, DefaultModelModeDto::Manual);
    assert_eq!(after_delete.default_model, None);
    assert_eq!(after_delete.active_profile_id, None);
    assert_eq!(after_delete.active_model, None);

    // 4. 改回 recent 时，若活跃槽位为空立即补齐可用模型。
    let back_recent = runtime
        .set_default_model_policy(SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Recent,
            default_model: None,
        })
        .await
        .unwrap();
    assert_eq!(back_recent.default_model_mode, DefaultModelModeDto::Recent);
    assert_eq!(back_recent.default_model, None);
    assert_eq!(back_recent.active_profile_id.as_deref(), Some("p-keep"));
    assert_eq!(
        back_recent.active_model.as_deref(),
        Some("claude-sonnet-4-5")
    );
    let _ = ProtocolKindDto::OpenAiChatCompletions;
}

#[tokio::test]
async fn manual_default_still_valid_recovers_active_when_temporary_active_provider_or_model_is_removed()
 {
    let tmp = temp_dir("t147-manual-recover-active");
    let (refresh_url, _) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "m-other-only" }] }).to_string(),
    ))])
    .await;
    let (runtime, _) = make_runtime(&tmp, "zach-agent-t147-manual-recover");

    runtime
        .save_provider_profile(preset_profile_input(
            "p-default",
            "默认服务商",
            ProviderPresetIdDto::Anthropic,
            &["claude-sonnet-4-5"],
            &[],
            Some("sk-default"),
        ))
        .await
        .unwrap();
    runtime
        .save_provider_profile(custom_chat_profile_input(
            "p-temp",
            "临时服务商",
            refresh_url,
            &["m-temp", "m-other-only"],
            &[],
            Some("sk-temp"),
        ))
        .await
        .unwrap();

    // 1. 绑定 manual -> p-default/claude-sonnet-4-5，再临时切换到 p-temp/m-temp。
    runtime
        .set_default_model_policy(SetDefaultModelPolicyInput {
            mode: DefaultModelModeDto::Manual,
            default_model: Some(ModelRefDto {
                profile_id: "p-default".into(),
                model: "claude-sonnet-4-5".into(),
            }),
        })
        .await
        .unwrap();
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p-temp".into(),
            model: "m-temp".into(),
        })
        .await
        .unwrap();

    // 2. 刷新下线临时模型 m-temp：因 manual 默认模型仍有效，活跃模型回落至 p-default/claude-sonnet-4-5。
    let after_refresh = runtime
        .refresh_provider_models(RefreshProviderModelsInput {
            profile_id: "p-temp".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        after_refresh.default_model_mode,
        DefaultModelModeDto::Manual
    );
    assert_eq!(
        after_refresh.default_model,
        Some(ModelRefDto {
            profile_id: "p-default".into(),
            model: "claude-sonnet-4-5".into(),
        })
    );
    assert_eq!(
        after_refresh.active_profile_id.as_deref(),
        Some("p-default")
    );
    assert_eq!(
        after_refresh.active_model.as_deref(),
        Some("claude-sonnet-4-5")
    );

    // 3. 再次临时切换到 p-temp/m-other-only 后删除 p-temp：同样回落至 p-default/claude-sonnet-4-5。
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p-temp".into(),
            model: "m-other-only".into(),
        })
        .await
        .unwrap();
    let after_delete = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p-temp".into(),
        })
        .await
        .unwrap();
    assert_eq!(after_delete.default_model_mode, DefaultModelModeDto::Manual);
    assert_eq!(after_delete.active_profile_id.as_deref(), Some("p-default"));
    assert_eq!(
        after_delete.active_model.as_deref(),
        Some("claude-sonnet-4-5")
    );
}
