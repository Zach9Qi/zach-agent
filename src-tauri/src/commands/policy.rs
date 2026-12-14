//! 持久化安全策略、工作区内容信任与审批裁决 IPC 薄委托。

use agent_runtime::{
    ChatRuntime, IpcError, ResolveApprovalAck, ResolveApprovalInput, RevokeWorkspaceTrustInput,
    SaveSecurityPolicyInput, SecurityPolicyDto, SetWorkspaceContentTrustInput,
};
use tauri::State;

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

/// 撤销指定工作区下全部或单条持久信任（命令前缀、工作区外授权目录、外部工具或内容信任）。
#[tauri::command]
pub async fn revoke_workspace_trust(
    state: State<'_, ChatRuntime>,
    input: RevokeWorkspaceTrustInput,
) -> Result<SecurityPolicyDto, IpcError> {
    state.revoke_workspace_trust(input).await
}

/// 记录或切换指定工作区目录的内容信任状态（`trusted` / `untrusted`），仅更新 `contentTrust`。
#[tauri::command]
pub async fn set_workspace_content_trust(
    state: State<'_, ChatRuntime>,
    input: SetWorkspaceContentTrustInput,
) -> Result<SecurityPolicyDto, IpcError> {
    state.set_workspace_content_trust(input).await
}

/// 提交人工审批裁决并恢复指定运行中挂起的工具调用。
#[tauri::command]
pub async fn resolve_approval(
    state: State<'_, ChatRuntime>,
    input: ResolveApprovalInput,
) -> Result<ResolveApprovalAck, IpcError> {
    state.resolve_approval(input).await
}
