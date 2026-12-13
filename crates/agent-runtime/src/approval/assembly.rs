//! 宿主工作区工具装配与线性审批策略引擎工厂（ADR-0028 第 3、5 节）。
//!
//! 边界不变量：
//! - 未绑定工作区会话（`workspace_root == None`）不分配临时锚点目录，
//!   仅装配全局用户终端只读观测工具与不依赖工作区的外部工具；
//! - 已绑定工作区会话完整装配工作区文件工具、一次性受控终端工具、全局终端只读工具及外部工具；
//! - 全文件严禁硬编码内置工具名与策略补丁（`G-11`）。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{ApprovalMode, FileSnapshotRecorder, LocalImageSnapshotRecorder, Tool};
use approval_policy::{
    ApprovalPolicyEngine, NoopTrustLookup, PolicyConfig, PolicyError, SandboxError, TrustLookup,
};
use terminal_pty::{PtyManager, ResolvedShell};
use tool_fs::{FsSandboxConfig, OutsidePolicy as FsOutsidePolicy, builtin_fs_tools};
use tool_terminal::{
    OutsidePolicy as TerminalOutsidePolicy, TerminalConfig, TerminalConfigError, TerminalTool,
    builtin_terminal_aux_tools,
};

use crate::dto::IpcError;
use crate::policy_config::PersistentPolicyConfig;

/// 按工作区与运行模式装配好的工具列表及 6 步线性审批策略引擎。
pub type WorkspaceToolsAndEngine = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

/// 工作区工具装配期注入的可选运行时服务句柄集合。
#[derive(Default, Clone)]
pub struct WorkspaceRuntimeServices {
    pub snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
    pub local_image_snapshot_recorder: Option<Arc<dyn LocalImageSnapshotRecorder>>,
    pub pty_manager: Option<Arc<PtyManager>>,
    /// 受控会话级命令溢写日志目录（配置后内置执行工具超限溢写到此，且允许只读工具读取）。
    pub exec_log_dir: Option<PathBuf>,
}

impl fmt::Debug for WorkspaceRuntimeServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceRuntimeServices")
            .field(
                "snapshot_recorder",
                &self.snapshot_recorder.as_ref().map(|_| ".."),
            )
            .field(
                "local_image_snapshot_recorder",
                &self.local_image_snapshot_recorder.as_ref().map(|_| ".."),
            )
            .field("pty_manager", &self.pty_manager.is_some())
            .field("exec_log_dir", &self.exec_log_dir)
            .finish()
    }
}

fn ensure_safe_exec_log_dir(dir: &Path) -> Result<PathBuf, IpcError> {
    workspace_sandbox::ensure_safe_directory(dir).map_err(|reason| {
        IpcError::internal_error(format!(
            "无法安全准备会话执行日志目录 `{}`: {reason}",
            dir.display()
        ))
    })
}

fn map_policy_error(err: PolicyError) -> IpcError {
    match err {
        PolicyError::Sandbox(SandboxError::InvalidWorkspaceRoot { reason, .. }) => {
            IpcError::invalid_workspace(format!("工作区目录不可用: {reason}"))
        }
    }
}

fn map_terminal_error(err: TerminalConfigError) -> IpcError {
    match err {
        TerminalConfigError::InvalidWorkspaceRoot { reason, .. } => {
            IpcError::invalid_workspace(format!("工作区目录不可用: {reason}"))
        }
        TerminalConfigError::InvalidConfig { message } => {
            IpcError::internal_error(format!("受控终端配置无效: {message}"))
        }
    }
}

/// 构造 `ApprovalPolicyEngine` 所用的不可变回合配置（第 5 步信任查询经实时 `TrustLookup` 委托）。
#[must_use]
pub fn build_policy_config(
    workspace_root: Option<&str>,
    mode: ApprovalMode,
    policy: &PersistentPolicyConfig,
    shell: Option<&ResolvedShell>,
    read_only_allowed_roots: Vec<PathBuf>,
    trust: Arc<dyn TrustLookup>,
) -> PolicyConfig {
    PolicyConfig::new(workspace_root)
        .with_mode(mode)
        .with_shell_kind(shell.map(|resolved| resolved.kind))
        .with_protected_paths(policy.protected_paths.clone())
        .with_read_only_allowed_roots(read_only_allowed_roots)
        .with_trust(trust)
}

/// 按工作区规范路径（`None` 表示未绑定工作区）、持久化策略、`ApprovalMode` 与实时信任视图装配工具及引擎。
///
/// - 当 `workspace_root == Some(canonical_ws)`：完整装配工作区文件工具、一次性受控终端工具（若有可用 shell）、全局终端只读观测工具及不重名的外部工具；
/// - 当 `workspace_root == None`：仅装配全局终端只读观测工具（若有 `pty_manager`）与外部工具，`PolicyConfig.workspace_root` 保持为 `None`。
pub fn build_tools_and_engine_with_runtime_services(
    workspace_root: Option<&str>,
    mode: ApprovalMode,
    policy: &PersistentPolicyConfig,
    trust: Arc<dyn TrustLookup>,
    extra_tools: &[Arc<dyn Tool>],
    shell: Option<&ResolvedShell>,
    services: WorkspaceRuntimeServices,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    let WorkspaceRuntimeServices {
        snapshot_recorder,
        local_image_snapshot_recorder,
        pty_manager,
        exec_log_dir,
    } = services;

    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    let mut read_only_allowed_roots = Vec::new();
    let effective_shell;

    if let Some(canonical_ws) = workspace_root {
        let canon_log_dir = match exec_log_dir {
            Some(dir) => {
                let canon = ensure_safe_exec_log_dir(&dir)?;
                read_only_allowed_roots.push(canon.clone());
                Some(canon)
            }
            None => None,
        };

        let mut fs_config = FsSandboxConfig::new(canonical_ws)
            .with_denied_path_patterns(policy.protected_paths.iter().cloned())
            .with_outside_workspace(FsOutsidePolicy::AllowViaApprovalGate);
        if let Some(ref log_dir) = canon_log_dir {
            fs_config = fs_config.with_read_only_root(log_dir.clone());
        }
        if let Some(recorder) = snapshot_recorder {
            fs_config = fs_config.with_snapshot_recorder(recorder);
        }
        if let Some(recorder) = local_image_snapshot_recorder {
            fs_config = fs_config.with_local_image_snapshot_recorder(recorder);
        }
        let fs_tools =
            builtin_fs_tools(fs_config).map_err(|err| map_policy_error(PolicyError::from(err)))?;
        tools.extend(fs_tools);

        if let Some(resolved_shell) = shell {
            let mut terminal_config = TerminalConfig::new(canonical_ws, resolved_shell.clone())
                .with_denied_path_patterns(policy.protected_paths.iter().cloned())
                .with_outside_workspace(TerminalOutsidePolicy::AllowViaApprovalGate);
            if let Some(ref log_dir) = canon_log_dir {
                terminal_config = terminal_config.with_spill_log_dir(log_dir.clone());
            }
            let terminal_tool = TerminalTool::new(terminal_config).map_err(map_terminal_error)?;
            tools.push(Arc::new(terminal_tool));
        }
        effective_shell = shell;
    } else {
        effective_shell = None;
    }

    if let Some(pty) = pty_manager {
        tools.extend(builtin_terminal_aux_tools(pty));
    }

    for extra in extra_tools {
        let extra_name = extra.definition().name;
        if !tools.iter().any(|t| t.definition().name == extra_name) {
            tools.push(Arc::clone(extra));
        }
    }

    let policy_config = build_policy_config(
        workspace_root,
        mode,
        policy,
        effective_shell,
        read_only_allowed_roots,
        trust,
    );
    let engine = ApprovalPolicyEngine::new(policy_config).map_err(map_policy_error)?;
    Ok((tools, Arc::new(engine)))
}

/// 便捷构造已绑定工作区的工具集与默认空信任策略引擎（供无运行时服务集成测试复用）。
pub fn build_workspace_tools_and_engine(
    canonical_workspace_root: &str,
    mode: ApprovalMode,
    shell: Option<&ResolvedShell>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_tools_and_engine_with_runtime_services(
        Some(canonical_workspace_root),
        mode,
        &PersistentPolicyConfig::default(),
        Arc::new(NoopTrustLookup),
        &[],
        shell,
        WorkspaceRuntimeServices::default(),
    )
}
