//! 工作区内容信任状态写盘操作（`policy.json`，契约见 ADR-0032 第 3 节）。

use workspace_sandbox::{SandboxError, WorkspacePathValidator, canonicalize_workspace_root};

use crate::dto::{IpcError, SecurityPolicyDto, SetWorkspaceContentTrustInput};
use crate::policy_config::validate_persistent_policy_config;

use super::ChatRuntime;

/// 校验并规范化工作区目录路径：先经 `canonicalize_workspace_root` 拦截相对路径、空白、
/// 控制字符、`\0`、UNC、设备路径、不存在路径与非目录，再经 `WorkspacePathValidator`
/// 产出规范化展示根目录（Windows 已剥离 `\\?\` 前缀）。
fn canonicalize_trust_workspace_root(raw: &str) -> Result<String, IpcError> {
    let canonical = canonicalize_workspace_root(raw).map_err(|err| match err {
        SandboxError::InvalidWorkspaceRoot { reason, .. } => IpcError::invalid_input(reason),
    })?;
    let validator =
        WorkspacePathValidator::new(&canonical, Vec::new()).map_err(|err| match err {
            SandboxError::InvalidWorkspaceRoot { reason, .. } => IpcError::invalid_input(reason),
        })?;
    let display = validator
        .workspace_root()
        .to_str()
        .ok_or_else(|| IpcError::invalid_input("工作区路径包含无效 UTF-8 字符"))?;
    Ok(display.to_owned())
}

impl ChatRuntime {
    /// 记录或切换指定工作区目录的内容信任状态（`trusted` / `untrusted`），原子落盘 `policy.json`。
    ///
    /// 安全不变量：
    /// - 仅更新目标工作区的 `content_trust`，绝不写入 `command_prefixes`/`extra_dirs`/`allowed_tools`，也不改变 `default_mode`；
    /// - 与 `save_security_policy`、`revoke_workspace_trust` 及审批记住共用 `policy_write_lock` 写锁屏障；
    /// - 经 `WorkspacePathValidator` 规范化目录并通过 `trust_paths_equivalent` 复用既有工作区键，避免重复键裂变。
    pub async fn set_workspace_content_trust(
        &self,
        input: SetWorkspaceContentTrustInput,
    ) -> Result<SecurityPolicyDto, IpcError> {
        let raw_root = input.workspace_root;
        let canonical_root =
            tokio::task::spawn_blocking(move || canonicalize_trust_workspace_root(&raw_root))
                .await
                .map_err(|_| IpcError::internal_error("规范化工作区路径后台任务异常终止"))??;

        let write_guard = self.config.lock_policy_write().await;
        let mut next_policy = self.config.policy_snapshot();
        let changed = next_policy.set_workspace_content_trust(&canonical_root, input.decision)?;
        if changed {
            let validated = validate_persistent_policy_config(&next_policy)?;
            self.config
                .persist_policy(&write_guard, validated.clone())
                .await?;
            drop(write_guard);
            return Ok(validated.to_dto());
        }
        drop(write_guard);
        Ok(next_policy.to_dto())
    }
}
