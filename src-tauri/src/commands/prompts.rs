//! 提示词、角色预设切换、生效预览与资产管理 IPC 薄委托。

use agent_runtime::{
    ChatRuntime, EffectivePromptPreviewDto, GetEffectivePromptPreviewInput,
    GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto,
    IpcError, ListPresetsResultDto, OpenPromptAssetsDirInput, PromptAssetDeleteInput,
    PromptAssetSaveInput, PromptAssetsSnapshotDto, PromptSettingsDto, SessionSummaryDto,
    SetSessionPresetInput, UpdatePromptSettingsInput,
};
use tauri::{AppHandle, Runtime, State};
use tauri_plugin_opener::OpenerExt;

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

/// 读取用户全局与（若传入且已信任）工作区级全部提示词资产、设置与诊断快照。
#[tauri::command]
pub async fn get_prompt_assets_snapshot(
    state: State<'_, ChatRuntime>,
    input: GetPromptAssetsSnapshotInput,
) -> Result<PromptAssetsSnapshotDto, IpcError> {
    state.get_prompt_assets_snapshot(input).await
}

/// 校验并原子保存用户全局提示词资产（`profile` / `preset` / `rule` / `template`），返回最新快照。
#[tauri::command]
pub async fn save_prompt_asset(
    state: State<'_, ChatRuntime>,
    input: PromptAssetSaveInput,
) -> Result<PromptAssetsSnapshotDto, IpcError> {
    state.save_prompt_asset(input).await
}

/// 校验并删除用户全局提示词资产（拒绝删除内置与空间只读项），返回最新快照。
#[tauri::command]
pub async fn delete_prompt_asset(
    state: State<'_, ChatRuntime>,
    input: PromptAssetDeleteInput,
) -> Result<PromptAssetsSnapshotDto, IpcError> {
    state.delete_prompt_asset(input).await
}

/// 校验源目录并安全导入外部技能包至 `<app_config_dir>/skills/<id>/`。
#[tauri::command]
pub async fn import_skill_directory(
    state: State<'_, ChatRuntime>,
    input: ImportSkillDirectoryInput,
) -> Result<ImportSkillDirectoryResultDto, IpcError> {
    state.import_skill_directory(input).await
}

/// 校验 `defaultPresetId` 与 `externalInstructionsEnabled` 并原子更新 `settings.json`。
#[tauri::command]
pub async fn update_prompt_settings(
    state: State<'_, ChatRuntime>,
    input: UpdatePromptSettingsInput,
) -> Result<PromptSettingsDto, IpcError> {
    state.update_prompt_settings(input).await
}

/// 按闭集枚举在 Rust 侧解析并确保提示词资产目录存在，再交宿主安全打开（零前端路径入参）。
#[tauri::command]
pub async fn open_prompt_assets_dir<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, ChatRuntime>,
    input: OpenPromptAssetsDirInput,
) -> Result<(), IpcError> {
    let dir = state.resolve_prompt_assets_dir(input.kind).await?;
    let path_str = dir
        .to_str()
        .ok_or_else(|| IpcError::internal_error("资产目录路径包含无效 UTF-8 字符"))?
        .to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        app.opener()
            .open_path(path_str, None::<&str>)
            .map_err(|err| IpcError::internal_error(format!("打开提示词资产目录失败：{err}")))
    })
    .await
    .map_err(|_| IpcError::internal_error("打开提示词资产目录后台任务异常终止"))?
}
