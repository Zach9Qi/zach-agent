//! 运行期内存“始终允许”存储、升级校验硬防线与元数据驱动复检钩子（见 ADR-0012 第 4 节、ADR-0020 第 3 节）。
//!
//! 不变量：
//! 1. 基线 `ApprovalPolicyEngine` 在每次运行内不可变，绝不将 `<前缀> *` 写入 `PolicyConfig.rules`；
//! 2. `SessionApprovalStore` 仅存内存并按 `(session_id, canonical_workspace_root)` 严格隔离；
//! 3. `SessionApprovalHook::before_tool` 与 `validate_always_upgrade` 共用同一份前置安全资格校验，
//!    全部由 `ToolPolicyMetadata` 与 `SessionAlwaysScope` 驱动，禁止在运行期按内置工具名硬编码分支；
//! 4. 未显式声明策略元数据（`declared == false`）的工具 fail-closed 禁止升级为会话“始终允许”；
//! 5. 命令工具安全前缀白名单在每次调用期均复用 `command-guard` 按本轮 shell 语法重新复检，其余命令仅作精确字面匹配；
//! 6. 命令规则键含授予时的 `ShellKind`（ADR-0022 第 5 节），本轮 shell 与授予时不同则不命中。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CoreError, Hook, RiskLevel, SessionAlwaysScope, ToolCallContext, ToolHookDecision,
    ToolPolicyMetadata, lock_unpoisoned,
};
use approval_policy::{
    ApprovalPolicyEngine, CommandAnalysis, PathCheckOutcome, PolicyEffect, PolicyEvaluation,
};
use command_guard::{
    SafeCommandPrefix, classify_safe_command_prefix_for, has_unquoted_redirection_or_wildcard_for,
};
use serde_json::Value;
use terminal_pty::{CommandState, CwdTrust, PtyManager, TerminalRole};
use tool_terminal::ShellKind;

use crate::dto::IpcError;

/// 将持久 `Agent` PTY 的可信 `cwd` 投影至命令调用参数后的结果（完全由 `ToolPolicyMetadata` 驱动，零硬编码工具名）。
pub(crate) struct ProjectedToolCall<'a> {
    pub(crate) call: Cow<'a, ToolCallContext>,
    pub(crate) untrusted_alternate_screen: bool,
}

/// 当声明式命令工具（`metadata.command_args` 含 `optional_cwd_key`）省略 `cwd` 复用持久 `Agent` PTY 时，
/// 将目标 PTY 当前可信 `cwd` 投影为有效 `cwd` 送入无状态 `ApprovalPolicyEngine::evaluate` 重评沙箱边界；
/// 若目标 PTY 处于全屏备用缓冲区且 `cwd_trust == Untrusted`，标记 `untrusted_alternate_screen` 升格高风险审批。
pub(crate) fn project_call_with_pty_cwd<'a>(
    base_engine: &ApprovalPolicyEngine,
    call: &'a ToolCallContext,
    shell: Option<ShellKind>,
    pty: Option<&PtyManager>,
) -> ProjectedToolCall<'a> {
    let unchanged = || ProjectedToolCall {
        call: Cow::Borrowed(call),
        untrusted_alternate_screen: false,
    };
    let Some(pty) = pty else {
        return unchanged();
    };
    let metadata = base_engine.tool_metadata(&call.tool_name);
    if !metadata.declared {
        return unchanged();
    }
    let Some(cwd_key) = metadata
        .command_args
        .iter()
        .find_map(|spec| spec.optional_cwd_key.as_deref())
    else {
        return unchanged();
    };
    let Some(obj) = call.arguments.as_object() else {
        return unchanged();
    };
    if obj.get(cwd_key).is_some_and(|v| !v.is_null()) {
        return unchanged();
    }

    let target_meta = if let Some(raw_tid) = obj.get("terminal_id").and_then(Value::as_str) {
        let tid = raw_tid.trim();
        pty.get_session_meta(tid).ok().filter(|meta| {
            meta.role == TerminalRole::Agent
                && meta.session_id.as_deref() == Some(call.session_id.as_str())
                && matches!(meta.command_state, CommandState::Idle)
                && shell.is_none_or(|expected| meta.shell_kind == expected)
        })
    } else {
        pty.find_idle_agent_session(&call.session_id, shell)
    };
    let Some(meta) = target_meta else {
        return unchanged();
    };

    match meta.cwd_trust {
        CwdTrust::Verified => {
            let mut cloned = call.clone();
            if let Some(map) = cloned.arguments.as_object_mut() {
                map.insert(
                    cwd_key.to_owned(),
                    Value::String(meta.cwd.to_string_lossy().into_owned()),
                );
            }
            ProjectedToolCall {
                call: Cow::Owned(cloned),
                untrusted_alternate_screen: false,
            }
        }
        CwdTrust::Untrusted => ProjectedToolCall {
            call: Cow::Borrowed(call),
            untrusted_alternate_screen: meta.alternate_screen,
        },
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
pub(super) struct WorkspaceApprovals {
    pub(super) allowed_workspace_path_tools: HashSet<String>,
    pub(super) allowed_named_tools: HashSet<String>,
    pub(super) allowed_command_prefixes: HashSet<(String, ShellKind, SafeCommandPrefix)>,
    pub(super) exact_commands: HashSet<(String, ShellKind, String)>,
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
    pub(super) entries: Mutex<HashMap<(String, String), WorkspaceApprovals>>,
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
        let mut guard = lock_unpoisoned(&self.entries);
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
        let mut guard = lock_unpoisoned(&self.entries);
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
        let mut guard = lock_unpoisoned(&self.entries);
        guard.retain(|(sid, _), _| sid != session_id);
    }

    /// 清除全部会话的内存“始终允许”缓存（持久化安全策略保存后立即调用，防止旧豁免残留）。
    pub fn clear_all(&self) {
        let mut guard = lock_unpoisoned(&self.entries);
        guard.clear();
    }

    /// 查询指定 `(session_id, canonical_workspace_root)` 下是否存在任意内存规则（供测试断言）。
    #[must_use]
    pub fn has_any_for_session(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.entries);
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
        let guard = lock_unpoisoned(&self.entries);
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
    pty: Option<Arc<PtyManager>>,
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
            pty: None,
        }
    }

    /// 绑定运行时 `Arc<PtyManager>`，在评估省略 `cwd` 的命令调用前投影持久 `Agent` PTY 当前目录。
    #[must_use]
    pub fn with_pty(mut self, pty: Arc<PtyManager>) -> Self {
        self.pty = Some(pty);
        self
    }

    /// 同步评估单次工具调用（与 `Hook::before_tool` 完全一致）。
    #[must_use]
    pub fn evaluate_decision(&self, call: &ToolCallContext) -> ToolHookDecision {
        let projected =
            project_call_with_pty_cwd(&self.base_engine, call, self.shell, self.pty.as_deref());
        let effective_call = projected.call.as_ref();
        let eval = self.base_engine.evaluate(effective_call);
        if projected.untrusted_alternate_screen
            && !matches!(eval.decision, ToolHookDecision::Deny { .. })
        {
            return ToolHookDecision::RequireApproval {
                reason:
                    "目标持久终端正处于全屏备用缓冲区且工作目录不可信，需高风险确认后重置目录执行"
                        .to_owned(),
                risk_level: RiskLevel::High,
            };
        }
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
                let metadata = self.base_engine.tool_metadata(&effective_call.tool_name);
                if is_eligible_for_session_always(&self.base_engine, effective_call, &eval)
                    && self.store.matches(
                        &self.session_id,
                        &self.canonical_workspace_root,
                        &metadata,
                        effective_call,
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
