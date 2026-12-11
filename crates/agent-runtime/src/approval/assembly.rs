//! 宿主工作区工具与不可变审批策略配置装配器。

use std::fmt;
use std::sync::Arc;

use agent_core::{FileSnapshotRecorder, Tool};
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
    ApprovedOmittedCwdStore, OutsidePolicy as TerminalOutsidePolicy, ResolvedShell, TerminalConfig,
    TerminalConfigError, TerminalTool, builtin_terminal_aux_tools, builtin_terminal_tool_metadata,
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

/// 按工作区装配好的内置工具列表与审批策略引擎。
pub type WorkspaceToolsAndEngine = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

/// 工作区工具装配期注入的可选运行时服务句柄集合。
#[derive(Default, Clone)]
pub struct WorkspaceRuntimeServices {
    pub snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
    pub pty_manager: Option<Arc<PtyManager>>,
    pub approved_omitted_cwds: Option<Arc<ApprovedOmittedCwdStore>>,
}

impl fmt::Debug for WorkspaceRuntimeServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceRuntimeServices")
            .field(
                "snapshot_recorder",
                &self.snapshot_recorder.as_ref().map(|_| ".."),
            )
            .field("pty_manager", &self.pty_manager.is_some())
            .field(
                "approved_omitted_cwds",
                &self.approved_omitted_cwds.is_some(),
            )
            .finish()
    }
}

/// 唯一允许读取冻结 IPC `BuiltinToolDefaultsDto` 并将 9 个内置工具默认开关映射为基线规则的装配函数。
fn append_builtin_tool_default_rules(config: &mut PolicyConfig, defaults: &BuiltinToolDefaultsDto) {
    use tool_fs::{TOOL_FILE_EDIT, TOOL_FILE_LIST, TOOL_FILE_READ, TOOL_FILE_WRITE};
    use tool_terminal::{
        TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC, TOOL_TERMINAL_INTERRUPT, TOOL_TERMINAL_LIST,
        TOOL_TERMINAL_READ, TOOL_TERMINAL_READ_USER,
    };

    let file_tool_defaults = [
        (TOOL_FILE_READ, defaults.file_read, "读取工作区内文件"),
        (TOOL_FILE_LIST, defaults.file_list, "列举工作区内目录"),
        (TOOL_FILE_WRITE, defaults.file_write, "写入工作区内文件"),
        (TOOL_FILE_EDIT, defaults.file_edit, "编辑工作区内文件"),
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
        (
            TOOL_TERMINAL_EXEC,
            defaults.terminal_exec,
            "在工作区内执行受控终端命令",
        ),
        (
            TOOL_TERMINAL_LIST,
            defaults.terminal_list,
            "列举当前会话可见终端元数据",
        ),
        (
            TOOL_TERMINAL_READ,
            defaults.terminal_read,
            "读取当前会话 Agent 托管终端输出",
        ),
        (
            TOOL_TERMINAL_READ_USER,
            defaults.terminal_read_user,
            "读取当前会话关联或全局用户终端输出",
        ),
        (
            TOOL_TERMINAL_INTERRUPT,
            defaults.terminal_interrupt,
            "中断当前会话 Agent 托管终端",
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
    let mut config =
        PolicyConfig::new(canonical_workspace_root).with_command_syntax(command_syntax);
    for tool in tools {
        config = config.with_tool(tool.as_ref());
    }
    apply_policy_settings_rules(config, policy, extra_rules)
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
/// （所有工具均经 `Tool::policy_metadata()` 注册）。`shell` 为 `None`（本轮无可用 shell）时不装配 `terminal_exec`。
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

/// 完整工作区工具装配入口：向文件工具注入可选写前快照采集器，向终端工具族注入可选无头 `Arc<PtyManager>`
/// 与省略 `cwd` 审批凭证表。当 `pty_manager = Some(pty)` 时，`terminal_exec`（若有可用 shell）走真 PTY 模式并同步装配
/// `terminal_list` / `terminal_read` / `terminal_read_user` / `terminal_interrupt` 4 项语义拆分工具。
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
        approved_omitted_cwds,
    } = services;

    let mut fs_config = FsSandboxConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(FsOutsidePolicy::AllowViaApprovalGate);
    if let Some(recorder) = snapshot_recorder {
        fs_config = fs_config.with_snapshot_recorder(recorder);
    }
    let mut tools = builtin_fs_tools(fs_config).map_err(|err| map_policy_err(err.into()))?;

    if let Some(shell) = shell {
        let terminal_config = TerminalConfig::new(canonical_workspace_root, shell.clone())
            .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
            .with_outside_workspace(TerminalOutsidePolicy::AllowViaApprovalGate);
        let mut terminal_tool = match &pty_manager {
            Some(pty) => TerminalTool::with_pty_manager(terminal_config, Arc::clone(pty)),
            None => TerminalTool::new(terminal_config),
        }
        .map_err(map_terminal_err)?;
        if let Some(store) = approved_omitted_cwds {
            terminal_tool = terminal_tool.with_approved_omitted_cwds(store);
        }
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
    let policy_config = build_policy_config_for_tools(
        canonical_workspace_root,
        policy,
        extra_rules,
        &tools,
        command_syntax,
    );
    let engine = ApprovalPolicyEngine::new(policy_config).map_err(map_policy_err)?;

    Ok((tools, Arc::new(engine)))
}
