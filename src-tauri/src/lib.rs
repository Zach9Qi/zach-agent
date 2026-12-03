//! zach-agent 桌面壳：组装 Tauri 应用，把 `agent-core` 与协议适配器暴露为最小授权前端 IPC。

mod approval;
mod commands;
mod config;
mod dto;
mod keychain;
mod runtime;
mod session_projection;
mod workspace;

use std::sync::Arc;

use storage_sqlite::SqliteStorage;
use tauri::Manager;

pub use approval::{
    DEFAULT_DENIED_PATH_PATTERNS, SafeCommandPrefix, SessionAlwaysGrant, SessionApprovalHook,
    SessionApprovalStore, build_default_policy_config, build_workspace_tools_and_engine,
    classify_safe_command_prefix, has_unquoted_redirection_or_wildcard,
};
pub use commands::{
    AppInfo, app_info, cancel_run, delete_session, get_runtime_status, get_session_detail,
    list_sessions, rename_session, resolve_approval, save_connection_config, send_message,
    set_session_workspace,
};
pub use config::{
    CONNECTION_CONFIG_FILENAME, ConnectionConfig, DEFAULT_MODEL, DEFAULT_PROVIDER,
    load_connection_config_or_default, save_connection_config_atomic, validate_base_url,
    validate_connection_config, validate_model,
};
pub use dto::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, CancelRunAck, CancelRunInput,
    ChatMessageDto, ChatMessageRoleDto, ChatStreamEnvelope, ChatStreamEvent, DeleteSessionAck,
    ImageSourceDto, IpcError, IpcErrorCode, PlatformDto, RenameSessionInput, ResolveApprovalAck,
    ResolveApprovalInput, RunFinishedOutcomeDto, RuntimeStatusDto, SaveConnectionConfigInput,
    SendMessageInput, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetSessionWorkspaceInput, StartRunAck, StopReasonDto, TokenUsageDto, ToolCallStatusDto,
    ToolOutputDto, ToolResultContentDto, TraceStepDto, TraceStepStatusDto, TraceToolCallDto,
    project_agent_event, redact_sensitive_text, to_ipc_error,
};
pub use keychain::{
    DEFAULT_SERVICE_NAME, KeychainCredentialStore, KeychainDriver, OsKeychainDriver,
};
pub use runtime::{
    ChatRuntime, DATABASE_FILENAME, DeleteSlotGuard, InMemoryStorage, RunRegistry,
    WorkspaceSlotGuard,
};
pub use session_projection::project_session_detail;
pub use workspace::validate_and_canonicalize_workspace_root;

/// 按 `tauri.conf.json` 主窗口配置构造跨平台主窗口：
/// macOS 启用 `Overlay` 原生交通灯并隐藏原生标题文字；Windows/Linux 维持 `decorations: false`。
fn build_main_window<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<Option<tauri::WebviewWindow<R>>> {
    let Some(window_config) = app.config().app.windows.first() else {
        return Ok(None);
    };
    let window_builder = tauri::WebviewWindowBuilder::from_config(app, window_config)?;
    #[cfg(target_os = "macos")]
    let window_builder = window_builder
        .decorations(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    let window = window_builder.build()?;
    Ok(Some(window))
}

/// 为任意 Tauri `Runtime`（生产 `Wry` 或测试 `MockRuntime`）装配运行时状态、跨平台主窗口与 IPC 命令。
///
/// 传入 `Some(runtime)` 时立即通过 `Builder::manage` 注册测试运行时（内存钥匙串、临时配置路径与无代理 HTTP 客户端）；
/// 传入 `None` 时在 `.setup` 中基于 `app_config_dir/connection.json`、`app_data_dir/zach-agent.sqlite`
/// 与系统钥匙串初始化默认持久化运行时（数据库损坏或非当前 Schema 版本直接拒绝启动且绝不覆盖原文件；发布前不迁移，须删库重建）。
pub fn configure_builder<R: tauri::Runtime>(
    mut builder: tauri::Builder<R>,
    runtime: Option<ChatRuntime>,
) -> tauri::Builder<R> {
    let has_injected = runtime.is_some();
    if let Some(injected) = runtime {
        builder = builder.manage(injected);
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            if !has_injected {
                let config_path = app
                    .path()
                    .app_config_dir()?
                    .join(CONNECTION_CONFIG_FILENAME);
                let db_path = app.path().app_data_dir()?.join(DATABASE_FILENAME);
                let storage = Arc::new(SqliteStorage::open(&db_path)?);
                app.manage(ChatRuntime::new(config_path)?.with_storage(storage));
            }
            if app.get_webview_window("main").is_none() {
                build_main_window(app.handle())?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::get_runtime_status,
            commands::save_connection_config,
            commands::send_message,
            commands::cancel_run,
            commands::list_sessions,
            commands::get_session_detail,
            commands::rename_session,
            commands::delete_session,
            commands::set_session_workspace,
            commands::resolve_approval,
        ])
}

/// 启动桌面应用。只在 `main` 里调用一次。
pub fn run() {
    configure_builder(tauri::Builder::default(), None)
        .run(tauri::generate_context!())
        .expect("Tauri 应用启动失败");
}
