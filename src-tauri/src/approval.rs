//! 宿主审批策略装配、运行期内存“始终允许”存储与元数据驱动复检钩子（见 ADR-0012 第 4 节、ADR-0020 第 3 节）。
//!
//! 不变量：
//! 1. 基线 `ApprovalPolicyEngine` 在每次运行内不可变，绝不将 `<前缀> *` 写入 `PolicyConfig.rules`；
//! 2. `SessionApprovalStore` 仅存内存并按 `(session_id, canonical_workspace_root)` 严格隔离；
//! 3. `SessionApprovalHook::before_tool` 与 `validate_always_upgrade` 共用同一份前置安全资格校验，
//!    全部由 `ToolPolicyMetadata` 与 `SessionAlwaysScope` 驱动，禁止在运行期按内置工具名硬编码分支；
//! 4. 未显式声明策略元数据（`declared == false`）的工具 fail-closed 禁止升级为会话“始终允许”；
//! 5. 命令工具安全前缀白名单在每次调用期均复用 `command-guard` 按本轮 shell 语法重新复检，其余命令仅作精确字面匹配；
//! 6. 命令规则键含授予时的 `ShellKind`（ADR-0022 第 5 节），本轮 shell 与授予时不同则不命中。

mod assembly;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CoreError, Hook, RiskLevel, SessionAlwaysScope, ToolCallContext, ToolHookDecision,
    ToolPolicyMetadata,
};
use approval_policy::{
    ApprovalPolicyEngine, CommandAnalysis, PathCheckOutcome, PolicyConfig, PolicyEffect,
    PolicyEvaluation, PolicyRule, RuleMatcher, WorkspaceBoundary,
};
#[cfg(test)]
use assembly::build_workspace_tools_and_engine_with_policy_and_tools;
pub use assembly::{
    DEFAULT_DENIED_PATH_PATTERNS, build_default_policy_config, build_policy_config_from_settings,
    build_workspace_tools_and_engine, build_workspace_tools_and_engine_with_policy,
    build_workspace_tools_and_engine_with_snapshot_recorder,
};
pub use command_guard::{
    SafeCommandPrefix, classify_safe_command_prefix_for, has_unquoted_redirection_or_wildcard_for,
};
use tool_terminal::ShellKind;

use crate::dto::{BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, IpcError};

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
    /// 命令受控工具按 `(tool_name, shell, 安全前缀)` 或 `(tool_name, shell, 精确命令字面量)` 授权
    /// （`SessionAlwaysScope::CommandPrefix`），`shell` 为授予时本轮快照的 `ShellKind`。
    CommandTool {
        tool_name: String,
        shell: ShellKind,
        prefixes: Vec<SafeCommandPrefix>,
        exact_commands: Vec<String>,
    },
}

/// Rust 硬防线：在 `resolve_approval` 处理 `decision == "always"` 时对照基线策略与工具元数据重评，
/// 拒绝任何未声明工具、高风险、基线 `Deny`、显式 `Ask`、越界路径或命令解析异常调用；
/// 命令工具按本轮 shell 快照 `shell` 的语法判定能否授予安全前缀，并把 `ShellKind` 记入授权条目。
pub fn validate_always_upgrade(
    base_engine: &ApprovalPolicyEngine,
    call: &ToolCallContext,
    eval: &PolicyEvaluation,
    shell: Option<ShellKind>,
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
            let Some(shell) = shell else {
                return Err(IpcError::invalid_input(
                    "本轮没有可用的终端 shell，命令工具禁止设为始终允许",
                ));
            };
            validate_command_always_grant_for(&call.tool_name, analysis, shell)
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
    shell: ShellKind,
) -> Result<SessionAlwaysGrant, IpcError> {
    let syntax = shell.syntax();
    let trimmed_raw = analysis.raw_command.trim();
    if trimmed_raw.is_empty() || analysis.simple_commands.is_empty() {
        return Err(IpcError::invalid_input("命令不包含可授权的有效子命令"));
    }
    // 只有整条原始命令本身通过本轮 shell 语法检查（无外层命令组重定向、无通配符、无引号/转义分歧）
    // 且所有拆分出的简单命令均命中受控安全前缀白名单时，才授予安全前缀；
    // 其余情形一律按整条原始命令精确字面授权，严禁剥离外层命令组后把内部子命令提升为前缀或独立精确规则。
    if !has_unquoted_redirection_or_wildcard_for(&analysis.raw_command, syntax) {
        let mut prefixes = Vec::new();
        let mut all_safe = true;
        for cmd in &analysis.simple_commands {
            if let Some(prefix) = classify_safe_command_prefix_for(cmd, syntax) {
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
                shell,
                prefixes,
                exact_commands: Vec::new(),
            });
        }
    }

    Ok(SessionAlwaysGrant::CommandTool {
        tool_name: tool_name.to_owned(),
        shell,
        prefixes: Vec::new(),
        exact_commands: vec![trimmed_raw.to_owned()],
    })
}

#[derive(Debug, Default, Clone)]
struct WorkspaceApprovals {
    allowed_workspace_path_tools: HashSet<String>,
    allowed_named_tools: HashSet<String>,
    allowed_command_prefixes: HashSet<(String, ShellKind, SafeCommandPrefix)>,
    exact_commands: HashSet<(String, ShellKind, String)>,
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
    inserted_prefixes: Vec<(String, ShellKind, SafeCommandPrefix)>,
    inserted_exact_commands: Vec<(String, ShellKind, String)>,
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
                shell,
                prefixes,
                exact_commands,
            } => {
                for prefix in prefixes {
                    let key = (tool_name.clone(), shell, prefix);
                    if entry.allowed_command_prefixes.insert(key.clone()) {
                        inserted_prefixes.push(key);
                    }
                }
                for cmd in exact_commands {
                    let key = (tool_name.clone(), shell, cmd);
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

    /// 对通过前置安全资格校验的调用执行内存规则匹配：命令工具要求本轮 `shell` 与授予时相同
    /// （被动切换时规则只是不命中、不被删除），并按本轮 shell 语法复检整条 `analysis.raw_command` 与全部 `simple_commands`。
    #[must_use]
    pub fn matches(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        metadata: &ToolPolicyMetadata,
        call: &ToolCallContext,
        eval: &PolicyEvaluation,
        shell: Option<ShellKind>,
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
                let Some(shell) = shell else {
                    return false;
                };
                let syntax = shell.syntax();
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
                if entry.exact_commands.contains(&(
                    call.tool_name.clone(),
                    shell,
                    trimmed_raw.to_owned(),
                )) {
                    return true;
                }
                // 2. 安全前缀匹配必须先确保整条原始命令本身通过本轮 shell 语法复检（拦截外层命令组重定向与 PowerShell/POSIX 引号分歧），
                //    再确认每一条 simple_command 均属于该工具在同一 shell 下已授权的安全前缀。
                if has_unquoted_redirection_or_wildcard_for(&analysis.raw_command, syntax) {
                    return false;
                }
                analysis.simple_commands.iter().all(|cmd| {
                    classify_safe_command_prefix_for(cmd, syntax).is_some_and(|prefix| {
                        entry.allowed_command_prefixes.contains(&(
                            call.tool_name.clone(),
                            shell,
                            prefix,
                        ))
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

/// 挂接至 `AgentRuntime::with_hooks` 的会话审批钩子：不可变基线引擎 + 元数据驱动的内存“始终允许”复检，
/// `shell` 为本轮 shell 快照的种类（无可用 shell 时为 `None`，命令规则一律不命中）。
#[derive(Debug, Clone)]
pub struct SessionApprovalHook {
    session_id: String,
    canonical_workspace_root: String,
    base_engine: Arc<ApprovalPolicyEngine>,
    store: Arc<SessionApprovalStore>,
    shell: Option<ShellKind>,
}

impl SessionApprovalHook {
    #[must_use]
    pub fn new(
        session_id: String,
        canonical_workspace_root: String,
        base_engine: Arc<ApprovalPolicyEngine>,
        store: Arc<SessionApprovalStore>,
        shell: Option<ShellKind>,
    ) -> Self {
        Self {
            session_id,
            canonical_workspace_root,
            base_engine,
            store,
            shell,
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
                        self.shell,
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
        ShellSyntax, WorkspaceBoundary,
    };
    use serde_json::{Value, json};
    use tool_fs::{TOOL_FILE_EDIT, TOOL_FILE_LIST, TOOL_FILE_READ, TOOL_FILE_WRITE};
    use tool_terminal::TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC;

    use crate::dto::{BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto};
    use crate::policy_config::PersistentPolicyConfig;

    use tool_terminal::ShellKind;

    use super::assembly::build_policy_config_for_tools;
    use super::{
        SafeCommandPrefix, SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore,
        build_default_policy_config, build_policy_config_from_settings,
        build_workspace_tools_and_engine_with_policy_and_tools, classify_safe_command_prefix_for,
        has_unquoted_redirection_or_wildcard_for, is_eligible_for_session_always,
        validate_always_upgrade,
    };
    use crate::test_support::test_shell;

    /// 默认按 POSIX `/bin/sh` 快照授予与匹配；PowerShell 相关用例显式传 `ShellKind`。
    const SH: Option<ShellKind> = Some(ShellKind::Sh);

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
        classify_safe_command_prefix_for(&analysis.simple_commands[0], ShellSyntax::Posix)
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

        let posix = ShellSyntax::Posix;
        assert!(has_unquoted_redirection_or_wildcard_for(
            "git status > .env",
            posix
        ));
        assert!(has_unquoted_redirection_or_wildcard_for(
            "git diff /*",
            posix
        ));
        assert!(!has_unquoted_redirection_or_wildcard_for(
            "git log --grep=\"hello world\"",
            posix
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
                shell: ShellKind::Sh,
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: vec!["git status".to_owned()],
            },
        );
        let hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
            SH,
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
            validate_always_upgrade(&engine, &call, &eval, SH).is_err(),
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
                shell: ShellKind::Sh,
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: vec![],
            },
        );
        let second = store.insert_grant(
            "s1",
            ws,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                shell: ShellKind::Sh,
                prefixes: vec![SafeCommandPrefix::GitStatus, SafeCommandPrefix::CargoTest],
                exact_commands: vec!["cat README.md".to_owned()],
            },
        );
        store.rollback(second);

        let guard = store.entries.lock().expect("lock");
        let entry = guard
            .get(&("s1".to_owned(), ws.to_owned()))
            .expect("既有条目必须保留");
        assert!(entry.allowed_command_prefixes.contains(&(
            TOOL_TERMINAL_EXEC.to_owned(),
            ShellKind::Sh,
            SafeCommandPrefix::GitStatus
        )));
        assert!(!entry.allowed_command_prefixes.contains(&(
            TOOL_TERMINAL_EXEC.to_owned(),
            ShellKind::Sh,
            SafeCommandPrefix::CargoTest
        )));
        assert!(!entry.exact_commands.contains(&(
            TOOL_TERMINAL_EXEC.to_owned(),
            ShellKind::Sh,
            "cat README.md".to_owned()
        )));
    }

    fn ask_terminal_engine(ws_str: &str, syntax: ShellSyntax) -> Arc<ApprovalPolicyEngine> {
        let ask_terminal_policy = PersistentPolicyConfig {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            ..PersistentPolicyConfig::default()
        };
        Arc::new(
            ApprovalPolicyEngine::new(
                build_policy_config_from_settings(ws_str, &ask_terminal_policy, &[])
                    .with_command_syntax(syntax),
            )
            .expect("初始化策略引擎失败"),
        )
    }

    /// ADR-0022 第 4 节 / T-067 A1 绕过串 B1～B24 中针对已授权前缀的写法。
    const POWERSHELL_PREFIX_BYPASSES: [&str; 20] = [
        r"git status \; Remove-Item -Recurse src",
        r#"git status "x\" ; Remove-Item -Recurse src ; #""#,
        "git status \"x\u{201c} ; Remove-Item -Recurse src ; \u{201d}\"",
        "git status 'x\u{2018} ; Remove-Item -Recurse src ; \u{2019}'",
        "git status @(Remove-Item -Recurse src)",
        "git status $(Remove-Item -Recurse src)",
        "git status \"$(Remove-Item -Recurse src)\"",
        "git log --format=`\"%H`\"",
        "git status && Remove-Item -Recurse src",
        "git status --% ; Remove-Item -Recurse src",
        "git status # ; Remove-Item -Recurse src",
        "git log --grep=$env:USERNAME",
        "git status @args",
        "git status\nRemove-Item -Recurse src",
        r#"git diff '--src-prefix=a "b --output=.env'"#,
        r"git diff 'a b\' ' --output=.env'",
        r#"git log '--grep=a "b --output=.env'"#,
        r"bun test -r.\evil.js",
        "cargo test --manifest-path../evil/Cargo.toml",
        "git diff --output.env",
    ];

    #[test]
    fn outer_command_group_and_powershell_quoting_differentials_cannot_bypass_session_always() {
        let ws = temp_workspace("bypass-guards");
        let ws_str = ws.to_str().expect("UTF-8");
        let store = Arc::new(SessionApprovalStore::new());
        for shell in [ShellKind::Sh, ShellKind::Pwsh] {
            let _rb = store.insert_grant(
                "s1",
                ws_str,
                SessionAlwaysGrant::CommandTool {
                    tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                    shell,
                    prefixes: vec![
                        SafeCommandPrefix::GitStatus,
                        SafeCommandPrefix::GitDiff,
                        SafeCommandPrefix::GitLog,
                        SafeCommandPrefix::BunTest,
                        SafeCommandPrefix::CargoTest,
                    ],
                    exact_commands: vec!["cat README.md".to_owned()],
                },
            );
        }

        for shell in [ShellKind::Sh, ShellKind::Pwsh] {
            let engine = ask_terminal_engine(ws_str, shell.syntax());
            let term_meta = engine.tool_metadata(TOOL_TERMINAL_EXEC);

            // 1. 外层命令组剥离 + 尾部重定向：任何 shell 一律拦截（不得命中安全前缀或精确规则）。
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
                    !store.matches("s1", ws_str, &term_meta, &call, &eval, Some(shell)),
                    "{shell:?} 必须拦截外层命令组/转义绕过 `{group_bypass}`"
                );
                if let Ok(SessionAlwaysGrant::CommandTool {
                    prefixes,
                    exact_commands,
                    ..
                }) = validate_always_upgrade(&engine, &call, &eval, Some(shell))
                {
                    assert!(
                        prefixes.is_empty(),
                        "`{group_bypass}` 绝不得提升出任何安全前缀：{prefixes:?}"
                    );
                    assert_eq!(exact_commands, vec![group_bypass.trim().to_owned()]);
                }
            }

            // 2. 合法无害命令在对应 shell 下正常命中。
            let safe_cmds: &[&str] = match shell {
                ShellKind::Sh => &[
                    "git status --short",
                    "git status \"src/hello world.txt\"",
                    "git status && git diff src/lib.rs",
                    "cat README.md",
                ],
                _ => &[
                    "git status --short",
                    "git status \"src/hello world.txt\"",
                    "git status 'x & whoami'",
                    r"git diff src\lib.rs",
                    "cat README.md",
                ],
            };
            for safe_cmd in safe_cmds {
                let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": safe_cmd }));
                let eval = engine.evaluate(&call);
                assert!(
                    store.matches("s1", ws_str, &term_meta, &call, &eval, Some(shell)),
                    "{shell:?} 合法命令 `{safe_cmd}` 应命中始终允许"
                );
            }
        }

        // 3. PowerShell 语法下，已存 GitStatus/GitDiff/GitLog/BunTest/CargoTest 前缀对绕过串一律不命中。
        let ps_engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
        let term_meta = ps_engine.tool_metadata(TOOL_TERMINAL_EXEC);
        for bypass in POWERSHELL_PREFIX_BYPASSES {
            let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": bypass }));
            let eval = ps_engine.evaluate(&call);
            assert!(
                !store.matches(
                    "s1",
                    ws_str,
                    &term_meta,
                    &call,
                    &eval,
                    Some(ShellKind::Pwsh)
                ),
                "PowerShell 绕过串 `{bypass}` 不得命中已存安全前缀"
            );
        }

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn powershell_always_upgrade_grants_only_exact_literal_for_quoting_bypasses() {
        let ws = temp_workspace("ps-upgrade");
        let ws_str = ws.to_str().expect("UTF-8");
        let engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
        for bypass in [
            r#"git status "x\" ; Remove-Item -Recurse src ; #""#,
            r#"git diff '--src-prefix=a "b --output=.env'"#,
        ] {
            let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": bypass }));
            let eval = engine.evaluate(&call);
            let grant = validate_always_upgrade(&engine, &call, &eval, Some(ShellKind::Pwsh))
                .expect("中风险命令应允许精确字面授权");
            assert_eq!(
                grant,
                SessionAlwaysGrant::CommandTool {
                    tool_name: TOOL_TERMINAL_EXEC.to_owned(),
                    shell: ShellKind::Pwsh,
                    prefixes: Vec::new(),
                    exact_commands: vec![bypass.to_owned()],
                },
                "`{bypass}` 在 PowerShell 语法下只能得到精确字面授权"
            );
        }
        // 无可用 shell 时命令工具不可升级。
        let call = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": "git status" }));
        let eval = engine.evaluate(&call);
        assert!(validate_always_upgrade(&engine, &call, &eval, None).is_err());

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn session_command_rules_bind_shell_kind_across_passive_shell_switches() {
        let ws = temp_workspace("shell-binding");
        let ws_str = ws.to_str().expect("UTF-8");
        let engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
        let store = Arc::new(SessionApprovalStore::new());

        let git_status = make_call("s1", TOOL_TERMINAL_EXEC, json!({ "command": "git status" }));
        let npm_build = make_call(
            "s1",
            TOOL_TERMINAL_EXEC,
            json!({ "command": "npm run build" }),
        );
        for call in [&git_status, &npm_build] {
            let eval = engine.evaluate(call);
            let grant = validate_always_upgrade(&engine, call, &eval, Some(ShellKind::Pwsh))
                .expect("Pwsh 轮次应允许升级始终允许");
            let _rb = store.insert_grant("s1", ws_str, grant);
        }

        let hook_for = |shell: ShellKind| {
            SessionApprovalHook::new(
                "s1".to_owned(),
                ws_str.to_owned(),
                Arc::clone(&engine),
                Arc::clone(&store),
                Some(shell),
            )
        };

        // 授予轮次（Pwsh）命中：安全前缀与精确字面规则。
        for call in [&git_status, &npm_build] {
            assert_eq!(
                hook_for(ShellKind::Pwsh).evaluate_decision(call),
                ToolHookDecision::Allow
            );
        }
        // pwsh 被卸载、下一轮自动回落 Windows PowerShell 5.1：两条规则都不命中，规则不被删除。
        for call in [&git_status, &npm_build] {
            assert!(matches!(
                hook_for(ShellKind::WindowsPowerShell).evaluate_decision(call),
                ToolHookDecision::RequireApproval { .. }
            ));
        }
        assert!(store.has_any_for_session("s1"), "被动切换不得删除会话规则");
        // 重新安装 pwsh、下一轮解析回 Pwsh：两条规则重新命中。
        for call in [&git_status, &npm_build] {
            assert_eq!(
                hook_for(ShellKind::Pwsh).evaluate_decision(call),
                ToolHookDecision::Allow
            );
        }
        // 本轮无可用 shell：命令规则一律不命中。
        let no_shell_hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
            None,
        );
        assert!(matches!(
            no_shell_hook.evaluate_decision(&git_status),
            ToolHookDecision::RequireApproval { .. }
        ));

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
            SH,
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
        assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval, SH).is_err());

        // 2. 自定义 declared 路径工具（键名 `file`）携带无关 `"command"` 字段不误触命令规则，且支持 WorkspacePath 始终允许
        let custom_file_call = make_call(
            "s1",
            "custom_file_tool",
            json!({ "file": "notes.md", "command": "rm -rf /" }),
        );
        let custom_file_eval = engine.evaluate(&custom_file_call);
        assert!(custom_file_eval.command_analysis.is_none());
        let file_grant = validate_always_upgrade(&engine, &custom_file_call, &custom_file_eval, SH)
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
        let calc_grant = validate_always_upgrade(&engine, &calc_call, &calc_eval, SH)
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
        let shell_a_grant = validate_always_upgrade(&engine, &shell_a_call, &shell_a_eval, SH)
            .expect("自定义命令工具应支持 CommandPrefix 升级");
        assert_eq!(
            shell_a_grant,
            SessionAlwaysGrant::CommandTool {
                tool_name: "custom_shell_a".to_owned(),
                shell: ShellKind::Sh,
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
            ShellSyntax::Posix,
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
            Some(&test_shell()),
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
        assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval, SH).is_err());

        // declared 自定义路径工具：携带无关 command 不触发命令规则，支持 WorkspacePath 始终允许
        let store = Arc::new(SessionApprovalStore::new());
        let hook = SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
            SH,
        );
        let custom_path_call = make_call(
            "s1",
            "custom_path_extra",
            json!({ "file": "notes.md", "command": "rm -rf /" }),
        );
        let custom_path_eval = engine.evaluate(&custom_path_call);
        assert!(custom_path_eval.command_analysis.is_none());
        let grant_path = validate_always_upgrade(&engine, &custom_path_call, &custom_path_eval, SH)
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
        let grant_pure = validate_always_upgrade(&engine, &pure_call, &pure_eval, SH)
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
