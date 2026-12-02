//! IPC 入口层：只做参数绑定、DTO 转换与委托运行时，业务逻辑留在 `agent-core` 与 `runtime`。

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::dto::{
    CancelRunAck, CancelRunInput, ChatStreamEnvelope, IpcError, RuntimeStatusDto,
    SaveConnectionConfigInput, SendMessageInput, StartRunAck,
};
use crate::runtime::ChatRuntime;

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

/// 读取当前平台、非敏感连接配置与钥匙串密钥配置状态（返回值不含任何密钥）。
#[tauri::command]
pub async fn get_runtime_status<R: Runtime>(app: AppHandle<R>) -> RuntimeStatusDto {
    let runtime = app.state::<ChatRuntime>();
    runtime.get_runtime_status().await
}

/// 保存非敏感连接配置（原子落盘 `connection.json`）与可选钥匙串密钥更新/清除。
#[tauri::command]
pub async fn save_connection_config(
    state: State<'_, ChatRuntime>,
    input: SaveConnectionConfigInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.save_connection_config(input).await
}

/// 同步校验入参、会话与凭据并抢占锁，随后后台流式执行对话并经 `Channel` 推送脱敏事件。
#[tauri::command]
pub async fn send_message(
    state: State<'_, ChatRuntime>,
    input: SendMessageInput,
    on_event: Channel<ChatStreamEnvelope>,
) -> Result<StartRunAck, IpcError> {
    state.send_message(input, on_event).await
}

/// 幂等取消指定会话的活跃运行；不存在、已结束或 `runId` 不匹配时返回 `{ accepted: false }`。
#[tauri::command]
pub fn cancel_run(
    state: State<'_, ChatRuntime>,
    input: CancelRunInput,
) -> Result<CancelRunAck, IpcError> {
    state.cancel_run(input)
}
