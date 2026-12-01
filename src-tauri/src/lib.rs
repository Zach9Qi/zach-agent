//! zach-agent 桌面壳：组装 Tauri 应用，把 agent-core 暴露为前端 IPC 命令。

mod commands;
mod keychain;

pub use commands::{AppInfo, app_info};
pub use keychain::{
    DEFAULT_SERVICE_NAME, KeychainCredentialStore, KeychainDriver, OsKeychainDriver,
};

/// 启动桌面应用。只在 `main` 里调用一次。
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![commands::app_info])
        .run(tauri::generate_context!())
        .expect("Tauri 应用启动失败");
}
