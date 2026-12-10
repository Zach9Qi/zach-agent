use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use agent_runtime::{
    CancelRunAck, ChatRuntime, DeleteSessionAck, ModelRefDto, ReasoningEffortDto,
    ResolveApprovalAck, RuntimeStatusDto, SecurityPolicyDto, SessionDetailDto, SessionSummaryDto,
    StartRunAck, TerminalShellsDto,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::{Manager, WebviewWindow};
use zach_agent_lib::{KeychainCredentialStore, configure_builder};

use crate::common::http_mock::{anthropic_sse_text, spawn_sse_server};
use crate::common::{MemoryDriver, TempDir, no_proxy_client};

use super::support::{local_origin, make_invoke, remote_origin, temp_config_dir};

fn build_mock_app(
    tag: &str,
    service: &'static str,
) -> (TempDir, tauri::App<tauri::test::MockRuntime>) {
    let tmp = temp_config_dir(tag);
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(service, driver));
    let chat_runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造测试 ChatRuntime 失败");
    let app = configure_builder(tauri::test::mock_builder(), Some(chat_runtime))
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");
    (tmp, app)
}

fn invoke_local_ok<T: DeserializeOwned>(
    window: &WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: Value,
) -> T {
    tauri::test::get_ipc_response(window, make_invoke(cmd, local_origin(), body))
        .unwrap_or_else(|e| panic!("main 本地源调用 {cmd} 应通过 ACL，实际错误：{e}"))
        .deserialize()
        .unwrap_or_else(|e| panic!("反序列化 {cmd} 返回失败：{e}"))
}

fn invoke_local_business_err_code(
    window: &WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: Value,
) -> String {
    let err = tauri::test::get_ipc_response(window, make_invoke(cmd, local_origin(), body))
        .expect_err(&format!("预期 {cmd} 返回业务错误而非成功"));
    let val: Value =
        serde_json::from_str(&err.to_string()).expect("业务错误应为结构化 IpcError JSON");
    val["code"]
        .as_str()
        .expect("IpcError 应包含字符串 code 字段")
        .to_owned()
}

fn assert_acl_denied(
    window: &WebviewWindow<tauri::test::MockRuntime>,
    origin: tauri::Url,
    cmd: &str,
    body: Value,
    context: &str,
) {
    let err = tauri::test::get_ipc_response(window, make_invoke(cmd, origin, body))
        .expect_err(&format!("{context} 调用 {cmd} 必须被 ACL 拒绝"));
    let text = err.to_string();
    assert!(
        text.contains("not allowed") || text.contains("ACL") || text.contains("permission"),
        "{context} 调用 {cmd} 拒绝信息应来自 ACL，实际：{text}"
    );
}

fn save_acl_mock_profile(
    main_window: &WebviewWindow<tauri::test::MockRuntime>,
    base_url: &str,
) -> Value {
    invoke_local_ok(
        main_window,
        "save_provider_profile",
        json!({
            "input": {
                "id": "acl-mock",
                "name": "Anthropic",
                "preset": "custom",
                "custom": {
                    "protocol": "anthropic_messages",
                    "baseUrl": base_url,
                    "authMode": "api_key"
                },
                "syncedModels": [],
                "customModels": ["claude-sonnet-4-5"],
                "apiKey": "sk-ant-acl-test-123456",
                "activate": true,
                "preferredModel": "claude-sonnet-4-5"
            }
        }),
    )
}

fn all_acl_command_fixtures() -> Vec<(&'static str, Value)> {
    vec![
        ("app_info", json!({})),
        ("get_runtime_status", json!({})),
        (
            "save_provider_profile",
            json!({
                "input": { "id": "ant-1", "name": "Anthropic", "preset": "anthropic" }
            }),
        ),
        (
            "delete_provider_profile",
            json!({ "input": { "profileId": "ant-1" } }),
        ),
        (
            "set_active_model",
            json!({ "input": { "profileId": "ant-1", "model": "claude-sonnet-4-5" } }),
        ),
        (
            "set_reasoning_effort",
            json!({ "input": { "effort": "high" } }),
        ),
        (
            "set_model_favorite",
            json!({ "input": { "profileId": "ant-1", "model": "claude-sonnet-4-5", "favorite": true } }),
        ),
        ("set_max_steps", json!({ "input": { "maxSteps": 16 } })),
        ("get_terminal_shells", json!({})),
        ("set_terminal_shell", json!({ "input": { "shell": null } })),
        (
            "sync_provider_models",
            json!({ "input": { "preset": "anthropic" } }),
        ),
        (
            "refresh_provider_models",
            json!({ "input": { "profileId": "ant-1" } }),
        ),
        (
            "test_provider_model",
            json!({ "input": { "profileId": "ant-1", "preset": "anthropic", "model": "claude-sonnet-4-5" } }),
        ),
        ("get_security_policy", json!({})),
        (
            "save_security_policy",
            json!({
                "input": {
                    "builtinDefaults": {
                        "fileRead": "allow",
                        "fileList": "allow",
                        "fileWrite": "ask",
                        "fileEdit": "ask",
                        "terminalExec": "ask"
                    },
                    "customRules": [],
                    "deniedPathPatterns": []
                }
            }),
        ),
        (
            "send_message",
            json!({
                "input": { "sessionId": null, "content": "hi" },
                "onEvent": "__CHANNEL__:1"
            }),
        ),
        ("cancel_run", json!({ "input": { "sessionId": "s1" } })),
        ("list_sessions", json!({})),
        (
            "get_session_detail",
            json!({ "input": { "sessionId": "s1" } }),
        ),
        (
            "rename_session",
            json!({ "input": { "sessionId": "s1", "title": "新标题" } }),
        ),
        ("delete_session", json!({ "input": { "sessionId": "s1" } })),
        (
            "set_session_workspace",
            json!({ "input": { "sessionId": "s1", "workspaceRoot": null } }),
        ),
        (
            "resolve_approval",
            json!({
                "input": {
                    "sessionId": "s1",
                    "runId": "r1",
                    "toolUseId": "tu-1",
                    "decision": "once"
                }
            }),
        ),
        (
            "preview_rewind",
            json!({ "input": { "sessionId": "s1", "messageId": "s1:msg:0" } }),
        ),
        (
            "rewind_session",
            json!({ "input": { "sessionId": "s1", "messageId": "s1:msg:0" } }),
        ),
        (
            "compact_session",
            json!({ "input": { "sessionId": "s1", "focus": null } }),
        ),
        (
            "set_compaction_settings",
            json!({ "input": { "autoCompactEnabled": true, "autoCompactThresholdPercent": 80 } }),
        ),
    ]
}

#[test]
fn acl_allows_config_provider_shell_and_policy_commands_from_main_local_origin() {
    let (_tmp, app) = build_mock_app("acl-allow-cfg", "zach-agent-acl-cfg-test");
    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);

    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");

        let info_json: Value = invoke_local_ok(&main_window, "app_info", json!({}));
        assert_eq!(info_json["coreName"], "agent-core");

        let status_json: Value = invoke_local_ok(&main_window, "get_runtime_status", json!({}));
        assert_eq!(status_json["activeProfileId"], Value::Null);
        assert_eq!(status_json["activeModel"], Value::Null);
        assert_eq!(status_json["profiles"], json!([]));
        assert_eq!(
            status_json["providerPresets"]
                .as_array()
                .expect("providerPresets 应为数组")
                .len(),
            7
        );

        let saved_json = save_acl_mock_profile(&main_window, "http://127.0.0.1:9");
        let saved_mock = saved_json["profiles"]
            .as_array()
            .expect("profiles 应为数组")
            .iter()
            .find(|p| p["id"] == "acl-mock")
            .expect("应包含新建的 acl-mock 配置");
        assert_eq!(saved_mock["apiKeyConfigured"], true);

        let active_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_active_model",
            json!({ "input": { "profileId": "acl-mock", "model": "claude-sonnet-4-5" } }),
        );
        assert_eq!(
            active_dto.active_model.as_deref(),
            Some("claude-sonnet-4-5")
        );

        let effort_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_reasoning_effort",
            json!({ "input": { "effort": "high" } }),
        );
        assert_eq!(effort_dto.reasoning_effort, Some(ReasoningEffortDto::High));

        let fav_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_model_favorite",
            json!({
                "input": { "profileId": "acl-mock", "model": "claude-sonnet-4-5", "favorite": true }
            }),
        );
        assert_eq!(
            fav_dto.favorite_models,
            vec![ModelRefDto {
                profile_id: "acl-mock".into(),
                model: "claude-sonnet-4-5".into(),
            }]
        );
        assert!(
            fav_dto.recent_models.is_empty(),
            "仅切换选中模型不得写入最近使用记录"
        );

        let steps_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_max_steps",
            json!({ "input": { "maxSteps": 12 } }),
        );
        assert_eq!(steps_dto.max_steps, Some(12));

        let compact_cfg_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_compaction_settings",
            json!({ "input": { "autoCompactEnabled": false, "autoCompactThresholdPercent": 72 } }),
        );
        assert!(!compact_cfg_dto.auto_compact_enabled);
        assert_eq!(compact_cfg_dto.auto_compact_threshold_percent, 72);

        // 业务错误返回 INVALID_INPUT 证明 ACL 已放行且入参绑定正确。
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "delete_provider_profile",
                json!({ "input": { "profileId": "non-existent-profile" } }),
            ),
            "INVALID_INPUT"
        );
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "sync_provider_models",
                json!({ "input": { "preset": "anthropic", "apiKey": "" } }),
            ),
            "INVALID_INPUT"
        );
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "refresh_provider_models",
                json!({ "input": { "profileId": "non-existent-profile" } }),
            ),
            "INVALID_INPUT"
        );
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "test_provider_model",
                json!({ "input": { "preset": "anthropic", "model": "   " } }),
            ),
            "INVALID_INPUT"
        );

        let _shells_dto: TerminalShellsDto =
            invoke_local_ok(&main_window, "get_terminal_shells", json!({}));
        let set_shell_dto: TerminalShellsDto = invoke_local_ok(
            &main_window,
            "set_terminal_shell",
            json!({ "input": { "shell": null } }),
        );
        assert_eq!(set_shell_dto.selected, None);

        let policy_dto: SecurityPolicyDto =
            invoke_local_ok(&main_window, "get_security_policy", json!({}));
        assert!(policy_dto.enable_high_risk_command_baseline);

        let saved_policy: SecurityPolicyDto = invoke_local_ok(
            &main_window,
            "save_security_policy",
            json!({
                "input": {
                    "builtinDefaults": {
                        "fileRead": "allow",
                        "fileList": "allow",
                        "fileWrite": "ask",
                        "fileEdit": "ask",
                        "terminalExec": "ask"
                    },
                    "customRules": [],
                    "deniedPathPatterns": ["**/.env"]
                }
            }),
        );
        assert_eq!(saved_policy.denied_path_patterns, vec!["**/.env"]);

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成配置/策略类 ACL 正向断言"
    );
}

#[test]
fn acl_allows_chat_session_approval_rewind_and_window_commands_from_main_local_origin() {
    // 启本地最小 SSE 应答服务器，验证 send_message 在真实 mock_builder + ACL 下走完命令绑定与通道反序列化。
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (base_url, _recorded) = rt.block_on(spawn_sse_server(vec![anthropic_sse_text("ok")]));

    let (_tmp, app) = build_mock_app("acl-allow-chat", "zach-agent-acl-chat-test");
    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);

    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");
        let _ = save_acl_mock_profile(&main_window, &base_url);

        let ack: StartRunAck = invoke_local_ok(
            &main_window,
            "send_message",
            json!({
                "input": { "sessionId": null, "content": "ping" },
                "onEvent": "__CHANNEL__:1"
            }),
        );
        assert!(!ack.session_id.is_empty());
        assert!(!ack.run_id.is_empty());

        let _cancel_ack: CancelRunAck = invoke_local_ok(
            &main_window,
            "cancel_run",
            json!({ "input": { "sessionId": ack.session_id, "runId": ack.run_id } }),
        );

        let sessions: Vec<SessionSummaryDto> =
            invoke_local_ok(&main_window, "list_sessions", json!({}));
        assert!(
            sessions.iter().any(|s| s.id == ack.session_id),
            "list_sessions 应包含新建会话"
        );

        let detail: SessionDetailDto = invoke_local_ok(
            &main_window,
            "get_session_detail",
            json!({ "input": { "sessionId": ack.session_id } }),
        );
        assert_eq!(detail.session.id, ack.session_id);

        let renamed: SessionSummaryDto = invoke_local_ok(
            &main_window,
            "rename_session",
            json!({ "input": { "sessionId": ack.session_id, "title": "ACL 重命名测试" } }),
        );
        assert_eq!(renamed.title, "ACL 重命名测试");

        let delete_ack: DeleteSessionAck = invoke_local_ok(
            &main_window,
            "delete_session",
            json!({ "input": { "sessionId": "non-existent-acl-session" } }),
        );
        assert!(!delete_ack.deleted);

        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "set_session_workspace",
                json!({ "input": { "sessionId": "non-existent-acl-session", "workspaceRoot": null } }),
            ),
            "INVALID_INPUT"
        );

        let resolve_ack: ResolveApprovalAck = invoke_local_ok(
            &main_window,
            "resolve_approval",
            json!({
                "input": {
                    "sessionId": ack.session_id,
                    "runId": "run-not-matching",
                    "toolUseId": "tu-1",
                    "decision": "once"
                }
            }),
        );
        assert!(!resolve_ack.resolved);

        for cmd in ["preview_rewind", "rewind_session"] {
            assert_eq!(
                invoke_local_business_err_code(
                    &main_window,
                    cmd,
                    json!({
                        "input": {
                            "sessionId": "non-existent-acl-session",
                            "messageId": "non-existent-acl-session:msg:0"
                        }
                    }),
                ),
                "INVALID_INPUT"
            );
        }
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "compact_session",
                json!({ "input": { "sessionId": "non-existent-acl-session" } }),
            ),
            "INVALID_INPUT"
        );

        // main 本地源调用 plugin:window|is_maximized 应通过 ACL，供自绘标题栏同步最大化/还原图标。
        let is_max: bool = invoke_local_ok(
            &main_window,
            "plugin:window|is_maximized",
            json!({ "label": "main" }),
        );
        assert!(!is_max);

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成对话/会话类 ACL 正向断言"
    );

    rt.shutdown_background();
}

#[test]
fn acl_rejects_non_main_window_remote_origin_and_undeclared_event_listen() {
    let (_tmp, app) = build_mock_app("acl-deny", "zach-agent-acl-deny");
    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);

    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");
        let secondary_window =
            tauri::WebviewWindowBuilder::new(app_handle, "secondary", Default::default())
                .build()
                .expect("创建辅助窗口失败");

        let all_commands = all_acl_command_fixtures();
        for (cmd, body) in &all_commands {
            assert_acl_denied(
                &secondary_window,
                local_origin(),
                cmd,
                body.clone(),
                "非 main 窗口",
            );
            assert_acl_denied(
                &main_window,
                remote_origin(),
                cmd,
                body.clone(),
                "远端 Origin",
            );
        }

        // 未声明的 plugin:event|listen、plugin:dialog|save 与越权窗口/来源调用必须被 ACL 拒绝。
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:event|listen",
            json!({ "event": "chat-stream", "target": { "kind": "Any" }, "handler": 1 }),
            "main 本地源未声明事件监听",
        );
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:dialog|save",
            json!({}),
            "main 本地源未声明 dialog|save",
        );
        assert_acl_denied(
            &secondary_window,
            local_origin(),
            "plugin:dialog|open",
            json!({}),
            "非 main 窗口",
        );
        assert_acl_denied(
            &secondary_window,
            local_origin(),
            "plugin:window|is_maximized",
            json!({ "label": "secondary" }),
            "非 main 窗口",
        );
        assert_acl_denied(
            &main_window,
            remote_origin(),
            "plugin:window|is_maximized",
            json!({ "label": "main" }),
            "远端 Origin",
        );

        verified_cb.store(true, Ordering::SeqCst);
        secondary_window.close().expect("关闭辅助测试窗口失败");
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成 ACL 负向断言"
    );
}
