use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use agent_runtime::{
    CancelRunAck, ChatRuntime, DeleteSessionAck, ModelRefDto, PickedImageFilesDto,
    ReasoningEffortDto, ResolveApprovalAck, RuntimeStatusDto, SecurityPolicyDto, SessionDetailDto,
    SessionSummaryDto, StartRunAck, TerminalSessionDto, TerminalShellsDto, TerminalSnapshotDto,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::{Manager, WebviewWindow};
use zach_agent_lib::{KeychainCredentialStore, configure_builder, handle_run_event};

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

fn is_acl_error_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("not allowed") || text.contains("ACL") || lower.contains("permission")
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
        is_acl_error_text(&text),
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
                "apiKey": "sk-ant-acl-test-123456"
            }
        }),
    )
}

fn permission_to_acl_fixture(
    permission: &str,
    label: &str,
    positive_safe_arg: bool,
) -> (&'static str, Value) {
    match permission {
        "core:window:allow-start-dragging" => {
            ("plugin:window|start_dragging", json!({ "label": label }))
        }
        "core:window:allow-minimize" => ("plugin:window|minimize", json!({ "label": label })),
        "core:window:allow-toggle-maximize" => {
            ("plugin:window|toggle_maximize", json!({ "label": label }))
        }
        "core:window:allow-internal-toggle-maximize" => (
            "plugin:window|internal_toggle_maximize",
            json!({ "label": label }),
        ),
        "core:window:allow-is-maximized" => {
            ("plugin:window|is_maximized", json!({ "label": label }))
        }
        "core:window:allow-close" => ("plugin:window|close", json!({ "label": label })),
        "core:window:allow-set-background-color" => (
            "plugin:window|set_background_color",
            json!({ "label": label, "value": "#161920" }),
        ),
        "core:webview:allow-set-webview-background-color" => (
            "plugin:webview|set_webview_background_color",
            json!({ "label": label, "value": "#161920" }),
        ),
        "core:event:allow-listen" => (
            "plugin:event|listen",
            json!({ "event": "tauri://drag-drop", "target": { "kind": "Webview", "label": label }, "handler": 1 }),
        ),
        "core:event:allow-unlisten" => (
            "plugin:event|unlisten",
            json!({ "event": "tauri://drag-drop", "eventId": 1 }),
        ),
        // 正向仅校验 ACL 放行与入参解析边界（传非对象/非法类型阻断触发宿主机系统文件框或外部浏览器）。
        "dialog:allow-open" => (
            "plugin:dialog|open",
            if positive_safe_arg {
                json!({ "options": 123 })
            } else {
                json!({ "options": {} })
            },
        ),
        "opener:allow-open-url" => (
            "plugin:opener|open_url",
            if positive_safe_arg {
                json!({ "url": 123 })
            } else {
                json!({ "url": "https://example.com" })
            },
        ),
        other => panic!("未映射 ACL 夹具的 capability 权限：{other}"),
    }
}

fn all_window_and_plugin_acl_fixtures(
    label: &str,
    positive_safe_arg: bool,
) -> Vec<(&'static str, Value)> {
    let mut fixtures: Vec<(&'static str, Value)> =
        crate::config_contract::EXPECTED_WINDOW_PERMISSIONS
            .iter()
            .chain(crate::config_contract::EXPECTED_PLUGIN_PERMISSIONS.iter())
            .map(|perm| permission_to_acl_fixture(perm, label, positive_safe_arg))
            .collect();
    // close 会关闭 main 测试窗口，正向顺序执行时必须放到最后。
    fixtures.sort_by_key(|(cmd, _)| u8::from(*cmd == "plugin:window|close"));
    fixtures
}

fn assert_acl_not_denied(window: &WebviewWindow<tauri::test::MockRuntime>, cmd: &str, body: Value) {
    if let Err(err) = tauri::test::get_ipc_response(window, make_invoke(cmd, local_origin(), body))
    {
        let text = err.to_string();
        assert!(
            !is_acl_error_text(&text),
            "main 本地源调用 {cmd} 应通过 ACL，却收到权限拒绝：{text}"
        );
    }
}

fn all_acl_command_fixtures() -> Vec<(&'static str, Value)> {
    let bad_img = json!({ "input": { "source": { "kind": "blob_ref", "sha256": "invalid" } } });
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
            "set_default_model_policy",
            json!({ "input": { "mode": "recent", "defaultModel": null } }),
        ),
        (
            "set_default_reasoning_effort",
            json!({ "input": { "effort": "high" } }),
        ),
        ("apply_chat_defaults", json!({})),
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
            json!({ "input": { "defaultMode": "auto_edit", "protectedPaths": [] } }),
        ),
        (
            "revoke_workspace_trust",
            json!({ "input": { "workspaceKey": "/repo/app", "target": { "kind": "all" } } }),
        ),
        (
            "send_message",
            json!({ "input": { "sessionId": null, "content": "hi" }, "onEvent": "__CHANNEL__:1" }),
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
            "set_session_approval_mode",
            json!({ "input": { "sessionId": "s1", "approvalMode": "auto_edit" } }),
        ),
        (
            "resolve_approval",
            json!({ "input": { "sessionId": "s1", "runId": "r1", "toolUseId": "tu-1", "decision": { "kind": "approve_once" } } }),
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
        ("pick_image_files", json!({ "input": {} })),
        ("read_image_files", json!({ "input": { "paths": [] } })),
        ("copy_image", bad_img.clone()),
        ("save_image", bad_img),
        ("terminal_create", json!({ "input": {} })),
        (
            "terminal_attach",
            json!({ "input": { "terminalId": "term_1" }, "onData": "__CHANNEL__:2" }),
        ),
        (
            "terminal_watch_status",
            json!({ "onStatus": "__CHANNEL__:3" }),
        ),
        (
            "terminal_write_input",
            json!({ "input": { "terminalId": "term_1", "data": "echo hi\r" } }),
        ),
        (
            "terminal_resize",
            json!({ "input": { "terminalId": "term_1", "cols": 100, "rows": 30 } }),
        ),
        (
            "terminal_close",
            json!({ "input": { "terminalId": "term_1" } }),
        ),
        ("terminal_list_sessions", json!({})),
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
        assert_eq!(status_json["defaultModelMode"], json!("recent"));
        assert_eq!(status_json["defaultModel"], Value::Null);
        assert_eq!(status_json["defaultReasoningEffort"], json!("high"));
        assert_eq!(status_json["reasoningEffort"], json!("high"));
        assert_eq!(status_json["profiles"], json!([]));
        assert_eq!(status_json["providerPresets"].as_array().unwrap().len(), 7);

        let saved_json = save_acl_mock_profile(&main_window, "http://127.0.0.1:9");
        assert_eq!(
            saved_json["profiles"].as_array().unwrap()[0]["apiKeyConfigured"],
            true
        );

        let active_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_active_model",
            json!({ "input": { "profileId": "acl-mock", "model": "claude-sonnet-4-5" } }),
        );
        assert_eq!(active_dto.active_model.as_deref(), Some("claude-sonnet-4-5"));

        let effort_dto: RuntimeStatusDto = invoke_local_ok(
            &main_window,
            "set_reasoning_effort",
            json!({ "input": { "effort": "low" } }),
        );
        assert_eq!(effort_dto.reasoning_effort, Some(ReasoningEffortDto::Low));
        let p_in = json!({ "input": { "mode": "manual", "defaultModel": { "profileId": "acl-mock", "model": "claude-sonnet-4-5" } } });
        let policy_dto: RuntimeStatusDto = invoke_local_ok(&main_window, "set_default_model_policy", p_in);
        assert_eq!(policy_dto.default_model_mode, agent_runtime::DefaultModelModeDto::Manual);
        let bad_p = json!({ "input": { "mode": "manual", "defaultModel": null } });
        assert_eq!(invoke_local_business_err_code(&main_window, "set_default_model_policy", bad_p), "INVALID_INPUT");
        let def_e: RuntimeStatusDto = invoke_local_ok(&main_window, "set_default_reasoning_effort", json!({ "input": { "effort": "medium" } }));
        assert_eq!(def_e.default_reasoning_effort, Some(ReasoningEffortDto::Medium));
        let applied: RuntimeStatusDto = invoke_local_ok(&main_window, "apply_chat_defaults", json!({}));
        assert_eq!(applied.reasoning_effort, Some(ReasoningEffortDto::Medium));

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

        assert_acl_allows_terminal_and_policy_commands(&main_window);
        assert_acl_allows_attachment_commands(&main_window);

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成配置/策略类 ACL 正向断言"
    );
}

fn assert_acl_allows_terminal_and_policy_commands(
    main_window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
) {
    let _shells_dto: TerminalShellsDto =
        invoke_local_ok(main_window, "get_terminal_shells", json!({}));
    let set_shell_dto: TerminalShellsDto = invoke_local_ok(
        main_window,
        "set_terminal_shell",
        json!({ "input": { "shell": null } }),
    );
    assert_eq!(set_shell_dto.selected, None);

    let policy_dto: SecurityPolicyDto =
        invoke_local_ok(main_window, "get_security_policy", json!({}));
    assert_eq!(
        policy_dto.default_mode,
        agent_runtime::ApprovalMode::AutoEdit
    );

    let saved_policy: SecurityPolicyDto = invoke_local_ok(
        main_window,
        "save_security_policy",
        json!({
            "input": {
                "defaultMode": "read_only",
                "protectedPaths": ["**/.env"]
            }
        }),
    );
    assert_eq!(
        saved_policy.default_mode,
        agent_runtime::ApprovalMode::ReadOnly
    );
    assert_eq!(saved_policy.protected_paths, vec!["**/.env"]);

    let revoked_policy: SecurityPolicyDto = invoke_local_ok(
        main_window,
        "revoke_workspace_trust",
        json!({
            "input": {
                "workspaceKey": "/nonexistent/acl-workspace",
                "target": { "kind": "all" }
            }
        }),
    );
    assert_eq!(revoked_policy.protected_paths, vec!["**/.env"]);

    // 反向契约：save_security_policy 严禁通过未知字段直接写入 workspaceTrust
    let hijack_err = tauri::test::get_ipc_response(
        main_window,
        make_invoke(
            "save_security_policy",
            local_origin(),
            json!({
                "input": {
                    "defaultMode": "auto_edit",
                    "protectedPaths": ["**/.env"],
                    "workspaceTrust": {}
                }
            }),
        ),
    )
    .expect_err("save_security_policy 不得允许携带 workspaceTrust");
    let hijack_text = hijack_err.to_string();
    assert!(
        !is_acl_error_text(&hijack_text),
        "save_security_policy 拒绝 workspaceTrust 应来自参数反序列化而非 ACL：{hijack_text}"
    );
}

fn assert_acl_allows_attachment_commands(
    main_window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
) {
    // maxCount: 0 在弹出系统文件框之前即由参数校验拒绝，安全验证 ACL 放行与输入绑定。
    assert_eq!(
        invoke_local_business_err_code(
            main_window,
            "pick_image_files",
            json!({ "input": { "maxCount": 0 } }),
        ),
        "INVALID_INPUT"
    );

    assert_eq!(
        invoke_local_business_err_code(
            main_window,
            "read_image_files",
            json!({ "input": { "paths": [], "maxCount": 0 } }),
        ),
        "INVALID_INPUT"
    );
    let empty_drop: PickedImageFilesDto = invoke_local_ok(
        main_window,
        "read_image_files",
        json!({ "input": { "paths": [] } }),
    );
    assert!(empty_drop.files.is_empty());
    assert_eq!(empty_drop.rejected_count, 0);

    let event_id: u32 = invoke_local_ok(
        main_window,
        "plugin:event|listen",
        json!({ "event": "tauri://drag-drop", "target": { "kind": "Webview", "label": "main" }, "handler": 1 }),
    );
    let (): () = invoke_local_ok(
        main_window,
        "plugin:event|unlisten",
        json!({ "event": "tauri://drag-drop", "eventId": event_id }),
    );
    let blob = |s: &str| json!({ "kind": "blob_ref", "sha256": s });
    let bad = |src: Value| json!({ "input": { "source": src, "suggestedName": "p.png" } });
    let png_b64 = concat!(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4",
        "2mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
    );
    let spoof = json!({ "kind": "inline", "mediaType": "image/jpeg", "base64Data": png_b64 });
    for (cmd, payload) in [
        (
            "copy_image",
            json!({ "input": { "source": blob("invalid") } }),
        ),
        ("save_image", bad(blob("invalid"))),
        ("save_image", bad(blob(&"0".repeat(64)))),
        ("save_image", bad(spoof)),
    ] {
        assert_eq!(
            invoke_local_business_err_code(main_window, cmd, payload),
            "INVALID_INPUT"
        );
    }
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

        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "set_session_approval_mode",
                json!({ "input": { "sessionId": "non-existent-acl-session", "approvalMode": "full_auto" } }),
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
                    "decision": { "kind": "approve_once" }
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

        // 12 项窗口/WebView/插件权限必须与 config_contract 一一对齐；main 本地源均应通过 ACL。
        let window_and_plugin_fixtures = all_window_and_plugin_acl_fixtures("main", true);
        let covered_cmds: BTreeSet<&str> =
            window_and_plugin_fixtures.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            covered_cmds.len(),
            crate::config_contract::EXPECTED_WINDOW_PERMISSIONS.len()
                + crate::config_contract::EXPECTED_PLUGIN_PERMISSIONS.len()
        );
        let is_max: bool = invoke_local_ok(
            &main_window,
            "plugin:window|is_maximized",
            json!({ "label": "main" }),
        );
        assert!(!is_max);
        for (cmd, body) in window_and_plugin_fixtures {
            assert_acl_not_denied(&main_window, cmd, body);
        }

        verified_cb.store(true, Ordering::SeqCst);
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成对话/会话类 ACL 正向断言"
    );

    rt.shutdown_background();
}

#[test]
fn acl_rejects_non_main_window_remote_origin_and_undeclared_event_emit() {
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

        // 未声明的 plugin:event|emit(_to)、plugin:dialog|save 与越权窗口/来源调用必须被 ACL 拒绝。
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:event|emit",
            json!({ "event": "chat-stream", "payload": null }),
            "main 本地源未声明事件广播",
        );
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:event|emit_to",
            json!({ "target": { "kind": "Any" }, "event": "chat-stream", "payload": null }),
            "main 本地源未声明定向事件广播",
        );
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:dialog|save",
            json!({}),
            "main 本地源未声明 dialog|save",
        );
        for (cmd, body) in all_window_and_plugin_acl_fixtures("secondary", false) {
            assert_acl_denied(&secondary_window, local_origin(), cmd, body, "非 main 窗口");
        }
        for (cmd, body) in all_window_and_plugin_acl_fixtures("main", false) {
            assert_acl_denied(&main_window, remote_origin(), cmd, body, "远端 Origin");
        }
        for bad_url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:ops@example.com",
        ] {
            assert_acl_denied(
                &main_window,
                local_origin(),
                "plugin:opener|open_url",
                json!({ "url": bad_url }),
                &format!("opener scope 拦截 {bad_url}"),
            );
        }
        assert_acl_denied(
            &main_window,
            local_origin(),
            "plugin:webview|set_webview_zoom",
            json!({ "label": "main", "value": 1.25 }),
            "main 本地源未声明 webview 缩放",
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

#[test]
fn acl_allows_terminal_commands_and_exit_event_shuts_down_live_ptys() {
    let (tmp, app) = build_mock_app("acl-allow-term", "zach-agent-acl-term-test");
    let pty_manager = Arc::clone(app.state::<ChatRuntime>().pty_manager());
    let cwd_dir = tmp.path.join("ws-term");
    std::fs::create_dir_all(&cwd_dir).expect("创建临时终端目录失败");
    let cwd_str = cwd_dir.to_string_lossy().into_owned();

    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);
    let saw_exit = Arc::new(AtomicBool::new(false));
    let saw_exit_cb = Arc::clone(&saw_exit);

    app.run_return(move |app_handle, event| {
        handle_run_event(app_handle, &event);
        if matches!(event, tauri::RunEvent::Exit) {
            saw_exit_cb.store(true, Ordering::SeqCst);
            return;
        }
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");

        let initial_watch: Vec<TerminalSessionDto> = invoke_local_ok(
            &main_window,
            "terminal_watch_status",
            json!({ "onStatus": "__CHANNEL__:10" }),
        );
        assert!(initial_watch.is_empty());

        // 非法 cwd 走通 ACL 后由业务校验返回 INVALID_INPUT。
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "terminal_create",
                json!({ "input": { "cwd": "relative/not-allowed" } }),
            ),
            "INVALID_INPUT"
        );

        let created: TerminalSessionDto = invoke_local_ok(
            &main_window,
            "terminal_create",
            json!({ "input": { "cwd": cwd_str, "cols": 96, "rows": 28 } }),
        );
        assert_eq!(created.cols, 96);
        assert_eq!(created.rows, 28);

        let listed: Vec<TerminalSessionDto> =
            invoke_local_ok(&main_window, "terminal_list_sessions", json!({}));
        assert!(listed.iter().any(|s| s.terminal_id == created.terminal_id));

        let snapshot: TerminalSnapshotDto = invoke_local_ok(
            &main_window,
            "terminal_attach",
            json!({
                "input": { "terminalId": created.terminal_id },
                "onData": "__CHANNEL__:11"
            }),
        );
        assert_eq!(snapshot.terminal_id, created.terminal_id);

        let (): () = invoke_local_ok(
            &main_window,
            "terminal_write_input",
            json!({ "input": { "terminalId": created.terminal_id, "data": "\r" } }),
        );
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "terminal_write_input",
                json!({
                    "input": {
                        "terminalId": created.terminal_id,
                        "data": "x".repeat(terminal_pty::MAX_INPUT_WRITE_BYTES + 1)
                    }
                }),
            ),
            "INVALID_INPUT"
        );

        let (): () = invoke_local_ok(
            &main_window,
            "terminal_resize",
            json!({ "input": { "terminalId": created.terminal_id, "cols": 110, "rows": 32 } }),
        );
        assert_eq!(
            invoke_local_business_err_code(
                &main_window,
                "terminal_resize",
                json!({ "input": { "terminalId": created.terminal_id, "cols": 0, "rows": 24 } }),
            ),
            "INVALID_INPUT"
        );

        let (): () = invoke_local_ok(
            &main_window,
            "terminal_close",
            json!({ "input": { "terminalId": created.terminal_id } }),
        );

        // 再建一个活跃终端并保留至窗口关闭，验证 RunEvent::Exit -> handle_run_event -> shutdown_terminals 回收。
        let survivor: TerminalSessionDto = invoke_local_ok(
            &main_window,
            "terminal_create",
            json!({ "input": { "cwd": cwd_str } }),
        );
        assert!(!survivor.terminal_id.is_empty());

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });

    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应完成 7 项终端命令 ACL 正向断言"
    );
    assert!(
        saw_exit.load(Ordering::SeqCst),
        "关闭唯一主窗口后 MockRuntime 应触发 RunEvent::Exit"
    );
    assert!(
        pty_manager.list_sessions().is_empty(),
        "RunEvent::Exit 后 PtyManager 必须清空全部活跃终端"
    );
}
