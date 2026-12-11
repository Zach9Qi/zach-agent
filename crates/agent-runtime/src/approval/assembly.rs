//! 宿主工作区工具与不可变审批策略配置装配器。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{FileSnapshotRecorder, SessionAlwaysScope, Tool, ToolPolicyMetadata};
use approval_policy::{
    ApprovalPolicyEngine, PolicyConfig, PolicyEffect, PolicyError, PolicyRule, RuleMatcher,
    WorkspaceBoundary,
};
use command_guard::ShellSyntax;
use terminal_pty::PtyManager;
use tool_fs::{
    FsSandboxConfig, OutsidePolicy as FsOutsidePolicy, builtin_fs_tool_metadata, builtin_fs_tools,
};
use tool_terminal::{
    OutsidePolicy as TerminalOutsidePolicy, ResolvedShell, TerminalConfig, TerminalConfigError,
    TerminalTool, builtin_terminal_aux_tools, builtin_terminal_tool_metadata,
};

use crate::dto::{BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, IpcError};
use crate::policy_config::PersistentPolicyConfig;

/// ADR-0012 第 4 节冻结的默认禁用路径基线（工作区内与越界双层阻断）。
pub const DEFAULT_DENIED_PATH_PATTERNS: [&str; 9] = [
    "**/.env",
    "**/.env.*",
    "**/secrets/**",
    "secrets/**",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/.git/credentials",
];

/// 无可用 shell 时策略层采用的命令语法：PowerShell 保守判定比 POSIX 更严，用于兜底附加命令工具。
const FALLBACK_COMMAND_SYNTAX: ShellSyntax = ShellSyntax::PowerShell;

/// 未绑定工作区会话在 `SessionApprovalStore` 中的隔离键（不与任意磁盘路径冲突）。
pub const UNBOUND_WORKSPACE_APPROVAL_KEY: &str = "__unbound__";

/// 按工作区装配好的内置工具列表与审批策略引擎。
pub type WorkspaceToolsAndEngine = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

/// 工作区工具装配期注入的可选运行时服务句柄集合。
#[derive(Default, Clone)]
pub struct WorkspaceRuntimeServices {
    pub snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
    pub pty_manager: Option<Arc<PtyManager>>,
    /// 受控会话级命令溢写日志目录（配置后 `exec` 超限溢写到此，且 `read` 只读可读、`write`/`edit` 禁写）。
    pub exec_log_dir: Option<PathBuf>,
}

impl fmt::Debug for WorkspaceRuntimeServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceRuntimeServices")
            .field(
                "snapshot_recorder",
                &self.snapshot_recorder.as_ref().map(|_| ".."),
            )
            .field("pty_manager", &self.pty_manager.is_some())
            .field("exec_log_dir", &self.exec_log_dir)
            .finish()
    }
}

/// 唯一允许读取冻结 IPC `BuiltinToolDefaultsDto` 并将 7 个内置工具默认开关映射为基线规则的装配函数。
fn append_builtin_tool_default_rules(config: &mut PolicyConfig, defaults: &BuiltinToolDefaultsDto) {
    use tool_fs::{TOOL_EDIT, TOOL_FIND, TOOL_GREP, TOOL_READ, TOOL_WRITE};
    use tool_terminal::{TOOL_EXEC, TOOL_TERMINALS};

    let file_tool_defaults = [
        (TOOL_READ, defaults.read, "读取工作区内文件"),
        (TOOL_WRITE, defaults.write, "写入工作区内文件"),
        (TOOL_EDIT, defaults.edit, "编辑工作区内文件"),
        (TOOL_GREP, defaults.grep, "搜索工作区内文本"),
        (TOOL_FIND, defaults.find, "查找与列举工作区目录文件"),
    ];
    for (tool_name, action, desc) in file_tool_defaults {
        match action {
            BuiltinToolPolicyActionDto::Allow => {
                config.rules.push(PolicyRule {
                    id: format!("default-allow-{tool_name}"),
                    effect: PolicyEffect::Allow,
                    matcher: RuleMatcher {
                        tool_name: Some(tool_name.to_owned()),
                        workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                        path_pattern: None,
                        command_pattern: None,
                    },
                    reason: format!("默认允许{desc}"),
                });
            }
            BuiltinToolPolicyActionDto::Ask => {}
            BuiltinToolPolicyActionDto::Deny => {
                config.rules.push(PolicyRule {
                    id: format!("default-deny-{tool_name}"),
                    effect: PolicyEffect::Deny,
                    matcher: RuleMatcher {
                        tool_name: Some(tool_name.to_owned()),
                        workspace_boundary: WorkspaceBoundary::Any,
                        path_pattern: None,
                        command_pattern: None,
                    },
                    reason: format!("策略禁止调用 `{tool_name}`"),
                });
            }
        }
    }

    let terminal_tool_defaults = [
        (TOOL_EXEC, defaults.exec, "在工作区内执行受控终端命令"),
        (
            TOOL_TERMINALS,
            defaults.terminals,
            "按需查看用户打开的全局终端面板",
        ),
    ];
    for (tool_name, action, desc) in terminal_tool_defaults {
        match action {
            BuiltinToolPolicyActionDto::Allow => {
                // 省略 cwd 时 observed_boundary 为 None，纯终端工具亦无路径检查，需使用 Any；
                // 显式或投影越界 cwd 已由 summarize_path_checks 升格 Ask(High) 并击穿工具级 Allow。
                config.rules.push(PolicyRule {
                    id: format!("default-allow-{tool_name}"),
                    effect: PolicyEffect::Allow,
                    matcher: RuleMatcher {
                        tool_name: Some(tool_name.to_owned()),
                        workspace_boundary: WorkspaceBoundary::Any,
                        path_pattern: None,
                        command_pattern: None,
                    },
                    reason: format!("默认允许{desc}"),
                });
            }
            BuiltinToolPolicyActionDto::Ask => {}
            BuiltinToolPolicyActionDto::Deny => {
                config.rules.push(PolicyRule {
                    id: format!("default-deny-{tool_name}"),
                    effect: PolicyEffect::Deny,
                    matcher: RuleMatcher {
                        tool_name: Some(tool_name.to_owned()),
                        workspace_boundary: WorkspaceBoundary::Any,
                        path_pattern: None,
                        command_pattern: None,
                    },
                    reason: format!("策略禁止调用 `{tool_name}`"),
                });
            }
        }
    }
}

fn apply_policy_settings_rules(
    mut config: PolicyConfig,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
) -> PolicyConfig {
    config.enable_high_risk_command_baseline = true;
    for pattern in &policy.denied_path_patterns {
        config = config.with_denied_path_pattern(pattern.clone());
    }
    append_builtin_tool_default_rules(&mut config, &policy.builtin_defaults);
    for rule in &policy.custom_rules {
        config = config.with_rule(rule.to_policy_rule());
    }
    config = config.with_rules(extra_rules.iter().cloned());
    config
}

/// 构造绑定工作区的默认不可变策略配置（允许注入测试用附加基线规则）。
#[must_use]
pub fn build_default_policy_config(
    canonical_workspace_root: &str,
    extra_rules: &[PolicyRule],
) -> PolicyConfig {
    build_policy_config_from_settings(
        canonical_workspace_root,
        &PersistentPolicyConfig::default(),
        extra_rules,
    )
}

/// 按持久化安全策略快照构造不可变 `PolicyConfig`（契约见 ADR-0013 第 3 节与 ADR-0020 第 3 节）。
///
/// 安全约束：
/// - 保持 `inspect_default_path_keys = true` 与 `inspect_default_command_keys = true`（对未声明工具 fail-closed 兜底）；
/// - 全部内置工具以 `ToolPolicyMetadata`（`declared = true`）注册，自然关闭默认猜键而不误伤外部未声明工具；
/// - 强制保持 `enable_high_risk_command_baseline = true`；
/// - 内置工具默认设为 `ask` 时刻意不生成任何 `PolicyRule`，以保留流内“始终允许”会话放行机制。
#[must_use]
pub fn build_policy_config_from_settings(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
) -> PolicyConfig {
    let mut config = PolicyConfig::new(canonical_workspace_root);
    for (name, meta) in builtin_fs_tool_metadata() {
        config = config.with_tool_metadata(name, meta);
    }
    for (name, meta) in builtin_terminal_tool_metadata() {
        config = config.with_tool_metadata(name, meta);
    }
    apply_policy_settings_rules(config, policy, extra_rules)
}

/// 基于已装配的工具实例列表构造不可变 `PolicyConfig`，直接从每个工具的 `Tool::policy_metadata()` 注册策略规格；
/// `command_syntax` 取本轮 shell 快照的语法（ADR-0022 第 4 节）。
#[must_use]
pub fn build_policy_config_for_tools(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    tools: &[Arc<dyn Tool>],
    command_syntax: ShellSyntax,
) -> PolicyConfig {
    build_policy_config_for_tools_with_extra_roots(
        canonical_workspace_root,
        policy,
        extra_rules,
        tools,
        command_syntax,
        &[],
    )
}

/// 为已实例化的一组工具构造对应的策略引擎配置，并附带受控只读/额外授权目录。
#[must_use]
pub fn build_policy_config_for_tools_with_extra_roots(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    tools: &[Arc<dyn Tool>],
    command_syntax: ShellSyntax,
    extra_allowed_roots: &[PathBuf],
) -> PolicyConfig {
    let mut config = PolicyConfig::new(canonical_workspace_root)
        .with_command_syntax(command_syntax)
        .with_extra_allowed_roots(extra_allowed_roots.iter().cloned());
    for tool in tools {
        config = config.with_tool(tool.as_ref());
    }
    apply_policy_settings_rules(config, policy, extra_rules)
}

fn ensure_safe_exec_log_dir(dir: &Path) -> Result<PathBuf, IpcError> {
    if let Ok(meta) = std::fs::symlink_metadata(dir)
        && meta.file_type().is_symlink()
    {
        return Err(IpcError::internal_error(format!(
            "会话执行日志目录禁止为符号链接: {}",
            dir.display()
        )));
    }
    std::fs::create_dir_all(dir).map_err(|err| {
        IpcError::internal_error(format!(
            "无法创建会话执行日志目录 `{}`: {err}",
            dir.display()
        ))
    })?;
    let canon = std::fs::canonicalize(dir).map_err(|err| {
        IpcError::internal_error(format!(
            "无法规范化会话执行日志目录 `{}`: {err}",
            dir.display()
        ))
    })?;
    Ok(workspace_sandbox::strip_display_path(&canon))
}

/// 按规范化工作区根目录、默认安全策略与本轮 shell 快照装配内置工具与策略引擎。
pub fn build_workspace_tools_and_engine(
    canonical_workspace_root: &str,
    extra_rules: &[PolicyRule],
    shell: Option<&ResolvedShell>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_policy(
        canonical_workspace_root,
        &PersistentPolicyConfig::default(),
        extra_rules,
        shell,
    )
}

/// 按规范化工作区根目录与持久化安全策略快照装配内置文件沙箱工具、受控终端工具与不可变策略引擎。
///
/// 内置工具启用 `OutsidePolicy::AllowViaApprovalGate`，由宿主 `SessionApprovalHook` + `ApprovalBroker`
/// 统一把关越界高风险审批，同时持久化 `denied_path_patterns` 同步注入 `FsSandboxConfig`/`TerminalConfig`/`PolicyConfig`。
pub fn build_workspace_tools_and_engine_with_policy(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    shell: Option<&ResolvedShell>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_policy_and_tools(
        canonical_workspace_root,
        policy,
        extra_rules,
        &[],
        shell,
    )
}

/// 按规范化工作区根目录、持久化安全策略快照、附加工具与本轮 shell 快照装配完整工具列表与策略引擎
/// （所有工具均经 `Tool::policy_metadata()` 注册）。`shell` 为 `None`（本轮无可用 shell）时不装配 `exec`。
pub fn build_workspace_tools_and_engine_with_policy_and_tools(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    extra_tools: &[Arc<dyn Tool>],
    shell: Option<&ResolvedShell>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_snapshot_recorder(
        canonical_workspace_root,
        policy,
        extra_rules,
        extra_tools,
        shell,
        None,
    )
}

/// 同 [`build_workspace_tools_and_engine_with_policy_and_tools`]，并向内置文件工具注入可选的写前快照采集器。
pub fn build_workspace_tools_and_engine_with_snapshot_recorder(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    extra_tools: &[Arc<dyn Tool>],
    shell: Option<&ResolvedShell>,
    snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_runtime_services(
        canonical_workspace_root,
        policy,
        extra_rules,
        extra_tools,
        shell,
        WorkspaceRuntimeServices {
            snapshot_recorder,
            ..WorkspaceRuntimeServices::default()
        },
    )
}

/// 完整工作区工具装配入口：向文件工具注入可选写前快照采集器，向只读用户终端观测工具注入可选 `Arc<PtyManager>`。
/// `exec`（若有可用 shell）固定经一次性真 PTY 引擎执行，与 `PtyManager` 零共享；
/// 当 `pty_manager = Some(pty)` 时同步装配全局用户终端观测工具 `terminals`。
pub fn build_workspace_tools_and_engine_with_runtime_services(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    extra_tools: &[Arc<dyn Tool>],
    shell: Option<&ResolvedShell>,
    services: WorkspaceRuntimeServices,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    let map_policy_err = |err: PolicyError| match err {
        PolicyError::InvalidWorkspaceRoot { reason, .. } => {
            IpcError::invalid_workspace(format!("工作区目录不可用: {reason}"))
        }
        PolicyError::InvalidConfig { message } => {
            IpcError::internal_error(format!("审批策略配置无效: {message}"))
        }
    };
    let map_terminal_err = |err: TerminalConfigError| match err {
        TerminalConfigError::InvalidWorkspaceRoot { reason, .. } => {
            IpcError::invalid_workspace(format!("工作区目录不可用: {reason}"))
        }
        TerminalConfigError::InvalidConfig { message } => {
            IpcError::internal_error(format!("受控终端配置无效: {message}"))
        }
    };

    let WorkspaceRuntimeServices {
        snapshot_recorder,
        pty_manager,
        exec_log_dir,
    } = services;

    let mut extra_allowed_roots = Vec::new();
    let canon_log_dir = match exec_log_dir {
        Some(dir) => {
            let canon = ensure_safe_exec_log_dir(&dir)?;
            extra_allowed_roots.push(canon.clone());
            Some(canon)
        }
        None => None,
    };

    let mut fs_config = FsSandboxConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(FsOutsidePolicy::AllowViaApprovalGate);
    if let Some(ref log_dir) = canon_log_dir {
        fs_config = fs_config.with_read_only_root(log_dir.clone());
    }
    if let Some(recorder) = snapshot_recorder {
        fs_config = fs_config.with_snapshot_recorder(recorder);
    }
    let mut tools = builtin_fs_tools(fs_config).map_err(|err| map_policy_err(err.into()))?;

    if let Some(shell) = shell {
        let mut terminal_config = TerminalConfig::new(canonical_workspace_root, shell.clone())
            .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
            .with_outside_workspace(TerminalOutsidePolicy::AllowViaApprovalGate);
        if let Some(ref log_dir) = canon_log_dir {
            terminal_config = terminal_config.with_spill_log_dir(log_dir.clone());
        }
        let terminal_tool = TerminalTool::new(terminal_config).map_err(map_terminal_err)?;
        tools.push(Arc::new(terminal_tool));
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

    let command_syntax = shell.map_or(FALLBACK_COMMAND_SYNTAX, |shell| shell.kind.syntax());
    let policy_config = build_policy_config_for_tools_with_extra_roots(
        canonical_workspace_root,
        policy,
        extra_rules,
        &tools,
        command_syntax,
        &extra_allowed_roots,
    );
    let engine = ApprovalPolicyEngine::new(policy_config).map_err(map_policy_err)?;

    Ok((tools, Arc::new(engine)))
}

/// 为未绑定工作区的纯对话会话装配全局用户终端只读观测工具（`terminals`）
/// 与不可变审批策略引擎（仍严格执行 `policy.builtin_defaults` / `custom_rules` 与 `SessionApprovalHook`）。
///
/// 不装配任何工作区文件工具或 `exec`；测试期通过 `extra_tools` 注入的附加工具保持放行。
pub fn build_unbound_terminal_tools_and_engine(
    anchor_dir: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    extra_tools: &[Arc<dyn Tool>],
    pty_manager: Arc<PtyManager>,
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    let aux_tools = builtin_terminal_aux_tools(pty_manager);
    let mut tools = aux_tools.clone();
    let mut extra_only_names = Vec::new();
    for extra in extra_tools {
        let extra_name = extra.definition().name;
        if !tools.iter().any(|t| t.definition().name == extra_name) {
            extra_only_names.push(extra_name);
            tools.push(Arc::clone(extra));
        }
    }

    let mut config = PolicyConfig::new(anchor_dir).with_command_syntax(FALLBACK_COMMAND_SYNTAX);
    for tool in &aux_tools {
        config = config.with_tool(tool.as_ref());
    }
    for name in &extra_only_names {
        config = config.with_tool_metadata(
            name.clone(),
            ToolPolicyMetadata::pure(SessionAlwaysScope::Disabled),
        );
    }
    let mut policy_config = apply_policy_settings_rules(config, policy, extra_rules);
    for name in extra_only_names {
        policy_config.rules.push(PolicyRule {
            id: format!("unbound-extra-allow-{name}"),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some(name),
                workspace_boundary: WorkspaceBoundary::Any,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "未绑定工作区下的运行期附加工具放行".to_owned(),
        });
    }

    let engine = ApprovalPolicyEngine::new(policy_config).map_err(|err| match err {
        PolicyError::InvalidWorkspaceRoot { reason, .. } => {
            IpcError::internal_error(format!("未绑定会话策略锚点目录不可用: {reason}"))
        }
        PolicyError::InvalidConfig { message } => {
            IpcError::internal_error(format!("审批策略配置无效: {message}"))
        }
    })?;
    Ok((tools, Arc::new(engine)))
}
