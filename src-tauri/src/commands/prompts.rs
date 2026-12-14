//! 提示词、角色预设切换与生效预览 IPC 薄委托。

use agent_runtime::{
    ChatRuntime, EffectivePromptPreviewDto, GetEffectivePromptPreviewInput, IpcError,
    ListPresetsResultDto, SessionSummaryDto, SetSessionPresetInput,
};
use tauri::State;

/// 列出全部已启用的角色预设及当前全局默认预设 ID。
#[tauri::command]
pub fn list_presets(state: State<'_, ChatRuntime>) -> Result<ListPresetsResultDto, IpcError> {
    Ok(state.list_presets())
}

/// 切换空或闲置会话的角色预设（传入 `null` 清空回通用 L0）；运行中会话拒绝变更。
#[tauri::command]
pub async fn set_session_preset(
    state: State<'_, ChatRuntime>,
    input: SetSessionPresetInput,
) -> Result<SessionSummaryDto, IpcError> {
    state.set_session_preset(input).await
}

/// 只读预览会话或草稿上下文的生效系统提示词分段、来源清单、估算 Token、收窄后工具集与诊断。
#[tauri::command]
pub async fn get_effective_prompt_preview(
    state: State<'_, ChatRuntime>,
    input: GetEffectivePromptPreviewInput,
) -> Result<EffectivePromptPreviewDto, IpcError> {
    state.get_effective_prompt_preview(input).await
}
