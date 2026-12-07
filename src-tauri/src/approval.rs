//! 宿主审批策略装配、运行期内存“始终允许”存储与元数据驱动复检钩子（见 ADR-0012 第 4 节、ADR-0020 第 3 节）。
//!
//! 不变量：
//! 1. 基线 `ApprovalPolicyEngine` 在每次运行内不可变，绝不将 `<前缀> *` 写入 `PolicyConfig.rules`；
//! 2. `SessionApprovalStore` 仅存内存并按 `(session_id, canonical_workspace_root)` 严格隔离；
//! 3. `SessionApprovalHook::before_tool` 与 `validate_always_upgrade` 共用同一份前置安全资格校验，
//!    全部由 `ToolPolicyMetadata` 与 `SessionAlwaysScope` 驱动，禁止在运行期按内置工具名硬编码分支；
//! 4. 未显式声明策略元数据（`declared == false`）的工具 fail-closed 禁止升级为会话“始终允许”；
//! 5. 命令工具安全前缀白名单在每次调用期均复用 `command-guard` 重新执行跨平台词法复检，其余命令仅作精确字面匹配。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CoreError, Hook, RiskLevel, SessionAlwaysScope, Tool, ToolCallContext,
    ToolHookDecision, ToolPolicyMetadata,
};
use approval_policy::{
    ApprovalPolicyEngine, CommandAnalysis, PathCheckOutcome, PolicyConfig, PolicyEffect,
    PolicyError, PolicyEvaluation, PolicyRule, RuleMatcher, WorkspaceBoundary,
};
pub use command_guard::{
    SafeCommandPrefix, classify_safe_command_prefix, classify_safe_command_prefix_for,
    has_unquoted_redirection_or_wildcard, has_unquoted_redirection_or_wildcard_for,
};
use tool_fs::{
    FsSandboxConfig, OutsidePolicy as FsOutsidePolicy, builtin_fs_tool_metadata, builtin_fs_tools,
};
use tool_terminal::{
    OutsidePolicy as TerminalOutsidePolicy, TerminalConfig, TerminalConfigError, TerminalTool,
    terminal_tool_metadata,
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

/// 唯一允许读取冻结 IPC `BuiltinToolDefaultsDto` 并将 5 个内置工具默认开关映射为基线规则的装配函数。
fn append_builtin_tool_default_rules(config: &mut PolicyConfig, defaults: &BuiltinToolDefaultsDto) {
    use tool_fs::{TOOL_FILE_EDIT, TOOL_FILE_LIST, TOOL_FILE_READ, TOOL_FILE_WRITE};
    use tool_terminal::TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC;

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

    match defaults.terminal_exec {
        BuiltinToolPolicyActionDto::Allow => {
            // 省略 cwd 时 observed_boundary 为 None，需使用 Any；显式越界 cwd 已由 summarize_path_checks 升格 Ask(High)。
            config.rules.push(PolicyRule {
                id: format!("default-allow-{TOOL_TERMINAL_EXEC}"),
                effect: PolicyEffect::Allow,
                matcher: RuleMatcher {
                    tool_name: Some(TOOL_TERMINAL_EXEC.to_owned()),
                    workspace_boundary: WorkspaceBoundary::Any,
                    path_pattern: None,
                    command_pattern: None,
                },
                reason: "默认允许在工作区内执行受控终端命令".to_owned(),
            });
        }
        BuiltinToolPolicyActionDto::Ask => {}
        BuiltinToolPolicyActionDto::Deny => {
            config.rules.push(PolicyRule {
                id: format!("default-deny-{TOOL_TERMINAL_EXEC}"),
                effect: PolicyEffect::Deny,
                matcher: RuleMatcher {
                    tool_name: Some(TOOL_TERMINAL_EXEC.to_owned()),
                    workspace_boundary: WorkspaceBoundary::Any,
                    path_pattern: None,
                    command_pattern: None,
                },
                reason: "策略禁止调用受控终端工具".to_owned(),
            });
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
    let (term_name, term_meta) = terminal_tool_metadata();
    config = config.with_tool_metadata(term_name, term_meta);
    apply_policy_settings_rules(config, policy, extra_rules)
}

/// 基于已装配的工具实例列表构造不可变 `PolicyConfig`，直接从每个工具的 `Tool::policy_metadata()` 注册策略规格。
#[must_use]
pub fn build_policy_config_for_tools(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    tools: &[Arc<dyn Tool>],
) -> PolicyConfig {
    let mut config = PolicyConfig::new(canonical_workspace_root);
    for tool in tools {
        config = config.with_tool(tool.as_ref());
    }
    apply_policy_settings_rules(config, policy, extra_rules)
}

/// 按工作区装配好的内置工具列表与审批策略引擎。
pub type WorkspaceToolsAndEngine = (Vec<Arc<dyn Tool>>, Arc<ApprovalPolicyEngine>);

/// 按规范化工作区根目录与默认安全策略装配内置工具与策略引擎。
pub fn build_workspace_tools_and_engine(
    canonical_workspace_root: &str,
    extra_rules: &[PolicyRule],
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_policy(
        canonical_workspace_root,
        &PersistentPolicyConfig::default(),
        extra_rules,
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
) -> Result<WorkspaceToolsAndEngine, IpcError> {
    build_workspace_tools_and_engine_with_policy_and_tools(
        canonical_workspace_root,
        policy,
        extra_rules,
        &[],
    )
}

/// 按规范化工作区根目录、持久化安全策略快照与附加工具装配完整工具列表与策略引擎（所有工具均经 `Tool::policy_metadata()` 注册）。
pub fn build_workspace_tools_and_engine_with_policy_and_tools(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
    extra_tools: &[Arc<dyn Tool>],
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

    let fs_config = FsSandboxConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(FsOutsidePolicy::AllowViaApprovalGate);
    let mut tools = builtin_fs_tools(fs_config).map_err(|err| map_policy_err(err.into()))?;

    let terminal_config = TerminalConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(TerminalOutsidePolicy::AllowViaApprovalGate);
    let terminal_tool = TerminalTool::new(terminal_config).map_err(map_terminal_err)?;
    tools.push(Arc::new(terminal_tool));

    for extra in extra_tools {
        let extra_name = extra.definition().name;
        if !tools.iter().any(|t| t.definition().name == extra_name) {
            tools.push(Arc::clone(extra));
        }
    }

    let policy_config =
        build_policy_config_for_tools(canonical_workspace_root, policy, extra_rules, &tools);
    let engine = ApprovalPolicyEngine::new(policy_config).map_err(map_policy_err)?;

    Ok((tools, Arc::new(engine)))
}

/// 核验本次评估是否命中了基线 `PolicyConfig.rules` 中的任意显式 `Ask` 或 `Deny` 规则。
#[must_use]
pub fn has_explicit_ask_or_deny_rule(
    base_engine: &ApprovalPolicyEngine,
    eval: &PolicyEvaluation,
) -> bool {
    eval.matched_rule_ids.iter().any(|rule_id| {
        base_engine.config().rules.iter().any(|rule| {
            rule.id == *rule_id
                && matches!(rule.effect, PolicyEffect::Ask { .. } | PolicyEffect::Deny)
        })
    })
}

/// 判断一次工具调用是否满足参与运行期内存“始终允许”升级/命中的全部前置安全条件（完全由 `ToolPolicyMetadata` 驱动）。
#[must_use]
pub fn is_eligible_for_session_always(
    base_engine: &ApprovalPolicyEngine,
    call: &ToolCallContext,
    eval: &PolicyEvaluation,
) -> bool {
    if !matches!(
        eval.decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::Low | RiskLevel::Medium,
            ..
        }
    ) {
        return false;
    }
    if has_explicit_ask_or_deny_rule(base_engine, eval) {
        return false;
    }
    if !eval
        .path_checks
        .iter()
        .all(|check| matches!(check.outcome, PathCheckOutcome::InsideWorkspace { .. }))
    {
        return false;
    }

    let metadata = base_engine.tool_metadata(&call.tool_name);
    if !metadata.declared {
        return false;
    }

    match metadata.session_always {
        SessionAlwaysScope::Disabled => false,
        SessionAlwaysScope::WorkspacePath => {
            metadata.command_args.is_empty()
                && eval.command_analysis.is_none()
                && !eval.path_checks.is_empty()
        }
        SessionAlwaysScope::CommandPrefix => {
            if metadata.command_args.is_empty() {
                return false;
            }
            let Some(analysis) = &eval.command_analysis else {
                return false;
            };
            !analysis.has_high_risk()
                && !analysis.has_parse_issues()
                && !analysis.simple_commands.is_empty()
        }
        SessionAlwaysScope::ToolName => {
            metadata.command_args.is_empty() && eval.command_analysis.is_none()
        }
    }
}

/// 经 `validate_always_upgrade` 校验后允许写入内存存储的授权条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAlwaysGrant {
    /// 工作区内路径受控工具按工具名授权（`SessionAlwaysScope::WorkspacePath`）。
    WorkspacePathTool(String),
    /// 纯工具/无路径无命令工具按工具名授权（`SessionAlwaysScope::ToolName`）。
    ToolName(String),
    /// 命令受控工具按 `(tool_name, 安全前缀)` 或 `(tool_name, 精确命令字面量)` 授权（`SessionAlwaysScope::CommandPrefix`）。
    CommandTool {
        tool_name: String,
        prefixes: Vec<SafeCommandPrefix>,
        exact_commands: Vec<String>,
    },
}

/// Rust 硬防线：在 `resolve_approval` 处理 `decision == "always"` 时对照基线策略与工具元数据重评，
/// 拒绝任何未声明工具、高风险、基线 `Deny`、显式 `Ask`、越界路径或命令解析异常调用。
pub fn validate_always_upgrade(
    base_engine: &ApprovalPolicyEngine,
    call: &ToolCallContext,
    eval: &PolicyEvaluation,
) -> Result<SessionAlwaysGrant, IpcError> {
    if matches!(eval.decision, ToolHookDecision::Deny { .. }) {
        return Err(IpcError::invalid_input(
            "基线策略禁止的操作不能设为始终允许",
        ));
    }
    if matches!(
        eval.decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::High,
            ..
        }
    ) {
        return Err(IpcError::invalid_input("高风险操作禁止设为始终允许"));
    }
    if has_explicit_ask_or_deny_rule(base_engine, eval) {
        return Err(IpcError::invalid_input(
            "命中显式人工确认策略规则的操作禁止设为始终允许",
        ));
    }
    if !eval
        .path_checks
        .iter()
        .all(|check| matches!(check.outcome, PathCheckOutcome::InsideWorkspace { .. }))
    {
        return Err(IpcError::invalid_input(
            "包含越界或违规路径的操作禁止设为始终允许",
        ));
    }
    if !is_eligible_for_session_always(base_engine, call, eval) {
        return Err(IpcError::invalid_input(
            "当前工具调用不满足运行期始终允许的安全条件",
        ));
    }

    let metadata = base_engine.tool_metadata(&call.tool_name);
    match metadata.session_always {
        SessionAlwaysScope::CommandPrefix => {
            let Some(analysis) = &eval.command_analysis else {
                return Err(IpcError::invalid_input("命令工具缺少可授权的命令解析结果"));
            };
            validate_command_always_grant_for(&call.tool_name, analysis, cfg!(windows))
        }
        SessionAlwaysScope::WorkspacePath => Ok(SessionAlwaysGrant::WorkspacePathTool(
            call.tool_name.clone(),
        )),
        SessionAlwaysScope::ToolName => Ok(SessionAlwaysGrant::ToolName(call.tool_name.clone())),
        SessionAlwaysScope::Disabled => {
            Err(IpcError::invalid_input("当前工具未启用运行期始终允许授权"))
        }
    }
}

fn validate_command_always_grant_for(
    tool_name: &str,
    analysis: &CommandAnalysis,
    is_windows: bool,
) -> Result<SessionAlwaysGrant, IpcError> {
    let trimmed_raw = analysis.raw_command.trim();
    if trimmed_raw.is_empty() || analysis.simple_commands.is_empty() {
        return Err(IpcError::invalid_input("命令不包含可授权的有效子命令"));
    }
    // 只有整条原始命令本身通过平台词法检查（无外层命令组重定向、无通配符、无引号/转义分歧）
    // 且所有拆分出的简单命令均命中受控安全前缀白名单时，才授予安全前缀；
    // 其余情形一律按整条原始命令精确字面授权，严禁剥离外层命令组后把内部子命令提升为前缀或独立精确规则。
    if !has_unquoted_redirection_or_wildcard_for(&analysis.raw_command, is_windows) {
        let mut prefixes = Vec::new();
        let mut all_safe = true;
        for cmd in &analysis.simple_commands {
            if let Some(prefix) = classify_safe_command_prefix_for(cmd, is_windows) {
                if !prefixes.contains(&prefix) {
                    prefixes.push(prefix);
                }
            } else {
                all_safe = false;
                break;
            }
        }
        if all_safe && !prefixes.is_empty() {
            return Ok(SessionAlwaysGrant::CommandTool {
                tool_name: tool_name.to_owned(),
                prefixes,
                exact_commands: Vec::new(),
            });
        }
    }

    Ok(SessionAlwaysGrant::CommandTool {
        tool_name: tool_name.to_owned(),
        prefixes: Vec::new(),
        exact_commands: vec![trimmed_raw.to_owned()],
    })
}

#[derive(Debug, Default, Clone)]
struct WorkspaceApprovals {
    allowed_workspace_path_tools: HashSet<String>,
    allowed_named_tools: HashSet<String>,
    allowed_command_prefixes: HashSet<(String, SafeCommandPrefix)>,
    exact_commands: HashSet<(String, String)>,
}

impl WorkspaceApprovals {
    fn is_empty(&self) -> bool {
        self.allowed_workspace_path_tools.is_empty()
            && self.allowed_named_tools.is_empty()
            && self.allowed_command_prefixes.is_empty()
            && self.exact_commands.is_empty()
    }
}

/// 写入 `SessionApprovalStore` 时返回的回滚句柄，仅撤回本次新增条目（不误删先前已存在的条目）。
#[derive(Debug)]
pub struct AlwaysGrantRollback {
    session_id: String,
    canonical_workspace_root: String,
    inserted_workspace_path_tool: Option<String>,
    inserted_named_tool: Option<String>,
    inserted_prefixes: Vec<(String, SafeCommandPrefix)>,
    inserted_exact_commands: Vec<(String, String)>,
}

/// 进程内按 `(session_id, canonical_workspace_root)` 隔离的“始终允许”内存存储。
#[derive(Debug, Default)]
pub struct SessionApprovalStore {
    entries: Mutex<HashMap<(String, String), WorkspaceApprovals>>,
}

impl SessionApprovalStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入一条“始终允许”授权并返回精确回滚句柄。
    #[must_use]
    pub fn insert_grant(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        grant: SessionAlwaysGrant,
    ) -> AlwaysGrantRollback {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard
            .entry((session_id.to_owned(), canonical_workspace_root.to_owned()))
            .or_default();

        let mut inserted_workspace_path_tool = None;
        let mut inserted_named_tool = None;
        let mut inserted_prefixes = Vec::new();
        let mut inserted_exact_commands = Vec::new();

        match grant {
            SessionAlwaysGrant::WorkspacePathTool(name) => {
                if entry.allowed_workspace_path_tools.insert(name.clone()) {
                    inserted_workspace_path_tool = Some(name);
                }
            }
            SessionAlwaysGrant::ToolName(name) => {
                if entry.allowed_named_tools.insert(name.clone()) {
                    inserted_named_tool = Some(name);
                }
            }
            SessionAlwaysGrant::CommandTool {
                tool_name,
                prefixes,
                exact_commands,
            } => {
                for prefix in prefixes {
                    let key = (tool_name.clone(), prefix);
                    if entry.allowed_command_prefixes.insert(key.clone()) {
                        inserted_prefixes.push(key);
                    }
                }
                for cmd in exact_commands {
                    let key = (tool_name.clone(), cmd);
                    if entry.exact_commands.insert(key.clone()) {
                        inserted_exact_commands.push(key);
                    }
                }
            }
        }

        AlwaysGrantRollback {
            session_id: session_id.to_owned(),
            canonical_workspace_root: canonical_workspace_root.to_owned(),
            inserted_workspace_path_tool,
            inserted_named_tool,
            inserted_prefixes,
            inserted_exact_commands,
        }
    }

    /// 回滚一次未成功唤醒挂起槽位的授权写入，防止失败/竞态路径规则泄漏。
    pub fn rollback(&self, token: AlwaysGrantRollback) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (token.session_id, token.canonical_workspace_root);
        let should_remove = if let Some(entry) = guard.get_mut(&key) {
            if let Some(tool) = token.inserted_workspace_path_tool {
                entry.allowed_workspace_path_tools.remove(&tool);
            }
            if let Some(tool) = token.inserted_named_tool {
                entry.allowed_named_tools.remove(&tool);
            }
            for prefix in token.inserted_prefixes {
                entry.allowed_command_prefixes.remove(&prefix);
            }
            for cmd in token.inserted_exact_commands {
                entry.exact_commands.remove(&cmd);
            }
            entry.is_empty()
        } else {
            false
        };
        if should_remove {
            guard.remove(&key);
        }
    }

    /// 清除指定会话在全部工作区下的内存“始终允许”规则（切换/清空工作区或删除会话时调用）。
    pub fn clear_session(&self, session_id: &str) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|(sid, _), _| sid != session_id);
    }

    /// 清除全部会话的内存“始终允许”缓存（持久化安全策略保存后立即调用，防止旧豁免残留）。
    pub fn clear_all(&self) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clear();
    }

    /// 查询指定 `(session_id, canonical_workspace_root)` 下是否存在任意内存规则（供测试断言）。
    #[must_use]
    pub fn has_any_for_session(&self, session_id: &str) -> bool {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.keys().any(|(sid, _)| sid == session_id)
    }

    /// 对通过前置安全资格校验的调用执行内存规则匹配（按当前宿主平台词法复检）；
    /// 命令工具同时复检整条 `analysis.raw_command` 与全部 `simple_commands`。
    #[must_use]
    pub fn matches(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        metadata: &ToolPolicyMetadata,
        call: &ToolCallContext,
        eval: &PolicyEvaluation,
    ) -> bool {
        self.matches_for_platform(
            session_id,
            canonical_workspace_root,
            metadata,
            call,
            eval,
            cfg!(windows),
        )
    }

    /// 按显式目标平台标志与 `ToolPolicyMetadata` 执行内存规则匹配（便于跨平台 CI 直接覆盖 Windows `cmd.exe` 与 POSIX 词法分支）。
    #[must_use]
    pub fn matches_for_platform(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        metadata: &ToolPolicyMetadata,
        call: &ToolCallContext,
        eval: &PolicyEvaluation,
        is_windows: bool,
    ) -> bool {
        if !metadata.declared {
            return false;
        }
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = guard.get(&(session_id.to_owned(), canonical_workspace_root.to_owned()))
        else {
            return false;
        };

        let all_paths_inside = eval
            .path_checks
            .iter()
            .all(|check| matches!(check.outcome, PathCheckOutcome::InsideWorkspace { .. }));
        if !all_paths_inside {
            return false;
        }

        match metadata.session_always {
            SessionAlwaysScope::Disabled => false,
            SessionAlwaysScope::CommandPrefix => {
                if metadata.command_args.is_empty() {
                    return false;
                }
                let Some(analysis) = &eval.command_analysis else {
                    return false;
                };
                if analysis.has_high_risk() || analysis.has_parse_issues() {
                    return false;
                }
                let trimmed_raw = analysis.raw_command.trim();
                if trimmed_raw.is_empty() || analysis.simple_commands.is_empty() {
                    return false;
                }
                // 1. 精确字面匹配仅比对整条原始命令且绑定具体工具名，防止外层命令组重定向与跨工具泄漏。
                if entry
                    .exact_commands
                    .contains(&(call.tool_name.clone(), trimmed_raw.to_owned()))
                {
                    return true;
                }
                // 2. 安全前缀匹配必须先确保整条原始命令本身通过平台词法复检（拦截外层命令组重定向与 Windows/POSIX 引号分歧），
                //    再确认每一条 simple_command 均属于该工具已授权的安全前缀。
                if has_unquoted_redirection_or_wildcard_for(&analysis.raw_command, is_windows) {
                    return false;
                }
                analysis.simple_commands.iter().all(|cmd| {
                    classify_safe_command_prefix_for(cmd, is_windows).is_some_and(|prefix| {
                        entry
                            .allowed_command_prefixes
                            .contains(&(call.tool_name.clone(), prefix))
                    })
                })
            }
            SessionAlwaysScope::WorkspacePath => {
                metadata.command_args.is_empty()
                    && eval.command_analysis.is_none()
                    && !eval.path_checks.is_empty()
                    && entry.allowed_workspace_path_tools.contains(&call.tool_name)
            }
            SessionAlwaysScope::ToolName => {
                metadata.command_args.is_empty()
                    && eval.command_analysis.is_none()
                    && entry.allowed_named_tools.contains(&call.tool_name)
            }
        }
    }
}

/// 挂接至 `AgentRuntime::with_hooks` 的会话审批钩子：不可变基线引擎 + 元数据驱动的内存“始终允许”复检。
#[derive(Debug, Clone)]
pub struct SessionApprovalHook {
    session_id: String,
    canonical_workspace_root: String,
    base_engine: Arc<ApprovalPolicyEngine>,
    store: Arc<SessionApprovalStore>,
}

impl SessionApprovalHook {
    #[must_use]
    pub fn new(
        session_id: String,
        canonical_workspace_root: String,
        base_engine: Arc<ApprovalPolicyEngine>,
        store: Arc<SessionApprovalStore>,
    ) -> Self {
        Self {
            session_id,
            canonical_workspace_root,
            base_engine,
            store,
        }
    }

    /// 同步评估单次工具调用（与 `Hook::before_tool` 完全一致）。
    #[must_use]
    pub fn evaluate_decision(&self, call: &ToolCallContext) -> ToolHookDecision {
        let eval = self.base_engine.evaluate(call);
        match &eval.decision {
            ToolHookDecision::Allow
            | ToolHookDecision::Deny { .. }
            | ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::High,
                ..
            } => eval.decision,
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::Low | RiskLevel::Medium,
                ..
            } => {
                let metadata = self.base_engine.tool_metadata(&call.tool_name);
                if is_eligible_for_session_always(&self.base_engine, call, &eval)
                    && self.store.matches(
                        &self.session_id,
                        &self.canonical_workspace_root,
                        &metadata,
                        call,
                        &eval,
                    )
                {
                    ToolHookDecision::Allow
                } else {
                    eval.decision
                }
            }
        }
    }
}

impl Hook for SessionApprovalHook {
    fn before_tool<'a>(
        &'a self,
        call: &'a ToolCallContext,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        let decision = self.evaluate_decision(call);
        Box::pin(std::future::ready(Ok(decision)))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use agent_core::{
        BoxFuture, CancelToken, CommandArgSpec, CoreError, PathArgAccess, PathArgSpec, RiskLevel,
        SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition, ToolHookDecision, ToolOutput,
        ToolPolicyMetadata, ToolProgress, ToolResultContent,
    };
    use approval_policy::{
        ApprovalPolicyEngine, CommandAnalyzer, PolicyConfig, PolicyEffect, PolicyRule, RuleMatcher,
        WorkspaceBoundary,
    };
    use serde_json::{Value, json};
    use tool_fs::{TOOL_FILE_EDIT, TOOL_FILE_LIST, TOOL_FILE_READ, TOOL_FILE_WRITE};
    use tool_terminal::TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC;

    use crate::dto::{BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto};
    use crate::policy_config::PersistentPolicyConfig;

    use super::{
        SafeCommandPrefix, SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore,
        build_default_policy_config, build_policy_config_for_tools,
        build_policy_config_from_settings, build_workspace_tools_and_engine_with_policy_and_tools,
        classify_safe_command_prefix, has_unquoted_redirection_or_wildcard,
        is_eligible_for_session_always, validate_always_upgrade,
    };

    fn temp_workspace(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-approval-unit-{tag}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("创建临时工作区失败");
        dir
    }

    fn make_call(session_id: &str, tool_name: &str, arguments: Value) -> ToolCallContext {
        ToolCallContext {
            session_id: session_id.to_owned(),
            step_index: 0,
            tool_use_id: "call_1".to_owned(),
            tool_name: tool_name.to_owned(),
            arguments,
        }
    }

    fn classify_single(cmd_str: &str) -> Option<SafeCommandPrefix> {
        let analyzer = CommandAnalyzer::new(true);
        let analysis = analyzer.analyze(cmd_str);
        assert_eq!(
            analysis.simple_commands.len(),
            1,
            "单命令用例应拆出 1 条简单命令：{cmd_str}"
        );
        classify_safe_command_prefix(&analysis.simple_commands[0])
    }

    #[test]
    fn safe_prefix_classifier_blocks_redirections_wildcards_forbidden_flags_and_non_whitelist() {
        // 允许的安全前缀
        assert_eq!(
            classify_single("git status"),
            Some(SafeCommandPrefix::GitStatus)
        );
        assert_eq!(
            classify_single("git status --short"),
            Some(SafeCommandPrefix::GitStatus)
        );
        assert_eq!(
            classify_single("git diff src/lib.rs"),
            Some(SafeCommandPrefix::GitDiff)
        );
        assert_eq!(
            classify_single("git log -n 5 --oneline"),
            Some(SafeCommandPrefix::GitLog)
        );
        assert_eq!(
            classify_single("cargo check --workspace"),
            Some(SafeCommandPrefix::CargoCheck)
        );
        assert_eq!(
            classify_single("cargo test -p agent-core"),
            Some(SafeCommandPrefix::CargoTest)
        );
        assert_eq!(
            classify_single("cargo clippy --workspace --all-targets -- -D warnings"),
            Some(SafeCommandPrefix::CargoClippy)
        );
        assert_eq!(
            classify_single("cargo fmt --check"),
            Some(SafeCommandPrefix::CargoFmtCheck)
        );
        assert_eq!(
            classify_single("cargo fmt --all -- --check"),
            Some(SafeCommandPrefix::CargoFmtCheck)
        );
        assert_eq!(
            classify_single("bun test src/test/design-tokens.test.ts"),
            Some(SafeCommandPrefix::BunTest)
        );
        assert_eq!(
            classify_single("bun run lint"),
            Some(SafeCommandPrefix::BunRunLint)
        );
        assert_eq!(
            classify_single("bun run typecheck"),
            Some(SafeCommandPrefix::BunRunTypecheck)
        );

        // 必须拦截的重定向、通配符、危险参数、包装器与白名单外命令
        for rejected in [
            "git status > .env",
            "git status >> .env",
            "git status 2>.env",
            "git status 1>.env",
            "git status <.env",
            "git status &>.env",
            "git status >&2",
            r"git status \> .env",
            "git diff /*",
            "git diff src/*.rs",
            "git diff src/lib.?s",
            "git diff --no-index /etc/passwd /dev/null",
            "git diff --ext-diff",
            "git diff --output=.env",
            "git diff --output .env",
            "git log --output=.env",
            "git log --output .env",
            "git -c core.pager=evil status",
            "git -C /etc status",
            "GIT_EXTERNAL_DIFF=evil git diff",
            "env git status",
            "cargo test --manifest-path=../evil/Cargo.toml",
            "cargo test --manifest-path ../evil/Cargo.toml",
            "cargo check --config build.rustc-wrapper=evil",
            "cargo clippy --config=net.offline=false",
            "cargo fmt",
            "cargo fmt --all",
            "cargo fmt --check --manifest-path=../other/Cargo.toml",
            "cargo fmt --check --emit=files",
            "bun run build",
            "bun run dev",
            "bun test --preload evil.js",
            "bun test --cwd /etc",
            "cat README.md",
            "ls -la",
            "rg secret",
            "git branch",
            "rm foo.txt",
        ] {
            assert_eq!(
                classify_single(rejected),
                None,
                "命令 `{rejected}` 绝不得展开为安全前缀白名单"
            );
        }

        assert!(has_unquoted_redirection_or_wildcard("git status > .env"));
        assert!(has_unquoted_redirection_or_wildcard("git diff /*"));
        assert!(!has_unquoted_redirection_or_wildcard(
            "git log --grep=\"hello world\""
        ));
    }

    #[test]
    fn explicit_ask_rule_cannot_be_upgraded_or_overridden_by_session_always() {
        let ws = temp_workspace("explicit-ask");
        let ws_str = ws.to_str().expect("UTF-8");
        let explicit_ask = PolicyRule {
            id: "explicit-ask-git-status".to_owned(),
            effect: PolicyEffect::ask(RiskLevel::Medium),
            matcher: RuleMatcher {
                tool_name: Some(TOOL_TERMINAL_EXEC.to_owned()),
                workspace_boundary: WorkspaceBoundary::Any,
                path_pattern: None,
                command_pattern: Some("git status*".to_owned()),
            },
            reason: "组织策略要求每次人工确认 git status".to_owned(),
        };
        let engine = Arc::new(
            ApprovalPolicyEngine::new(build_default_policy_config(ws_str, &[explicit_ask]))
                .expect("初始化策略引擎失败"),
        );
        let store = Arc::new(SessionApprovalStore::new());
        // 即便内存已存在安全前缀规则，显式 Ask 仍不得被覆盖为 Allow。
        let _rb = store.insert_grant(
            "s1",
            ws_str,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: vec!["git status".to_owned()],
            },
        );
        let hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
        );
        let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": "git status" }));
        assert!(matches!(
            hook.evaluate_decision(&call),
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::Medium,
                ..
            }
        ));
        let eval = engine.evaluate(&call);
        assert!(
            validate_always_upgrade(&engine, &call, &eval).is_err(),
            "命中显式 Ask 的调用必须拒绝升级为 always"
        );

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn rollback_removes_only_newly_inserted_entries_and_preserves_existing() {
        let store = SessionApprovalStore::new();
        let ws = "/tmp/ws-rb";
        let _first = store.insert_grant(
            "s1",
            ws,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: vec![],
            },
        );
        let second = store.insert_grant(
            "s1",
            ws,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                prefixes: vec![SafeCommandPrefix::GitStatus, SafeCommandPrefix::CargoTest],
                exact_commands: vec!["cat README.md".to_owned()],
            },
        );
        store.rollback(second);

        let guard = store.entries.lock().expect("lock");
        let entry = guard
            .get(&("s1".to_owned(), ws.to_owned()))
            .expect("既有条目必须保留");
        assert!(
            entry
                .allowed_command_prefixes
                .contains(&(TOOL_TERMINAL_EXEC.to_owned(), SafeCommandPrefix::GitStatus))
        );
        assert!(
            !entry
                .allowed_command_prefixes
                .contains(&(TOOL_TERMINAL_EXEC.to_owned(), SafeCommandPrefix::CargoTest))
        );
        assert!(
            !entry
                .exact_commands
                .contains(&(TOOL_TERMINAL_EXEC.to_owned(), "cat README.md".to_owned()))
        );
    }

    #[test]
    fn outer_command_group_and_windows_cmd_quoting_differentials_cannot_bypass_session_always() {
        let ws = temp_workspace("bypass-guards");
        let ws_str = ws.to_str().expect("UTF-8");
        let ask_terminal_policy = PersistentPolicyConfig {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            ..PersistentPolicyConfig::default()
        };
        let engine = Arc::new(
            ApprovalPolicyEngine::new(build_policy_config_from_settings(
                ws_str,
                &ask_terminal_policy,
                &[],
            ))
            .expect("初始化策略引擎失败"),
        );
        let term_meta = engine.tool_metadata(TOOL_TERMINAL_EXEC);
        let store = Arc::new(SessionApprovalStore::new());
        let _rb = store.insert_grant(
            "s1",
            ws_str,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                prefixes: vec![SafeCommandPrefix::GitStatus, SafeCommandPrefix::GitDiff],
                exact_commands: vec!["cat README.md".to_owned()],
            },
        );

        // 1. 外层命令组剥离 + 尾部重定向：双平台一律拦截（不得命中安全前缀或精确规则）。
        for group_bypass in [
            "(git status) > .env",
            "{ git status; } > .env",
            "{ git diff; } > .env",
            "(cat README.md) > .env",
            "(git status)",
            "git status | (cat README.md) > .env",
            r#"git status \" > .env \""#,
            r"git status \' > .env \'",
        ] {
            let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": group_bypass }));
            let eval = engine.evaluate(&call);
            assert!(
                !store.matches_for_platform("s1", ws_str, &term_meta, &call, &eval, true),
                "Windows 必须拦截外层命令组/转义绕过 `{group_bypass}`"
            );
            assert!(
                !store.matches_for_platform("s1", ws_str, &term_meta, &call, &eval, false),
                "POSIX 必须拦截外层命令组/转义绕过 `{group_bypass}`"
            );
            // 即使人为对 `(git status) > .env` 调用 always 升级，也绝不得拆出 GitStatus 前缀。
            if let Ok(SessionAlwaysGrant::CommandTool {
                prefixes,
                exact_commands,
                ..
            }) = validate_always_upgrade(&engine, &call, &eval)
            {
                assert!(
                    prefixes.is_empty(),
                    "`{group_bypass}` 绝不得提升出任何安全前缀：{prefixes:?}"
                );
                assert_eq!(exact_commands, vec![group_bypass.trim().to_owned()]);
            }
        }

        // 2. Windows cmd.exe 引号与转义分歧：is_windows=true 下全部拦截（Linux/macOS CI 同样执行）。
        for win_bypass in [
            "git status 'x & whoami'",
            "git status 'x | whoami'",
            "git status 'x > .env'",
            r#"git status "a\" > .env ""#,
            r#"git status "a\" & whoami ""#,
            r#"git status "a\\\" > .env ""#,
            r"git status \& whoami",
            r"git status \| whoami",
            "git status ^& whoami",
            "git status ^> .env",
        ] {
            let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": win_bypass }));
            let eval = engine.evaluate(&call);
            assert!(
                !store.matches_for_platform("s1", ws_str, &term_meta, &call, &eval, true),
                "Windows cmd.exe 模式必须拦截引号/转义绕过 `{win_bypass}`"
            );
        }

        // 3. 合法无害命令在双平台仍正常命中。
        for safe_cmd in [
            "git status --short",
            "git status \"src/hello world.txt\"",
            "git status && git diff src/lib.rs",
            "cat README.md",
        ] {
            let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": safe_cmd }));
            let eval = engine.evaluate(&call);
            assert!(
                store.matches_for_platform("s1", ws_str, &term_meta, &call, &eval, true),
                "Windows 合法命令 `{safe_cmd}` 应命中始终允许"
            );
            assert!(
                store.matches_for_platform("s1", ws_str, &term_meta, &call, &eval, false),
                "POSIX 合法命令 `{safe_cmd}` 应命中始终允许"
            );
        }

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn default_policy_config_registers_builtin_metadata_and_keeps_default_command_inspection_on() {
        let ws = temp_workspace("builtin-meta");
        let ws_str = ws.to_str().expect("UTF-8 路径");
        let cfg = build_default_policy_config(ws_str, &[]);
        assert!(
            cfg.inspect_default_command_keys,
            "移除 inspect_default_command_keys = false 补丁后默认必须保持 true 以保护未声明外部工具"
        );
        assert!(cfg.inspect_default_path_keys);
        for name in [
            TOOL_FILE_READ,
            TOOL_FILE_WRITE,
            TOOL_FILE_EDIT,
            TOOL_FILE_LIST,
        ] {
            let meta = cfg.tool_metadata.get(name).expect("缺少内置文件工具元数据");
            assert!(meta.declared);
            assert_eq!(meta.path_args.len(), 1);
            assert_eq!(meta.path_args[0].key, "path");
            assert!(meta.path_args[0].required);
            assert!(meta.command_args.is_empty());
            assert_eq!(meta.session_always, SessionAlwaysScope::WorkspacePath);
        }
        let term_meta = cfg
            .tool_metadata
            .get(TOOL_TERMINAL_EXEC)
            .expect("缺少内置终端工具元数据");
        assert!(term_meta.declared);
        assert_eq!(term_meta.session_always, SessionAlwaysScope::CommandPrefix);

        let engine = ApprovalPolicyEngine::new(cfg).expect("策略引擎初始化失败");
        for (tool, args) in [
            (TOOL_FILE_READ, json!({ "path": "README.md" })),
            (TOOL_FILE_LIST, json!({ "path": "." })),
            (
                TOOL_FILE_WRITE,
                json!({ "path": "out.txt", "content": "ok" }),
            ),
            (
                TOOL_FILE_EDIT,
                json!({ "path": "out.txt", "old_string": "a", "new_string": "b" }),
            ),
            (TOOL_TERMINAL_EXEC, json!({ "command": "git status" })),
        ] {
            assert_eq!(
                engine.evaluate(&make_call("s1", tool, args)).decision,
                ToolHookDecision::Allow,
                "默认策略下工作区内内置工具 `{tool}` 应默认允许"
            );
        }
        assert!(matches!(
            engine
                .evaluate(&make_call(
                    "s1",
                    TOOL_TERMINAL_EXEC,
                    json!({ "command": "rm -rf /" })
                ))
                .decision,
            ToolHookDecision::Deny { .. }
        ));
        let eval = engine.evaluate(&make_call("s1", TOOL_FILE_LIST, json!({})));
        assert!(
            matches!(eval.decision, ToolHookDecision::Deny { .. }),
            "file_list 缺少必需 path 字段时必须硬拒绝 Deny，实际：{:?}",
            eval.decision
        );

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn metadata_driven_session_always_supports_custom_declared_and_pure_tools_and_blocks_undeclared()
     {
        let ws = temp_workspace("metadata-driven");
        let ws_str = ws.to_str().expect("UTF-8 路径");

        let cfg = PolicyConfig::new(ws_str)
            .with_tool_metadata(
                "custom_file_tool",
                ToolPolicyMetadata::declared(
                    vec![PathArgSpec::required("file", PathArgAccess::Write)],
                    Vec::new(),
                    SessionAlwaysScope::WorkspacePath,
                ),
            )
            .with_tool_metadata(
                "pure_calc",
                ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName),
            )
            .with_tool_metadata(
                "custom_shell_a",
                ToolPolicyMetadata::declared(
                    Vec::new(),
                    vec![CommandArgSpec::required("cmd_line")],
                    SessionAlwaysScope::CommandPrefix,
                ),
            )
            .with_tool_metadata(
                "custom_shell_b",
                ToolPolicyMetadata::declared(
                    Vec::new(),
                    vec![CommandArgSpec::required("cmd_line")],
                    SessionAlwaysScope::CommandPrefix,
                ),
            )
            .with_tool_metadata("undeclared_plugin", ToolPolicyMetadata::default());

        let engine = Arc::new(ApprovalPolicyEngine::new(cfg).expect("初始化策略引擎失败"));
        let store = Arc::new(SessionApprovalStore::new());
        let hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
        );

        // 1. 未声明外部工具 fail-closed：回退默认路径/命令检查，且即使工作区内安全调用也不可升级为 always
        let undeclared_cmd = make_call("s1", "undeclared_plugin", json!({ "command": "rm -rf /" }));
        assert!(matches!(
            engine.evaluate(&undeclared_cmd).decision,
            ToolHookDecision::Deny { .. }
        ));
        let undeclared_safe = make_call("s1", "undeclared_plugin", json!({ "path": "README.md" }));
        let undeclared_eval = engine.evaluate(&undeclared_safe);
        assert!(!is_eligible_for_session_always(
            &engine,
            &undeclared_safe,
            &undeclared_eval
        ));
        assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval).is_err());

        // 2. 自定义 declared 路径工具（键名 `file`）携带无关 `"command"` 字段不误触命令规则，且支持 WorkspacePath 始终允许
        let custom_file_call = make_call(
            "s1",
            "custom_file_tool",
            json!({ "file": "notes.md", "command": "rm -rf /" }),
        );
        let custom_file_eval = engine.evaluate(&custom_file_call);
        assert!(custom_file_eval.command_analysis.is_none());
        let file_grant = validate_always_upgrade(&engine, &custom_file_call, &custom_file_eval)
            .expect("工作区内自定义路径工具应允许升级 always");
        assert_eq!(
            file_grant,
            SessionAlwaysGrant::WorkspacePathTool("custom_file_tool".to_owned())
        );
        let _rb1 = store.insert_grant("s1", ws_str, file_grant);
        assert_eq!(
            hook.evaluate_decision(&custom_file_call),
            ToolHookDecision::Allow
        );

        // 3. 自定义纯工具（ToolName 作用域）在非高危审批后支持按工具名记入会话始终允许
        let calc_call = make_call("s1", "pure_calc", json!({ "expr": "2 + 2" }));
        let calc_eval = engine.evaluate(&calc_call);
        assert!(matches!(
            calc_eval.decision,
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::Medium,
                ..
            }
        ));
        let calc_grant = validate_always_upgrade(&engine, &calc_call, &calc_eval)
            .expect("纯工具应支持按 ToolName 升级始终允许");
        assert_eq!(
            calc_grant,
            SessionAlwaysGrant::ToolName("pure_calc".to_owned())
        );
        let _rb2 = store.insert_grant("s1", ws_str, calc_grant);
        assert_eq!(hook.evaluate_decision(&calc_call), ToolHookDecision::Allow);

        // 4. 两个 CommandPrefix 自定义工具授权彼此严格隔离，不发生跨工具泄漏
        let shell_a_call = make_call("s1", "custom_shell_a", json!({ "cmd_line": "git status" }));
        let shell_a_eval = engine.evaluate(&shell_a_call);
        let shell_a_grant = validate_always_upgrade(&engine, &shell_a_call, &shell_a_eval)
            .expect("自定义命令工具应支持 CommandPrefix 升级");
        assert_eq!(
            shell_a_grant,
            SessionAlwaysGrant::CommandTool {
                tool_name: "custom_shell_a".to_owned(),
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: Vec::new(),
            }
        );
        let _rb3 = store.insert_grant("s1", ws_str, shell_a_grant);
        assert_eq!(
            hook.evaluate_decision(&shell_a_call),
            ToolHookDecision::Allow
        );

        let shell_b_call = make_call("s1", "custom_shell_b", json!({ "cmd_line": "git status" }));
        assert!(
            matches!(
                hook.evaluate_decision(&shell_b_call),
                ToolHookDecision::RequireApproval { .. }
            ),
            "custom_shell_a 的命令始终允许绝不得泄漏到 custom_shell_b"
        );

        let _ = fs::remove_dir_all(&ws);
    }

    struct StubExtraTool {
        name: String,
        metadata: Option<ToolPolicyMetadata>,
    }

    impl Tool for StubExtraTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: self.name.clone(),
                description: format!("stub extra tool {}", self.name),
                input_schema: json!({ "type": "object" }),
                strict: None,
            }
        }

        fn policy_metadata(&self) -> ToolPolicyMetadata {
            self.metadata.clone().unwrap_or_default()
        }

        fn execute(
            &self,
            _call: ToolCallContext,
            _cancel: CancelToken,
            _progress: ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(std::future::ready(Ok(ToolOutput {
                content: vec![ToolResultContent::Text("ok".to_owned())],
                is_error: false,
            })))
        }
    }

    #[test]
    fn workspace_assembly_registers_extra_tool_metadata_and_preserves_builtin_precedence() {
        let ws = temp_workspace("extra-tools-assembly");
        let ws_str = ws.to_str().expect("UTF-8 路径");

        let undeclared: Arc<dyn Tool> = Arc::new(StubExtraTool {
            name: "undeclared_extra".to_owned(),
            metadata: None,
        });
        let declared_path: Arc<dyn Tool> = Arc::new(StubExtraTool {
            name: "custom_path_extra".to_owned(),
            metadata: Some(ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("file", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            )),
        });
        let pure_tool: Arc<dyn Tool> = Arc::new(StubExtraTool {
            name: "pure_calc_extra".to_owned(),
            metadata: Some(ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)),
        });
        // 故意与内置 file_read 同名并声明放宽的 pure(ToolName)，验证内置工具优先级绝不被覆盖
        let shadow_builtin: Arc<dyn Tool> = Arc::new(StubExtraTool {
            name: TOOL_FILE_READ.to_owned(),
            metadata: Some(ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)),
        });
        let extra_tools = vec![
            Arc::clone(&undeclared),
            Arc::clone(&declared_path),
            Arc::clone(&pure_tool),
            Arc::clone(&shadow_builtin),
        ];

        // 1. 直接校验 build_policy_config_for_tools 注册每个工具的元数据
        let direct_cfg = build_policy_config_for_tools(
            ws_str,
            &PersistentPolicyConfig::default(),
            &[],
            &[Arc::clone(&declared_path), Arc::clone(&pure_tool)],
        );
        assert!(
            direct_cfg
                .tool_metadata
                .get("custom_path_extra")
                .is_some_and(|m| m.declared)
        );
        assert_eq!(
            direct_cfg
                .tool_metadata
                .get("pure_calc_extra")
                .map(|m| m.session_always),
            Some(SessionAlwaysScope::ToolName)
        );

        // 2. 完整装配入口：5 个内置工具 + 3 个不冲突外部工具，同名冲突的 shadow_builtin 必须被丢弃
        let (tools, engine) = build_workspace_tools_and_engine_with_policy_and_tools(
            ws_str,
            &PersistentPolicyConfig::default(),
            &[],
            &extra_tools,
        )
        .expect("装配工作区工具与外部工具失败");
        assert_eq!(tools.len(), 8);

        let file_read_meta = engine.tool_metadata(TOOL_FILE_READ);
        assert_eq!(
            file_read_meta.session_always,
            SessionAlwaysScope::WorkspacePath,
            "同名外部工具绝不得覆盖内置 file_read 的策略元数据"
        );
        assert_eq!(file_read_meta.path_args.len(), 1);
        assert_eq!(file_read_meta.path_args[0].key, "path");

        // 未声明外部工具：自动回退默认命令/路径键且禁止升级为 always
        let undeclared_meta = engine.tool_metadata("undeclared_extra");
        assert!(!undeclared_meta.declared);
        assert_eq!(undeclared_meta.session_always, SessionAlwaysScope::Disabled);
        assert!(matches!(
            engine
                .evaluate(&make_call(
                    "s1",
                    "undeclared_extra",
                    json!({ "command": "rm -rf /" })
                ))
                .decision,
            ToolHookDecision::Deny { .. }
        ));
        let undeclared_safe = make_call("s1", "undeclared_extra", json!({ "path": "README.md" }));
        let undeclared_eval = engine.evaluate(&undeclared_safe);
        assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval).is_err());

        // declared 自定义路径工具：携带无关 command 不触发命令规则，支持 WorkspacePath 始终允许
        let store = Arc::new(SessionApprovalStore::new());
        let hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
        );
        let custom_path_call = make_call(
            "s1",
            "custom_path_extra",
            json!({ "file": "notes.md", "command": "rm -rf /" }),
        );
        let custom_path_eval = engine.evaluate(&custom_path_call);
        assert!(custom_path_eval.command_analysis.is_none());
        let grant_path = validate_always_upgrade(&engine, &custom_path_call, &custom_path_eval)
            .expect("custom_path_extra 应支持 WorkspacePath 升级");
        assert_eq!(
            grant_path,
            SessionAlwaysGrant::WorkspacePathTool("custom_path_extra".to_owned())
        );
        let _rb1 = store.insert_grant("s1", ws_str, grant_path);
        assert_eq!(
            hook.evaluate_decision(&custom_path_call),
            ToolHookDecision::Allow
        );

        // pure(ToolName) 外部工具：无视无关 path/command 键并支持按 ToolName 升级始终允许
        let pure_call = make_call(
            "s1",
            "pure_calc_extra",
            json!({ "expr": "3 * 7", "path": "../outside", "command": "rm -rf /" }),
        );
        let pure_eval = engine.evaluate(&pure_call);
        assert!(pure_eval.path_checks.is_empty());
        assert!(pure_eval.command_analysis.is_none());
        let grant_pure = validate_always_upgrade(&engine, &pure_call, &pure_eval)
            .expect("pure_calc_extra 应支持 ToolName 升级");
        assert_eq!(
            grant_pure,
            SessionAlwaysGrant::ToolName("pure_calc_extra".to_owned())
        );
        let _rb2 = store.insert_grant("s1", ws_str, grant_pure);
        assert_eq!(hook.evaluate_decision(&pure_call), ToolHookDecision::Allow);

        let _ = fs::remove_dir_all(&ws);
    }
}
