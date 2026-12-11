//! zach-agent 桌面壳：组装 Tauri 应用、系统钥匙串与 SQLite 存储，把 `agent-runtime` 暴露为最小授权前端 IPC。

mod commands;
mod keychain;
mod navigation;

use std::sync::Arc;

use agent_core::CredentialStore;
use storage_sqlite::SqliteStorage;
use tauri::Manager;

pub use agent_runtime::{AppInfo, ChatRuntime, DATABASE_FILENAME};
pub use commands::{
    TauriChannelSink, TauriTerminalRegistrySink, TauriTerminalStreamSink, app_info,
};
pub use keychain::{
    DEFAULT_SERVICE_NAME, KeychainCredentialStore, KeychainDriver, OsKeychainDriver,
};
pub use navigation::is_app_navigation;

/// 与 `src/styles.css` 中的亮/暗 `--surface-canvas` 保持一致（`#FAFBFD` / `#161920`），
/// 确保 Win32 `WM_ERASEBKGND` 与 WebView2 默认背景在冷启动及快速拖拽缩放时均与右侧画布同色、不透出纯黑底板。
pub const LIGHT_CANVAS_BACKGROUND: tauri::window::Color =
    tauri::window::Color(0xFA, 0xFB, 0xFD, 0xFF);
pub const DARK_CANVAS_BACKGROUND: tauri::window::Color =
    tauri::window::Color(0x16, 0x19, 0x20, 0xFF);

/// 按系统主题映射主窗口与 WebView 初始画布底色。
pub fn canvas_background_for_theme(theme: tauri::Theme) -> tauri::window::Color {
    match theme {
        tauri::Theme::Dark => DARK_CANVAS_BACKGROUND,
        _ => LIGHT_CANVAS_BACKGROUND,
    }
}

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
    let initially_visible = window_config.visible;
    let mut window_builder = tauri::WebviewWindowBuilder::from_config(app, window_config)?
        .background_color(LIGHT_CANVAS_BACKGROUND)
        .on_navigation(is_app_navigation)
        .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny);
    if initially_visible {
        // 先隐藏构建窗口，待按系统主题收敛底色后再显窗，避免深色系统冷启动首帧闪亮。
        window_builder = window_builder.visible(false);
    }
    #[cfg(target_os = "macos")]
    {
        window_builder = window_builder
            .decorations(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }
    let window = window_builder.build()?;
    if let Ok(theme) = window.theme() {
        let initial_bg = canvas_background_for_theme(theme);
        if initial_bg != LIGHT_CANVAS_BACKGROUND
            && let Err(_err) = window.set_background_color(Some(initial_bg))
        {
            // 非致命：保留构造期默认底色，前端挂载后会按当前主题再次同步。
        }
    }
    if initially_visible {
        window.show()?;
    }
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
                let credentials: Arc<dyn CredentialStore> =
                    Arc::new(KeychainCredentialStore::new());
                app.manage(ChatRuntime::new(config_dir, credentials)?.with_storage(storage));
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
            commands::compact_session,
            commands::set_compaction_settings,
            commands::terminal_create,
            commands::terminal_attach,
            commands::terminal_watch_status,
            commands::terminal_write_input,
            commands::terminal_resize,
            commands::terminal_close,
            commands::terminal_list_sessions,
        ])
}

/// 处理应用级生命周期事件（供生产 `run()` 与测试共享，确保 `RunEvent::Exit` 显式回收全部 PTY 进程树）。
pub fn handle_run_event<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    event: &tauri::RunEvent,
) {
    if matches!(event, tauri::RunEvent::Exit)
        && let Some(runtime) = app_handle.try_state::<ChatRuntime>()
    {
        runtime.shutdown_terminals();
    }
}

/// 启动桌面应用。只在 `main` 里调用一次。
pub fn run() {
    let app = configure_builder(tauri::Builder::default(), None)
        .build(tauri::generate_context!())
        .expect("Tauri 应用构建失败");
    app.run(|app_handle, event| {
        handle_run_event(app_handle, &event);
    });
}
