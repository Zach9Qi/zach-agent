#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! zach-agent 桌面壳：组装 Tauri 应用、系统钥匙串与 SQLite 存储，把 `agent-runtime` 暴露为最小授权前端 IPC。

mod attachment_protocol;
mod commands;
#[cfg(feature = "e2e-harness")]
mod e2e_harness;
mod image_export;
mod image_intake;
mod keychain;
mod navigation;

use std::sync::Arc;

use agent_core::CredentialStore;
use attachment_protocol::{AttachmentRoot, handle_attachment_request};
use image_export::SystemClipboard;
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

/// 与 `src/styles.css` 中的亮/暗 `--surface-sidebar` 保持一致（`#EEF1F5` / `#101216`），
/// 匹配统一顶栏与外框底座色，确保 Win32 `WM_ERASEBKGND` 与 WebView2 默认背景在冷启动及快速拖拽缩放时不透出黑块或色差缝。
pub const LIGHT_SHELL_BACKGROUND: tauri::window::Color =
    tauri::window::Color(0xEE, 0xF1, 0xF5, 0xFF);
pub const DARK_SHELL_BACKGROUND: tauri::window::Color =
    tauri::window::Color(0x10, 0x12, 0x16, 0xFF);

/// 默认窗体高于显示器可用工作区时保留的安全留边（避免顶到任务栏或屏幕边缘）。
const WORK_AREA_MARGIN_PX: f64 = 24.0;

/// 按系统主题映射主窗口与 WebView 初始外框底座底色。
pub fn shell_background_for_theme(theme: tauri::Theme) -> tauri::window::Color {
    match theme {
        tauri::Theme::Dark => DARK_SHELL_BACKGROUND,
        _ => LIGHT_SHELL_BACKGROUND,
    }
}

fn clamp_axis_to_work_area(desired: f64, min_val: f64, work_extent: f64) -> f64 {
    if !desired.is_finite() || desired <= 0.0 || !work_extent.is_finite() || work_extent <= 0.0 {
        return desired;
    }
    let safe_min = if min_val.is_finite() && min_val > 0.0 {
        min_val.min(work_extent)
    } else {
        0.0
    };
    let max_fit = (work_extent - WORK_AREA_MARGIN_PX)
        .max(safe_min)
        .min(work_extent);
    desired.min(max_fit)
}

/// 将期望初始窗口尺寸安全钳位到当前显示器可用工作区内：
/// 宽裕屏幕保持配置值（如 `1400 × 860`），1080p@125%/150% 等紧凑屏幕按工作区单调收缩，
/// 尽量保留安全留边与最小尺寸下限且不超出可用工作区。
pub fn clamp_window_size_to_work_area(
    desired_w: f64,
    desired_h: f64,
    min_w: f64,
    min_h: f64,
    work_w: f64,
    work_h: f64,
) -> (f64, f64) {
    (
        clamp_axis_to_work_area(desired_w, min_w, work_w),
        clamp_axis_to_work_area(desired_h, min_h, work_h),
    )
}

/// 计算窗体在显示器可用工作区（物理像素）内居中的左上角坐标，
/// 确保 Windows 任务栏或 macOS 菜单栏/Dock 位于任意边时都不遮挡窗体。
pub fn centered_work_area_position(
    work_origin_x: i32,
    work_origin_y: i32,
    work_width: u32,
    work_height: u32,
    window_width: u32,
    window_height: u32,
) -> (i32, i32) {
    let offset_x = i32::try_from(work_width.saturating_sub(window_width) / 2).unwrap_or(i32::MAX);
    let offset_y = i32::try_from(work_height.saturating_sub(window_height) / 2).unwrap_or(i32::MAX);
    (
        work_origin_x.saturating_add(offset_x),
        work_origin_y.saturating_add(offset_y),
    )
}

/// 期望初始窗口规格（与 `tauri.conf.json` 主窗口配置对应）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSizeSpec {
    pub width: f64,
    pub height: f64,
    pub min_width: f64,
    pub min_height: f64,
    pub center: bool,
}

/// 冷启动显窗前针对当前显示器可用工作区规划出的最终尺寸、最小尺寸放宽与物理居中坐标。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InitialWindowGeometry {
    pub width: f64,
    pub height: f64,
    pub resized: bool,
    pub min_size_override: Option<(f64, f64)>,
    pub position: Option<(i32, i32)>,
}

/// 综合计算冷启动窗口在当前显示器 `work_area` 下的最终几何：
/// - 宽裕屏幕保持配置尺寸（如 `1400 × 860`）与原始 `min_width`/`min_height`；
/// - 1080p@125%/150% 等紧凑屏幕按工作区单调收缩并留边；
/// - 工作区小于最小尺寸（如 1080p@200% 约 `960 × 500`）时同步输出 `min_size_override`，
///   确保显窗前先放宽原生最小尺寸约束再 `set_size`，防止 OS 夹回旧下限导致溢出任务栏。
pub fn plan_initial_window_geometry(
    spec: WindowSizeSpec,
    work_area: tauri::PhysicalRect<i32, u32>,
    scale_factor: f64,
) -> Option<InitialWindowGeometry> {
    if !scale_factor.is_finite()
        || scale_factor <= 0.0
        || work_area.size.width == 0
        || work_area.size.height == 0
    {
        return None;
    }
    let work = work_area.size.to_logical::<f64>(scale_factor);
    let (width, height) = clamp_window_size_to_work_area(
        spec.width,
        spec.height,
        spec.min_width,
        spec.min_height,
        work.width,
        work.height,
    );
    let has_min_w = spec.min_width.is_finite() && spec.min_width > 0.0;
    let has_min_h = spec.min_height.is_finite() && spec.min_height > 0.0;
    let needs_min_relax =
        (has_min_w && work.width < spec.min_width) || (has_min_h && work.height < spec.min_height);
    let min_size_override = needs_min_relax.then_some((
        if has_min_w {
            spec.min_width.min(work.width)
        } else {
            0.0
        },
        if has_min_h {
            spec.min_height.min(work.height)
        } else {
            0.0
        },
    ));
    let resized = (width - spec.width).abs() > 0.5 || (height - spec.height).abs() > 0.5;
    let position = spec.center.then(|| {
        let phys_window = tauri::LogicalSize::new(width, height).to_physical::<u32>(scale_factor);
        centered_work_area_position(
            work_area.position.x,
            work_area.position.y,
            work_area.size.width,
            work_area.size.height,
            phys_window.width,
            phys_window.height,
        )
    });
    Some(InitialWindowGeometry {
        width,
        height,
        resized,
        min_size_override,
        position,
    })
}

/// 按 `tauri.conf.json` 主窗口配置构造跨平台主窗口：
/// macOS 启用 `Overlay` 原生交通灯并隐藏原生标题文字；Windows/Linux 维持 `decorations: false`。
/// 纵深防御：WebView 只能在应用自身来源内导航，新窗口请求（中键、`target=_blank`、`window.open`）一律拒绝，
/// 外链只能经前端 opener 服务在系统浏览器中打开。
fn build_main_window<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    webview_data_dir: Option<std::path::PathBuf>,
) -> tauri::Result<Option<tauri::WebviewWindow<R>>> {
    let Some(window_config) = app.config().app.windows.first() else {
        return Ok(None);
    };
    let initially_visible = window_config.visible;
    let mut window_builder = tauri::WebviewWindowBuilder::from_config(app, window_config)?
        .background_color(LIGHT_SHELL_BACKGROUND)
        .on_navigation(is_app_navigation)
        .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny);
    if let Some(data_dir) = webview_data_dir {
        window_builder = window_builder.data_directory(data_dir);
    }
    if initially_visible {
        // 先隐藏构建窗口，待按系统主题收敛底色并按显示器工作区钳位尺寸后再显窗，避免深色冷启动闪亮或顶出任务栏。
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
        let initial_bg = shell_background_for_theme(theme);
        if initial_bg != LIGHT_SHELL_BACKGROUND
            && let Err(_err) = window.set_background_color(Some(initial_bg))
        {
            // 非致命：保留构造期默认底色，前端挂载后会按当前主题再次同步。
        }
    }
    if let Some(monitor) = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
    {
        let spec = WindowSizeSpec {
            width: window_config.width,
            height: window_config.height,
            min_width: window_config.min_width.unwrap_or(0.0),
            min_height: window_config.min_height.unwrap_or(0.0),
            center: window_config.center,
        };
        if let Some(plan) =
            plan_initial_window_geometry(spec, *monitor.work_area(), monitor.scale_factor())
        {
            if let Some((min_w, min_h)) = plan.min_size_override
                && let Err(_err) = window.set_min_size(Some(tauri::LogicalSize::new(min_w, min_h)))
            {
                // 非致命：保持配置下限，不阻断窗口启动。
            }
            if plan.resized
                && let Err(_err) = window.set_size(tauri::LogicalSize::new(plan.width, plan.height))
            {
                // 非致命：保留构造期默认尺寸，不阻断窗口启动。
            }
            if let Some((pos_x, pos_y)) = plan.position
                && let Err(_err) = window.set_position(tauri::PhysicalPosition::new(pos_x, pos_y))
            {
                // 非致命：Wayland 等禁止客户端定位的平台保持系统默认居中。
            }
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
    let builder = builder
        .manage(SystemClipboard::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_uri_scheme_protocol("attachment", |ctx, request| {
            let root = ctx.app_handle().try_state::<AttachmentRoot>();
            handle_attachment_request(root.as_deref().map(AttachmentRoot::path), &request)
        });
    #[cfg(feature = "e2e-harness")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    builder
        .setup(move |app| {
            let webview_data_dir = if !has_injected {
                #[cfg(feature = "e2e-harness")]
                {
                    let e2e_paths = e2e_harness::E2ePaths::from_env()
                        .map_err(|msg| -> Box<dyn std::error::Error> { msg.into() })?;
                    e2e_paths
                        .ensure_dirs()
                        .map_err(|msg| -> Box<dyn std::error::Error> { msg.into() })?;
                    let storage = Arc::new(SqliteStorage::open(&e2e_paths.db_path)?);
                    if app.try_state::<AttachmentRoot>().is_none() {
                        app.manage(AttachmentRoot::from_db_path(&e2e_paths.db_path));
                    }
                    let credentials: Arc<dyn CredentialStore> =
                        e2e_harness::build_credential_store(&e2e_paths);
                    let http_client = e2e_harness::build_no_proxy_http_client()
                        .map_err(|msg| -> Box<dyn std::error::Error> { msg.into() })?;
                    app.manage(
                        ChatRuntime::with_components(
                            e2e_paths.config_dir.clone(),
                            credentials,
                            http_client,
                        )?
                        .with_storage(storage),
                    );
                    Some(e2e_paths.webview_data_dir)
                }
                #[cfg(not(feature = "e2e-harness"))]
                {
                    let config_dir = app.path().app_config_dir()?;
                    let db_path = app.path().app_data_dir()?.join(DATABASE_FILENAME);
                    let storage = Arc::new(SqliteStorage::open(&db_path)?);
                    if app.try_state::<AttachmentRoot>().is_none() {
                        app.manage(AttachmentRoot::from_db_path(&db_path));
                    }
                    let credentials: Arc<dyn CredentialStore> =
                        Arc::new(KeychainCredentialStore::new());
                    app.manage(ChatRuntime::new(config_dir, credentials)?.with_storage(storage));
                    None
                }
            } else {
                None
            };
            let cleanup_handle = app.handle().clone();
            drop(tauri::async_runtime::spawn(async move {
                if let Some(runtime) = cleanup_handle.try_state::<ChatRuntime>()
                    && let Err(_err) = runtime.cleanup_attachments_now().await
                {
                    // 非致命：首次初始化或无持久存储测试态下不阻断窗口启动。
                }
            }));
            if app.get_webview_window("main").is_none() {
                build_main_window(app.handle(), webview_data_dir)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::providers::get_runtime_status,
            commands::providers::save_provider_profile,
            commands::providers::delete_provider_profile,
            commands::providers::set_active_model,
            commands::providers::set_reasoning_effort,
            commands::providers::set_default_model_policy,
            commands::providers::set_default_reasoning_effort,
            commands::providers::apply_chat_defaults,
            commands::providers::set_model_favorite,
            commands::providers::set_max_steps,
            commands::providers::set_compaction_settings,
            commands::providers::sync_provider_models,
            commands::providers::refresh_provider_models,
            commands::providers::test_provider_model,
            commands::policy::get_security_policy,
            commands::policy::save_security_policy,
            commands::policy::revoke_workspace_trust,
            commands::policy::set_workspace_content_trust,
            commands::policy::resolve_approval,
            commands::prompts::list_presets,
            commands::prompts::set_session_preset,
            commands::prompts::get_effective_prompt_preview,
            commands::prompts::get_prompt_assets_snapshot,
            commands::prompts::save_prompt_asset,
            commands::prompts::delete_prompt_asset,
            commands::prompts::import_skill_directory,
            commands::prompts::update_prompt_settings,
            commands::prompts::open_prompt_assets_dir,
            commands::chat::send_message,
            commands::chat::resume_session,
            commands::chat::skip_retry_wait,
            commands::chat::cancel_run,
            commands::chat::list_sessions,
            commands::chat::get_session_detail,
            commands::chat::rename_session,
            commands::chat::delete_session,
            commands::chat::set_session_workspace,
            commands::chat::set_session_approval_mode,
            commands::chat::preview_rewind,
            commands::chat::rewind_session,
            commands::chat::compact_session,
            commands::chat::pick_image_files,
            commands::chat::read_image_files,
            commands::chat::copy_image,
            commands::chat::save_image,
            commands::terminal::get_terminal_shells,
            commands::terminal::set_terminal_shell,
            commands::terminal::terminal_create,
            commands::terminal::terminal_attach,
            commands::terminal::terminal_watch_status,
            commands::terminal::terminal_write_input,
            commands::terminal::terminal_resize,
            commands::terminal::terminal_close,
            commands::terminal::terminal_list_sessions,
        ])
}

/// 处理应用级生命周期事件（供生产 `run()` 与测试共享，确保 `RunEvent::Exit` 显式回收全部 PTY 进程树）。
pub fn handle_run_event<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    event: &tauri::RunEvent,
) {
    if matches!(event, tauri::RunEvent::Exit) {
        if let Some(runtime) = app_handle.try_state::<ChatRuntime>() {
            runtime.shutdown_terminals();
        }
        if let Some(clipboard) = app_handle.try_state::<SystemClipboard>() {
            clipboard.clear_for_exit();
        }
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

#[cfg(test)]
mod tests {
    use super::{
        WindowSizeSpec, centered_work_area_position, clamp_window_size_to_work_area,
        plan_initial_window_geometry,
    };

    fn default_spec() -> WindowSizeSpec {
        WindowSizeSpec {
            width: 1400.0,
            height: 860.0,
            min_width: 880.0,
            min_height: 560.0,
            center: true,
        }
    }

    fn phys_rect(x: i32, y: i32, w: u32, h: u32) -> tauri::PhysicalRect<i32, u32> {
        tauri::PhysicalRect {
            position: tauri::PhysicalPosition::new(x, y),
            size: tauri::PhysicalSize::new(w, h),
        }
    }

    #[test]
    fn clamp_window_size_preserves_default_on_spacious_displays_and_clamps_compact_screens() {
        // 1440p / MacBook 14" 等宽裕屏幕：保持 1400 × 860。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 1512.0, 945.0),
            (1400.0, 860.0)
        );
        // 紧贴 1400 × 860 的工作区：单调保留 24px 安全留边，避免贴死边缘。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 1400.0, 860.0),
            (1376.0, 836.0)
        );
        // 1080p@125%（1536 × 816 可用工作区）：宽保持 1400，高收缩至 792 避开任务栏。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 1536.0, 816.0),
            (1400.0, 792.0)
        );
        // 1080p@150%（1280 × 672 可用工作区）：宽高均收缩留边且不低于最小下限。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 1280.0, 672.0),
            (1256.0, 648.0)
        );
        // 紧贴最小下限的极小工作区（890 × 570）：优先守住 min_w / min_h。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 890.0, 570.0),
            (880.0, 560.0)
        );
        // 工作区本身小于 min_w / min_h 时不超出实际屏幕。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 800.0, 500.0),
            (800.0, 500.0)
        );
        // 非法或零工作区安全回退期望值。
        assert_eq!(
            clamp_window_size_to_work_area(1400.0, 860.0, 880.0, 560.0, 0.0, f64::NAN),
            (1400.0, 860.0)
        );
    }

    #[test]
    fn centered_work_area_position_respects_origin_and_never_underflows() {
        // 1080p@125% 底部 60px 物理任务栏（work_area 1920 × 1020），窗体物理尺寸 1750 × 990：居中于工作区。
        assert_eq!(
            centered_work_area_position(0, 0, 1920, 1020, 1750, 990),
            (85, 15)
        );
        // 多屏左侧副屏（负起点）且顶部存在 50px 菜单栏：基于工作区原点居中。
        assert_eq!(
            centered_work_area_position(-1920, 50, 1920, 1030, 1400, 860),
            (-1660, 135)
        );
        // 窗体大于工作区时饱和归零偏移，不产生负溢出。
        assert_eq!(
            centered_work_area_position(100, 40, 800, 500, 880, 560),
            (100, 40)
        );
    }

    #[test]
    fn plan_initial_window_geometry_relaxes_min_size_when_work_area_is_smaller_than_min() {
        // 1080p@200% 扣 80px 物理任务栏（逻辑工作区 960 × 500，高度低于 minHeight 560）：
        // 必须同步放宽 min_size_override 满足 effective_min <= clamped <= work，并贴齐工作区顶边不顶出任务栏。
        let plan = plan_initial_window_geometry(default_spec(), phys_rect(0, 0, 1920, 1000), 2.0)
            .expect("有效工作区应产出几何规划");
        assert!(plan.resized);
        assert_eq!((plan.width, plan.height), (936.0, 500.0));
        let (eff_min_w, eff_min_h) = plan
            .min_size_override
            .expect("工作区高度小于 minHeight 时必须输出最小尺寸放宽值");
        assert_eq!((eff_min_w, eff_min_h), (880.0, 500.0));
        assert!(eff_min_w <= plan.width && plan.width <= 960.0);
        assert!(eff_min_h <= plan.height && plan.height <= 500.0);
        assert_eq!(plan.position, Some((24, 0)));

        // 宽高均小于最小下限（800 × 500 @ 100%）：双轴同步放宽且贴齐工作区原点。
        let tiny = plan_initial_window_geometry(default_spec(), phys_rect(10, 20, 800, 500), 1.0)
            .expect("极小有效工作区应产出几何规划");
        assert!(tiny.resized);
        assert_eq!((tiny.width, tiny.height), (800.0, 500.0));
        assert_eq!(tiny.min_size_override, Some((800.0, 500.0)));
        assert_eq!(tiny.position, Some((10, 20)));

        // 1080p@125%（逻辑工作区 1536 × 816）：无需放宽最小尺寸，仅收缩高度并居中。
        let compact =
            plan_initial_window_geometry(default_spec(), phys_rect(0, 0, 1920, 1020), 1.25)
                .expect("1080p@125% 应产出几何规划");
        assert!(compact.resized);
        assert_eq!((compact.width, compact.height), (1400.0, 792.0));
        assert_eq!(compact.min_size_override, None);
        assert_eq!(compact.position, Some((85, 15)));

        // 宽裕屏（2560 × 1392 @ 100%）：不缩尺寸、不放宽下限、在工作区内居中。
        let spacious =
            plan_initial_window_geometry(default_spec(), phys_rect(0, 0, 2560, 1392), 1.0)
                .expect("宽裕屏应产出几何规划");
        assert!(!spacious.resized);
        assert_eq!((spacious.width, spacious.height), (1400.0, 860.0));
        assert_eq!(spacious.min_size_override, None);
        assert_eq!(spacious.position, Some((580, 266)));

        // 非法缩放或零工作区安全跳过。
        assert_eq!(
            plan_initial_window_geometry(default_spec(), phys_rect(0, 0, 1920, 1000), 0.0),
            None
        );
        assert_eq!(
            plan_initial_window_geometry(default_spec(), phys_rect(0, 0, 0, 1000), 1.0),
            None
        );
    }
}
