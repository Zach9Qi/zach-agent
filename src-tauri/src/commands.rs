//! IPC 入口层：只做参数绑定、DTO 转换与委托运行时，业务逻辑留在 `agent-core` 与 `runtime`。

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::dto::{
    CancelRunAck, CancelRunInput, ChatStreamEnvelope, DeleteSessionAck, IpcError,
    RenameSessionInput, ResolveApprovalAck, ResolveApprovalInput, RuntimeStatusDto,
    SaveConnectionConfigInput, SendMessageInput, SessionDetailDto, SessionIdInput,
    SessionSummaryDto, SetSessionWorkspaceInput, StartRunAck,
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

/// 列出全部持久化会话摘要（按最近更新时间降序，含当前活跃运行态）。
#[tauri::command]
pub async fn list_sessions(
    state: State<'_, ChatRuntime>,
) -> Result<Vec<SessionSummaryDto>, IpcError> {
    state.list_sessions().await
}

/// 读取指定会话的摘要与经脱敏投影的逻辑对话历史；缺失会话返回 `INVALID_INPUT`。
#[tauri::command]
pub async fn get_session_detail(
    state: State<'_, ChatRuntime>,
    input: SessionIdInput,
) -> Result<SessionDetailDto, IpcError> {
    state.get_session_detail(input).await
}

/// 重命名指定会话标题（不改动 `updatedAtMs`）；标题不合规或会话缺失返回 `INVALID_INPUT`。
#[tauri::command]
pub async fn rename_session(
    state: State<'_, ChatRuntime>,
    input: RenameSessionInput,
) -> Result<SessionSummaryDto, IpcError> {
    state.rename_session(input).await
}

/// 级联删除指定会话；运行中或删除中返回 `RUN_ALREADY_ACTIVE`，缺失会话幂等返回 `{ deleted: false }`。
#[tauri::command]
pub async fn delete_session(
    state: State<'_, ChatRuntime>,
    input: SessionIdInput,
) -> Result<DeleteSessionAck, IpcError> {
    state.delete_session(input).await
}

/// 绑定、切换或清空指定会话的工作区根目录（不改动 `updatedAtMs`）；运行中返回 `RUN_ALREADY_ACTIVE`，路径无效返回 `INVALID_WORKSPACE`。
#[tauri::command]
pub async fn set_session_workspace(
    state: State<'_, ChatRuntime>,
    input: SetSessionWorkspaceInput,
) -> Result<SessionSummaryDto, IpcError> {
    state.set_session_workspace(input).await
}

/// 提交人工审批裁决并恢复指定运行中挂起的工具调用；过期 `runId` 或已处理返回 `{ resolved: false }`，高风险越权 `always` 返回 `INVALID_INPUT`。
#[tauri::command]
pub fn resolve_approval(
    state: State<'_, ChatRuntime>,
    input: ResolveApprovalInput,
) -> Result<ResolveApprovalAck, IpcError> {
    state.resolve_approval(input)
}
