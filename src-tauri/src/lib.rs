//! zach-agent 桌面壳：组装 Tauri 应用，把 `agent-core` 与协议适配器暴露为最小授权前端 IPC。

mod approval;
mod commands;
mod config_store;
mod dto;
mod keychain;
mod model_refs;
mod navigation;
mod policy_config;
mod provider_config;
mod provider_presets;
mod runtime;
mod session_projection;
mod settings_config;
mod stream_redact;
#[cfg(test)]
mod test_support;
mod workspace;

use std::sync::Arc;

use storage_sqlite::SqliteStorage;
use tauri::Manager;

pub use approval::{
    DEFAULT_DENIED_PATH_PATTERNS, SafeCommandPrefix, SessionAlwaysGrant, SessionApprovalHook,
    SessionApprovalStore, build_default_policy_config, build_policy_config_from_settings,
    build_workspace_tools_and_engine, build_workspace_tools_and_engine_with_policy,
};
pub use commands::{
    AppInfo, app_info, cancel_run, delete_provider_profile, delete_session, get_runtime_status,
    get_security_policy, get_session_detail, get_terminal_shells, list_sessions, preview_rewind,
    refresh_provider_models, rename_session, resolve_approval, rewind_session,
    save_provider_profile, save_security_policy, send_message, set_active_model, set_max_steps,
    set_model_favorite, set_reasoning_effort, set_session_workspace, set_terminal_shell,
    sync_provider_models, test_provider_model,
};
pub use config_store::{
    ConfigPaths, POLICY_CONFIG_FILENAME, PROVIDERS_CONFIG_FILENAME, SETTINGS_CONFIG_FILENAME,
};
pub use dto::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto,
    ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, CustomPolicyRuleDto,
    DeleteProviderProfileInput, DeleteSessionAck, ImageSourceDto, IpcError, IpcErrorCode,
    ModelRefDto, PartialUsageDto, PlatformDto, PolicyEffectKindDto, ProtocolKindDto,
    ProviderPresetDto, ProviderPresetIdDto, ProviderProfileDto, ReasoningEffortDto,
    RefreshProviderModelsInput, RenameSessionInput, ResolveApprovalAck, ResolveApprovalInput,
    RewindAffectedFileDto, RewindFileActionDto, RewindPreviewDto, RewindSessionInput,
    RewindSessionResultDto, RunFinishedOutcomeDto, RuntimeStatusDto, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SecurityPolicyDto, SendMessageInput, SessionDetailDto, SessionIdInput,
    SessionSummaryDto, SetActiveModelInput, SetMaxStepsInput, SetModelFavoriteInput,
    SetReasoningEffortInput, SetSessionWorkspaceInput, SetTerminalShellInput, StartRunAck,
    StopReasonDto, SyncProviderModelsInput, SyncProviderModelsResult, TerminalShellKindDto,
    TerminalShellOptionDto, TerminalShellPreferenceDto, TerminalShellSyntaxDto, TerminalShellsDto,
    TestProviderModelInput, TestProviderModelResult, TokenUsageDto, ToolCallStatusDto,
    ToolOutputChannelDto, ToolOutputDto, ToolResultContentDto, TraceStepDto, TraceStepStatusDto,
    TraceToolCallDto, WorkspaceBoundaryDto, project_agent_event, redact_sensitive_text,
    to_ipc_error,
};
pub use keychain::{
    DEFAULT_SERVICE_NAME, KeychainCredentialStore, KeychainDriver, OsKeychainDriver,
};
pub use navigation::is_app_navigation;
pub use policy_config::{
    CONTROLLED_BUILTIN_TOOLS, PersistentPolicyConfig, load_policy_config_or_default,
    save_policy_config_atomic, validate_custom_policy_rule, validate_denied_path_patterns,
    validate_persistent_policy_config,
};
pub use provider_config::{
    CustomConnectionConfig, MAX_MAX_OUTPUT_TOKENS, MAX_MODEL_ID_CHARS, MAX_RECENT_MODELS,
    MIN_MAX_OUTPUT_TOKENS, ModelRefConfig, NormalizedOrigin, ProviderProfileConfig,
    ProviderStoreConfig, converge_model_refs, extract_normalized_origin,
    infer_openai_chat_system_role, load_provider_store_or_default, profile_credential_key,
    record_recent_model, save_provider_store_atomic, validate_base_url, validate_custom_connection,
    validate_max_output_tokens, validate_max_output_tokens_for_protocol, validate_model,
    validate_model_list, validate_profile_id, validate_profile_name, validate_provider_profile,
    validate_provider_store_config,
};
pub use provider_presets::{
    PROVIDER_PRESETS, ProviderPresetSpec, ResolvedConnection, find_provider_preset,
    list_provider_preset_dtos, resolve_connection_spec,
};
pub use runtime::{
    ChatRuntime, DATABASE_FILENAME, DeleteSlotGuard, InMemoryStorage, LiveModelProgressTracker,
    RewindSlotGuard, RunRegistry, TurnFileSnapshotHook, WorkspaceSlotGuard,
};
pub use session_projection::project_session_detail;
pub use settings_config::{
    AppSettingsConfig, MAX_MAX_STEPS, MIN_MAX_STEPS, load_settings_config_or_default,
    save_settings_config_atomic, validate_app_settings_config, validate_max_steps,
    validate_universal_reasoning_effort,
};
pub use stream_redact::{MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER, ToolOutputLineRedactor};
pub use workspace::validate_and_canonicalize_workspace_root;

/// 按 `tauri.conf.json` 主窗口配置构造跨平台主窗口：
/// macOS 启用 `Overlay` 原生交通灯并隐藏原生标题文字；Windows/Linux 维持 `decorations: false`。
/// 纵深防御：WebView 只能在应用自身来源内导航，新窗口请求（中键、`target=_blank`、`window.open`）一律拒绝，
/// 外链只能经前端 opener 服务在系统浏览器中打开。
fn build_main_window<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<Option<tauri::WebviewWindow<R>>> {
    let Some(window_config) = app.config().app.windows.first() else {
        return Ok(None);
    };
    let window_builder = tauri::WebviewWindowBuilder::from_config(app, window_config)?
        .on_navigation(is_app_navigation)
        .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny);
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
/// 传入 `Some(runtime)` 时立即通过 `Builder::manage` 注册测试运行时（内存钥匙串、临时配置目录与无代理 HTTP 客户端）；
/// 传入 `None` 时在 `.setup` 中基于 `app_config_dir`（`providers.json`、`settings.json`、`policy.json`）、`app_data_dir/zach-agent.sqlite`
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
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            if !has_injected {
                let config_dir = app.path().app_config_dir()?;
                let db_path = app.path().app_data_dir()?.join(DATABASE_FILENAME);
                let storage = Arc::new(SqliteStorage::open(&db_path)?);
                app.manage(ChatRuntime::new(config_dir)?.with_storage(storage));
            }
            if app.get_webview_window("main").is_none() {
                build_main_window(app.handle())?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::get_runtime_status,
            commands::save_provider_profile,
            commands::delete_provider_profile,
            commands::set_active_model,
            commands::set_reasoning_effort,
            commands::set_model_favorite,
            commands::set_max_steps,
            commands::get_terminal_shells,
            commands::set_terminal_shell,
            commands::sync_provider_models,
            commands::refresh_provider_models,
            commands::test_provider_model,
            commands::get_security_policy,
            commands::save_security_policy,
            commands::send_message,
            commands::cancel_run,
            commands::list_sessions,
            commands::get_session_detail,
            commands::rename_session,
            commands::delete_session,
            commands::set_session_workspace,
            commands::resolve_approval,
            commands::preview_rewind,
            commands::rewind_session,
        ])
}

/// 启动桌面应用。只在 `main` 里调用一次。
pub fn run() {
    configure_builder(tauri::Builder::default(), None)
        .run(tauri::generate_context!())
        .expect("Tauri 应用启动失败");
}
