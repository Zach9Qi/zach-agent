//! 受控终端 shell 偏好与内置交互真 PTY 终端 IPC 薄委托。

use std::sync::Arc;

use agent_runtime::{
    ChatRuntime, IpcError, SetTerminalShellInput, TerminalAttachInput, TerminalCloseInput,
    TerminalCreateInput, TerminalRegistryEventDto, TerminalResizeInput, TerminalSessionDto,
    TerminalShellsDto, TerminalSnapshotDto, TerminalStreamEventDto, TerminalWriteInput,
};
use tauri::State;
use tauri::ipc::Channel;

use super::{TauriTerminalRegistrySink, TauriTerminalStreamSink};

/// 读取当前平台受控终端 shell 候选、已选偏好与实际生效结果（每次调用重新探测，不缓存）。
#[tauri::command]
pub async fn get_terminal_shells(
    state: State<'_, ChatRuntime>,
) -> Result<TerminalShellsDto, IpcError> {
    state.get_terminal_shells().await
}

/// 设置或恢复自动受控终端 shell 偏好（原子写 `settings.json`，生效 `ShellKind` 改变时清空全部会话记忆规则）。
#[tauri::command]
pub async fn set_terminal_shell(
    state: State<'_, ChatRuntime>,
    input: SetTerminalShellInput,
) -> Result<TerminalShellsDto, IpcError> {
    state.set_terminal_shell(input).await
}

/// 创建全局人类交互真 PTY 终端（严检 `cwd` 有效性并规范化路径）。
#[tauri::command]
pub async fn terminal_create(
    state: State<'_, ChatRuntime>,
    input: TerminalCreateInput,
) -> Result<TerminalSessionDto, IpcError> {
    state.terminal_create(input).await
}

/// 原子订阅终端展示轨输出流并返回当前 `seq` 快照，后续事件严格满足 `event.seq > snapshot.seq`。
#[tauri::command]
pub async fn terminal_attach(
    state: State<'_, ChatRuntime>,
    input: TerminalAttachInput,
    on_data: Channel<TerminalStreamEventDto>,
) -> Result<TerminalSnapshotDto, IpcError> {
    state
        .terminal_attach(input, Arc::new(TauriTerminalStreamSink::new(on_data)))
        .await
}

/// 订阅终端注册表状态推送流（创建、状态/目录变化、疑似待交互、退出与关闭），返回当前初始快照列表。
#[tauri::command]
pub async fn terminal_watch_status(
    state: State<'_, ChatRuntime>,
    on_status: Channel<TerminalRegistryEventDto>,
) -> Result<Vec<TerminalSessionDto>, IpcError> {
    state
        .terminal_watch_status(Arc::new(TauriTerminalRegistrySink::new(on_status)))
        .await
}

/// 人类 UI 独占写入终端原始击键字节（单次限 16 KiB，严禁落盘、进 Trace 或暴露给 Agent 工具）。
#[tauri::command]
pub async fn terminal_write_input(
    state: State<'_, ChatRuntime>,
    input: TerminalWriteInput,
) -> Result<(), IpcError> {
    state.terminal_write_input(input).await
}

/// 调整指定终端 PTY 与虚拟屏尺寸（拒绝 0 行/列）。
#[tauri::command]
pub async fn terminal_resize(
    state: State<'_, ChatRuntime>,
    input: TerminalResizeInput,
) -> Result<(), IpcError> {
    state.terminal_resize(input).await
}

/// 关闭指定终端会话并回收完整子进程树。
#[tauri::command]
pub async fn terminal_close(
    state: State<'_, ChatRuntime>,
    input: TerminalCloseInput,
) -> Result<(), IpcError> {
    state.terminal_close(input).await
}

/// 列举全部全局用户终端会话元数据。
#[tauri::command]
pub fn terminal_list_sessions(
    state: State<'_, ChatRuntime>,
) -> Result<Vec<TerminalSessionDto>, IpcError> {
    state.terminal_list_sessions()
}
