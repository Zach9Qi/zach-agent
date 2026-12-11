fn main() {
    // 显式登记应用命令后，Tauri 会为每个命令生成 allow-/deny- 权限，
    // 未在 capability 中授权的命令一律拒绝，而不是默认对所有窗口开放。
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "app_info",
            "get_runtime_status",
            "save_provider_profile",
            "delete_provider_profile",
            "set_active_model",
            "set_reasoning_effort",
            "set_model_favorite",
            "set_max_steps",
            "get_terminal_shells",
            "set_terminal_shell",
            "sync_provider_models",
            "refresh_provider_models",
            "test_provider_model",
            "get_security_policy",
            "save_security_policy",
            "send_message",
            "cancel_run",
            "list_sessions",
            "get_session_detail",
            "rename_session",
            "delete_session",
            "set_session_workspace",
            "resolve_approval",
            "preview_rewind",
            "rewind_session",
            "compact_session",
            "set_compaction_settings",
            "terminal_create",
            "terminal_attach",
            "terminal_watch_status",
            "terminal_write_input",
            "terminal_resize",
            "terminal_close",
            "terminal_list_sessions",
        ]),
    ))
    .expect("tauri-build 失败：检查 tauri.conf.json 与 capabilities/");
}
