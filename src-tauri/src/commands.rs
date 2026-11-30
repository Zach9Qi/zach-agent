//! IPC 入口层：只做参数校验与 DTO 转换，业务逻辑留在 agent-core。

use serde::Serialize;

/// 前端展示的版本数据。字段名是 IPC 契约，改动需同步 `src/types/app-info.ts`，
/// 契约由 `tests/app_info.rs` 锁住。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub core_name: String,
    pub core_version: String,
    pub shell_version: String,
}

/// 读取内核与桌面壳的版本。纯读取、无副作用，权限见 `capabilities/default.json`。
#[tauri::command]
#[must_use]
pub fn app_info() -> AppInfo {
    let core = agent_core::core_info();
    AppInfo {
        core_name: core.name.to_owned(),
        core_version: core.version.to_owned(),
        shell_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}
