//! 对话流、会话管理、上下文压缩、回退与图片附件 IPC 薄委托。

use std::sync::Arc;

use agent_runtime::{
    CancelRunAck, CancelRunInput, ChatRuntime, ChatStreamEnvelope, CompactSessionInput,
    CompactSessionResultDto, CopyImageInput, DeleteSessionAck, IpcError, PickImageFilesInput,
    PickedImageFilesDto, ReadImageFilesInput, RenameSessionInput, ResumeSessionInput,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, SaveImageAck, SaveImageInput,
    SendMessageInput, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetSessionApprovalModeInput, SetSessionWorkspaceInput, SkipRetryWaitAck, SkipRetryWaitInput,
    StartRunAck,
};
use tauri::ipc::Channel;
use tauri::{AppHandle, Runtime, State};

use crate::image_export::{copy_image_to_clipboard, save_image_via_dialog};
use crate::image_intake::{pick_image_files_via_dialog, read_image_files_from_paths};

use super::TauriChannelSink;

/// 同步校验入参、会话、激活模型与凭据并抢占锁，随后后台流式执行对话并经 `Channel` 推送脱敏事件。
#[tauri::command]
pub async fn send_message(
    state: State<'_, ChatRuntime>,
    input: SendMessageInput,
    on_event: Channel<ChatStreamEnvelope>,
) -> Result<StartRunAck, IpcError> {
    state
        .send_message(input, Arc::new(TauriChannelSink::new(on_event)))
        .await
}

/// 从已落盘历史检查点续跑指定会话（不追加重复用户消息），经 `Channel` 推送脱敏流事件。
#[tauri::command]
pub async fn resume_session(
    state: State<'_, ChatRuntime>,
    input: ResumeSessionInput,
    on_event: Channel<ChatStreamEnvelope>,
) -> Result<StartRunAck, IpcError> {
    state
        .resume_session_input(input, Arc::new(TauriChannelSink::new(on_event)))
        .await
}

/// 幂等跳过指定会话活跃运行当前代的重试退避等待；无等待或 `runId` 不匹配时返回 `{ accepted: false }`。
#[tauri::command]
pub fn skip_retry_wait(
    state: State<'_, ChatRuntime>,
    input: SkipRetryWaitInput,
) -> Result<SkipRetryWaitAck, IpcError> {
    state.skip_retry_wait_input(input)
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

/// 绑定、切换或清空指定会话的工作区根目录（不改动 `updatedAtMs`）；路径无效返回 `INVALID_WORKSPACE`。
#[tauri::command]
pub async fn set_session_workspace(
    state: State<'_, ChatRuntime>,
    input: SetSessionWorkspaceInput,
) -> Result<SessionSummaryDto, IpcError> {
    state.set_session_workspace(input).await
}

/// 切换指定会话的审批模式（`read_only` / `auto_edit` / `full_auto`）；活跃运行返回 `RUN_ALREADY_ACTIVE`。
#[tauri::command]
pub async fn set_session_approval_mode(
    state: State<'_, ChatRuntime>,
    input: SetSessionApprovalModeInput,
) -> Result<SessionSummaryDto, IpcError> {
    state.set_session_approval_mode(input).await
}

/// 预览回退到指定用户消息的影响清单；活跃会话返回 `RUN_ALREADY_ACTIVE`。
#[tauri::command]
pub async fn preview_rewind(
    state: State<'_, ChatRuntime>,
    input: RewindSessionInput,
) -> Result<RewindPreviewDto, IpcError> {
    state.preview_rewind(input).await
}

/// 独占执行三阶段安全会话回退：先全量预检并还原文件，再原子截断消息/轨迹/快照并清空本会话审批授权。
#[tauri::command]
pub async fn rewind_session(
    state: State<'_, ChatRuntime>,
    input: RewindSessionInput,
) -> Result<RewindSessionResultDto, IpcError> {
    state.rewind_session(input).await
}

/// 手动触发指定会话的非破坏性摘要压缩；与运行、删除、回退及并发压缩互斥，支持 `cancel_run` 取消。
#[tauri::command]
pub async fn compact_session(
    state: State<'_, ChatRuntime>,
    input: CompactSessionInput,
) -> Result<CompactSessionResultDto, IpcError> {
    state.compact_session(input).await
}

/// 拉起原生多选图片文件框，并在运行期完成路径越界/符号链接检查与图片编解码校验。
#[tauri::command]
pub async fn pick_image_files<R: Runtime>(
    app: AppHandle<R>,
    input: PickImageFilesInput,
) -> Result<PickedImageFilesDto, IpcError> {
    pick_image_files_via_dialog(&app, input).await
}

/// 校验并读取窗口原生拖放传入的本地图片文件列表，复用 `agent-runtime` 路径安全、20 MiB 与魔数校验。
#[tauri::command]
pub async fn read_image_files<R: Runtime>(
    app: AppHandle<R>,
    input: ReadImageFilesInput,
) -> Result<PickedImageFilesDto, IpcError> {
    read_image_files_from_paths(&app, input).await
}

/// 将受控图片原件解码为 RGBA 像素并写入系统剪贴板。
#[tauri::command]
pub async fn copy_image<R: Runtime>(
    app: AppHandle<R>,
    input: CopyImageInput,
) -> Result<(), IpcError> {
    copy_image_to_clipboard(&app, input).await
}

/// 先校验图片原件再拉起原生保存框将未重编码原字节写入本地文件。
#[tauri::command]
pub async fn save_image<R: Runtime>(
    app: AppHandle<R>,
    input: SaveImageInput,
) -> Result<SaveImageAck, IpcError> {
    save_image_via_dialog(&app, input).await
}
