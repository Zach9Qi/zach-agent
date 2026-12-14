//! IPC 入口层：只做参数绑定、通道适配与委托无头运行时，业务逻辑留在 `agent-core` 与 `agent-runtime`。
// Tauri 2 `#[tauri::command]` 宏对异步 `Result` 命令生成的展开代码会触发 `let_underscore_must_use`；
// 本文件仅含薄命令委托，且 `tests/layering.rs` 额外机械锁死本文件生产源码不得手写 `let _ =`。
#![allow(clippy::let_underscore_must_use)]

use std::fmt;
use std::sync::Arc;

use agent_runtime::{
    AppInfo, CancelRunAck, CancelRunInput, ChatRuntime, ChatStreamEnvelope, CompactSessionInput,
    CompactSessionResultDto, CopyImageInput, DeleteProviderProfileInput, DeleteSessionAck,
    IpcError, PickImageFilesInput, PickedImageFilesDto, ReadImageFilesInput,
    RefreshProviderModelsInput, RenameSessionInput, ResolveApprovalAck, ResolveApprovalInput,
    RevokeWorkspaceTrustInput, RewindPreviewDto, RewindSessionInput, RewindSessionResultDto,
    RuntimeStatusDto, SaveImageAck, SaveImageInput, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SecurityPolicyDto, SendMessageInput, SessionDetailDto, SessionIdInput,
    SessionSummaryDto, SetActiveModelInput, SetCompactionSettingsInput, SetDefaultModelPolicyInput,
    SetDefaultReasoningEffortInput, SetMaxStepsInput, SetModelFavoriteInput,
    SetReasoningEffortInput, SetSessionApprovalModeInput, SetSessionWorkspaceInput,
    SetTerminalShellInput, StartRunAck, StreamSink, SyncProviderModelsInput,
    SyncProviderModelsResult, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput,
    TerminalRegistryEventDto, TerminalRegistrySink, TerminalResizeInput, TerminalSessionDto,
    TerminalShellsDto, TerminalSnapshotDto, TerminalStreamEventDto, TerminalStreamSink,
    TerminalWriteInput, TestProviderModelInput, TestProviderModelResult,
};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::image_export::{copy_image_to_clipboard, save_image_via_dialog};
use crate::image_intake::{pick_image_files_via_dialog, read_image_files_from_paths};

/// 将 Tauri `Channel<ChatStreamEnvelope>` 适配为无头 [`StreamSink`] 的桌面薄桥接。
pub struct TauriChannelSink(Channel<ChatStreamEnvelope>);

impl TauriChannelSink {
    #[must_use]
    pub const fn new(channel: Channel<ChatStreamEnvelope>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriChannelSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriChannelSink").finish_non_exhaustive()
    }
}

impl StreamSink for TauriChannelSink {
    fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String> {
        self.0.send(envelope).map_err(|err| err.to_string())
    }
}

/// 将 Tauri `Channel<TerminalStreamEventDto>` 适配为无头 [`TerminalStreamSink`] 的桌面薄桥接。
pub struct TauriTerminalStreamSink(Channel<TerminalStreamEventDto>);

impl TauriTerminalStreamSink {
    #[must_use]
    pub const fn new(channel: Channel<TerminalStreamEventDto>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriTerminalStreamSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriTerminalStreamSink")
            .finish_non_exhaustive()
    }
}

impl TerminalStreamSink for TauriTerminalStreamSink {
    fn send(&self, event: TerminalStreamEventDto) -> Result<(), String> {
        self.0.send(event).map_err(|err| err.to_string())
    }
}

/// 将 Tauri `Channel<TerminalRegistryEventDto>` 适配为无头 [`TerminalRegistrySink`] 的桌面薄桥接。
pub struct TauriTerminalRegistrySink(Channel<TerminalRegistryEventDto>);

impl TauriTerminalRegistrySink {
    #[must_use]
    pub const fn new(channel: Channel<TerminalRegistryEventDto>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriTerminalRegistrySink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriTerminalRegistrySink")
            .finish_non_exhaustive()
    }
}

impl TerminalRegistrySink for TauriTerminalRegistrySink {
    fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String> {
        self.0.send(event).map_err(|err| err.to_string())
    }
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

/// 读取当前持久化安全策略配置快照（含默认禁用路径基线与强制开启的高危基线状态）。
#[tauri::command]
pub fn get_security_policy(state: State<'_, ChatRuntime>) -> Result<SecurityPolicyDto, IpcError> {
    Ok(state.get_security_policy())
}

/// 校验并原子保存持久化安全策略（`policy.json`），成功后立即清空全部会话内存“始终允许”缓存。
#[tauri::command]
pub async fn save_security_policy(
    state: State<'_, ChatRuntime>,
    input: SaveSecurityPolicyInput,
) -> Result<SecurityPolicyDto, IpcError> {
    state.save_security_policy(input).await
}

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

/// 撤销指定工作区下全部或单条持久信任（命令前缀、工作区外授权目录或外部工具）；若被并发写锁冲突则串行等候。
#[tauri::command]
pub async fn revoke_workspace_trust(
    state: State<'_, ChatRuntime>,
    input: RevokeWorkspaceTrustInput,
) -> Result<SecurityPolicyDto, IpcError> {
    state.revoke_workspace_trust(input).await
}

/// 绑定、切换或清空指定会话的工作区根目录（不改动 `updatedAtMs`）；运行中返回 `RUN_ALREADY_ACTIVE`，路径无效返回 `INVALID_WORKSPACE`。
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

/// 提交人工审批裁决并恢复指定运行中挂起的工具调用；过期 `runId` 或已处理返回 `{ resolved: false }`，伪造 `optionId` 或非法记住载荷返回 `INVALID_INPUT`。
#[tauri::command]
pub async fn resolve_approval(
    state: State<'_, ChatRuntime>,
    input: ResolveApprovalInput,
) -> Result<ResolveApprovalAck, IpcError> {
    state.resolve_approval(input).await
}

/// 预览回退到指定用户消息的影响清单（受影响文件、后续轮数、是否运行过终端命令及预检阻断原因）；活跃会话返回 `RUN_ALREADY_ACTIVE`。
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

/// 设置全局上下文自动压缩开关与触发阈值百分比（只写 `settings.json`，阈值须在 `50..=85`）。
#[tauri::command]
pub async fn set_compaction_settings(
    state: State<'_, ChatRuntime>,
    input: SetCompactionSettingsInput,
) -> Result<RuntimeStatusDto, IpcError> {
    state.set_compaction_settings(input).await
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
