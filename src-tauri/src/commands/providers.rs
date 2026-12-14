//! Provider 连接配置、模型探测/刷新与通用运行偏好 IPC 薄委托。

use agent_runtime::{
    ChatRuntime, DeleteProviderProfileInput, IpcError, RefreshProviderModelsInput,
    RuntimeStatusDto, SaveProviderProfileInput, SetActiveModelInput, SetCompactionSettingsInput,
    SetDefaultModelPolicyInput, SetDefaultReasoningEffortInput, SetMaxStepsInput,
    SetModelFavoriteInput, SetReasoningEffortInput, SyncProviderModelsInput,
    SyncProviderModelsResult, TestProviderModelInput, TestProviderModelResult,
};
use tauri::{AppHandle, Manager, Runtime, State};

/// 读取当前平台、多 Profile 非敏感连接配置与各配置钥匙串状态（返回值不含任何密钥）。
#[tauri::command]
pub async fn get_runtime_status<R: Runtime>(app: AppHandle<R>) -> RuntimeStatusDto {
    let runtime = app.state::<ChatRuntime>();
    runtime.get_runtime_status().await
}

/// 新增或更新单条连接配置（原子落盘 `providers.json`）及可选钥匙串密钥更新/清除。
#[tauri::command]
pub async fn save_provider_profile(
    state: State<'_, ChatRuntime>,
    input: SaveProviderProfileInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.save_provider_profile(input).await
}

/// 删除指定连接配置并清理对应钥匙串条目。
#[tauri::command]
pub async fn delete_provider_profile(
    state: State<'_, ChatRuntime>,
    input: DeleteProviderProfileInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.delete_provider_profile(input).await
}

/// 切换全局激活的连接配置与模型（须属于目标配置可用模型列表）。
#[tauri::command]
pub async fn set_active_model(
    state: State<'_, ChatRuntime>,
    input: SetActiveModelInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_active_model(input).await
}

/// 设置或关闭当前运行态思考推理强度（`effort: null` 关闭思考开关，非空为跨协议通用档位；仅更新内存态）。
#[tauri::command]
pub async fn set_reasoning_effort(
    state: State<'_, ChatRuntime>,
    input: SetReasoningEffortInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_reasoning_effort(input).await
}

/// 设置持久化默认模型策略（`recent` 或 `manual`，原子落盘 `providers.json`）。
#[tauri::command]
pub async fn set_default_model_policy(
    state: State<'_, ChatRuntime>,
    input: SetDefaultModelPolicyInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_default_model_policy(input).await
}

/// 设置持久化默认思考推理强度（原子落盘 `settings.json`，不强改当前进行中会话思考等级）。
#[tauri::command]
pub async fn set_default_reasoning_effort(
    state: State<'_, ChatRuntime>,
    input: SetDefaultReasoningEffortInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_default_reasoning_effort(input).await
}

/// 按当前默认模型策略与默认思考等级重置运行态（供新建对话与空草稿同步调用）。
#[tauri::command]
pub async fn apply_chat_defaults(
    state: State<'_, ChatRuntime>,
) -> Result<RuntimeStatusDto, IpcError> {
    state.apply_chat_defaults().await
}

/// 收藏或取消收藏指定连接配置下的可用模型。
#[tauri::command]
pub async fn set_model_favorite(
    state: State<'_, ChatRuntime>,
    input: SetModelFavoriteInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_model_favorite(input).await
}

/// 设置或清除全局单轮最大执行步数（原子落盘 `settings.json`，`maxSteps: null` 不设上限，非空范围 `1..=1000`）。
#[tauri::command]
pub async fn set_max_steps(
    state: State<'_, ChatRuntime>,
    input: SetMaxStepsInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_max_steps(input).await
}

/// 设置全局上下文自动压缩开关与触发阈值百分比（只写 `settings.json`，阈值须在 `50..=85`）。
#[tauri::command]
pub async fn set_compaction_settings(
    state: State<'_, ChatRuntime>,
    input: SetCompactionSettingsInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_compaction_settings(input).await
}

/// 通过上游协议 `/v1/models` 同步可用模型列表（可选传入仅本次有效的临时 API 密钥）。
#[tauri::command]
pub async fn sync_provider_models(
    state: State<'_, ChatRuntime>,
    input: SyncProviderModelsInput,
) -> Result<SyncProviderModelsResult, IpcError> {
    state.sync_provider_models(input).await
}

/// 按已落盘连接配置刷新上游可用模型列表并原子写回 `syncedModels`（ADR-0021 第 5 节）。
#[tauri::command]
pub async fn refresh_provider_models(
    state: State<'_, ChatRuntime>,
    input: RefreshProviderModelsInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.refresh_provider_models(input).await
}

/// 向目标连接配置的指定模型发起最小流式连通探测，返回实测首响延迟或脱敏错误（T-061）。
#[tauri::command]
pub async fn test_provider_model(
    state: State<'_, ChatRuntime>,
    input: TestProviderModelInput,
) -> Result<TestProviderModelResult, IpcError> {
    state.test_provider_model(input).await
}
