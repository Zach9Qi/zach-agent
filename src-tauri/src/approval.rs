//! 宿主审批策略装配、运行期内存“始终允许”存储与词法复检钩子（见 ADR-0012 第 4 节）。
//!
//! 不变量：
//! 1. 基线 `ApprovalPolicyEngine` 在每次运行内不可变，绝不将 `<前缀> *` 写入 `PolicyConfig.rules`；
//! 2. `SessionApprovalStore` 仅存内存并按 `(session_id, canonical_workspace_root)` 严格隔离；
//! 3. `SessionApprovalHook::before_tool` 与 `validate_always_upgrade` 共用同一份前置安全资格校验：
//!    任何 `Deny`、`RequireApproval(High)`、显式 `PolicyEffect::Ask`、路径违规、高危命中或命令解析异常
//!    一律不得升级或改判为 `Allow`；
//! 4. 终端安全前缀白名单在每次调用期均重新执行词法重定向/通配符/禁用参数复检，其余命令仅作精确字面匹配。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_core::{BoxFuture, CoreError, Hook, RiskLevel, Tool, ToolCallContext, ToolHookDecision};
use approval_policy::{
    ApprovalPolicyEngine, PathCheckOutcome, PathToolSpec, PolicyConfig, PolicyEffect, PolicyError,
    PolicyEvaluation, PolicyRule, RuleMatcher, SimpleCommand, WorkspaceBoundary,
};
use tool_fs::{
    FsSandboxConfig, OutsidePolicy as FsOutsidePolicy, TOOL_FILE_EDIT, TOOL_FILE_LIST,
    TOOL_FILE_READ, TOOL_FILE_WRITE, builtin_fs_tools,
};
use tool_terminal::{
    OutsidePolicy as TerminalOutsidePolicy, TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC,
    TerminalConfig, TerminalTool, terminal_command_tool_spec,
};

use crate::dto::{BuiltinToolPolicyActionDto, IpcError};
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

/// 受控终端“始终允许”安全前缀白名单（严格限定，绝不扩展为宽泛通配规则）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SafeCommandPrefix {
    GitStatus,
    GitDiff,
    GitLog,
    CargoCheck,
    CargoTest,
    CargoClippy,
    CargoFmtCheck,
    BunTest,
    BunRunLint,
    BunRunTypecheck,
}

/// 临时承接内置文件工具的 `PathToolSpec` 构造（T-047 落地 `Tool::policy_metadata()` 后整体移除）。
fn fs_path_tool_specs() -> Vec<PathToolSpec> {
    vec![
        PathToolSpec::required(TOOL_FILE_READ, ["path"]),
        PathToolSpec::required(TOOL_FILE_WRITE, ["path"]),
        PathToolSpec::required(TOOL_FILE_EDIT, ["path"]),
        PathToolSpec::required(TOOL_FILE_LIST, ["path"]),
    ]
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

/// 按持久化安全策略快照构造不可变 `PolicyConfig`（契约见 ADR-0013 第 3 节）。
///
/// 安全约束：
/// - 显式关闭 `inspect_default_command_keys = false`，杜绝文件工具携带多余 `"command"` 字段触发命令规则；
/// - 强制保持 `enable_high_risk_command_baseline = true`；
/// - 内置工具默认设为 `ask` 时刻意不生成任何 `PolicyRule`，以保留 `T-023` 流内“始终允许”会话放行机制。
#[must_use]
pub fn build_policy_config_from_settings(
    canonical_workspace_root: &str,
    policy: &PersistentPolicyConfig,
    extra_rules: &[PolicyRule],
) -> PolicyConfig {
    let mut config = PolicyConfig::new(canonical_workspace_root);
    config.inspect_default_command_keys = false;
    config.enable_high_risk_command_baseline = true;
    for spec in fs_path_tool_specs() {
        config = config.with_path_tool(spec);
    }
    config = config.with_command_tool(terminal_command_tool_spec());
    for pattern in &policy.denied_path_patterns {
        config = config.with_denied_path_pattern(pattern.clone());
    }

    let file_tool_defaults = [
        (
            TOOL_FILE_READ,
            policy.builtin_defaults.file_read,
            "读取工作区内文件",
        ),
        (
            TOOL_FILE_LIST,
            policy.builtin_defaults.file_list,
            "列举工作区内目录",
        ),
        (
            TOOL_FILE_WRITE,
            policy.builtin_defaults.file_write,
            "写入工作区内文件",
        ),
        (
            TOOL_FILE_EDIT,
            policy.builtin_defaults.file_edit,
            "编辑工作区内文件",
        ),
    ];
    for (tool_name, action, desc) in file_tool_defaults {
        match action {
            BuiltinToolPolicyActionDto::Allow => {
                config = config.with_rule(PolicyRule {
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
                config = config.with_rule(PolicyRule {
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

    match policy.builtin_defaults.terminal_exec {
        BuiltinToolPolicyActionDto::Allow => {
            // 省略 cwd 时 observed_boundary 为 None，需使用 Any；显式越界 cwd 已由 summarize_path_checks 升格 Ask(High)。
            config = config.with_rule(PolicyRule {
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
            config = config.with_rule(PolicyRule {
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

    for rule in &policy.custom_rules {
        config = config.with_rule(rule.to_policy_rule());
    }
    config = config.with_rules(extra_rules.iter().cloned());
    config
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
    let map_policy_err = |err: PolicyError| match err {
        PolicyError::InvalidWorkspaceRoot { reason, .. } => {
            IpcError::invalid_workspace(format!("工作区目录不可用: {reason}"))
        }
        PolicyError::InvalidConfig { message } => {
            IpcError::internal_error(format!("审批策略配置无效: {message}"))
        }
    };

    let fs_config = FsSandboxConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(FsOutsidePolicy::AllowViaApprovalGate);
    let mut tools = builtin_fs_tools(fs_config).map_err(|err| map_policy_err(err.into()))?;

    let terminal_config = TerminalConfig::new(canonical_workspace_root)
        .with_denied_path_patterns(policy.denied_path_patterns.iter().cloned())
        .with_outside_workspace(TerminalOutsidePolicy::AllowViaApprovalGate);
    let terminal_tool = TerminalTool::new(terminal_config).map_err(map_policy_err)?;
    tools.push(Arc::new(terminal_tool));

    let policy_config =
        build_policy_config_from_settings(canonical_workspace_root, policy, extra_rules);
    let engine = ApprovalPolicyEngine::new(policy_config).map_err(map_policy_err)?;

    Ok((tools, Arc::new(engine)))
}

fn is_windows_shell_meta(ch: char) -> bool {
    matches!(
        ch,
        '&' | '|'
            | ';'
            | '"'
            | '\''
            | '>'
            | '<'
            | '('
            | ')'
            | '{'
            | '}'
            | '*'
            | '?'
            | '['
            | ']'
            | '$'
            | '`'
            | '^'
            | '%'
            | '!'
    )
}

/// 按目标平台词法检查原始命令或简单命令是否包含未加引号的重定向、通配符、命令组、命令替换
/// 或与 `CommandAnalyzer`（POSIX 语义）存在分歧的引号/转义语法。
///
/// 安全取舍：
/// - 引号外遇到 `>`、`<`、`*`、`?`、`[`、`]`、`(`、`)`、`{`、`}`、`` ` ``、`\n`、`\r` 或 `$(`
///   一律判不安全，不因前导 `\` 放行；
/// - 引号外遇到 `\"` 或 `\'` 在双平台一律判不安全，避免 POSIX 与词法器在转义引号处失步；
/// - 双引号内遇到 `` ` ``、`$(`、`\n`、`\r` 一律判不安全；
/// - 当 `is_windows` 为真（`cmd.exe /D /S /C` 执行语义）时：
///   - `cmd.exe` 不识别单引号 `'` 为定界符，引号外遇到 `'` 直接判不安全（拦截 `git status 'x & whoami'`）；
///   - `cmd.exe` 将 `^` 视为转义符，引号外遇到 `^` 直接判不安全；
///   - `cmd.exe` 不将 `\` 视为转义符，引号外遇到 `\` 后跟 Shell 元字符（如 `\&`/`\|`/`\;`/`\"`）直接判不安全；
///   - 双引号内不跳过 `\`，遇到 `\"` 直接判不安全（拦截 `git status "a\" > .env "` 与 `"a\" & whoami "`）。
#[must_use]
pub fn has_unquoted_redirection_or_wildcard_for(raw: &str, is_windows: bool) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if matches!(ch, '\n' | '\r') {
                return true;
            }
            i += 1;
            continue;
        }
        if in_double {
            if matches!(ch, '\n' | '\r') {
                return true;
            }
            if is_windows {
                // cmd.exe 不识别 \" 转义，反斜杠紧邻双引号会与 POSIX CommandAnalyzer 产生闭合分歧。
                if ch == '\\' && chars.get(i + 1) == Some(&'"') {
                    return true;
                }
            } else if ch == '\\' && matches!(chars.get(i + 1), Some('\\' | '"')) {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '`' || (ch == '$' && chars.get(i + 1) == Some(&'(')) {
                return true;
            }
            i += 1;
            continue;
        }

        // --- 引号外 ---
        if ch == '\\' {
            if let Some(&next) = chars.get(i + 1) {
                if matches!(next, '"' | '\'') || (is_windows && is_windows_shell_meta(next)) {
                    return true;
                }
            } else {
                return true;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => {
                if is_windows {
                    return true;
                }
                in_single = true;
            }
            '"' => in_double = true,
            '^' if is_windows => return true,
            '>' | '<' | '*' | '?' | '[' | ']' | '(' | ')' | '{' | '}' | '`' | '\n' | '\r' => {
                return true;
            }
            '$' if chars.get(i + 1) == Some(&'(') => return true,
            _ => {}
        }
        i += 1;
    }

    in_single || in_double
}

/// 按当前宿主平台词法检查命令是否包含不安全的重定向、通配符、命令组或引号/转义语法。
#[must_use]
pub fn has_unquoted_redirection_or_wildcard(raw: &str) -> bool {
    has_unquoted_redirection_or_wildcard_for(raw, cfg!(windows))
}

fn starts_with_bare_program(raw: &str, prog: &str) -> bool {
    let trimmed = raw.trim_start();
    match trimmed.strip_prefix(prog) {
        Some(rest) => rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace),
        None => false,
    }
}

fn is_flag_or_value(arg: &str, flag: &str) -> bool {
    arg == flag || arg.starts_with(&format!("{flag}="))
}

fn has_forbidden_cargo_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| is_flag_or_value(arg, "--manifest-path") || is_flag_or_value(arg, "--config"))
}

fn has_forbidden_bun_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        is_flag_or_value(arg, "--cwd")
            || is_flag_or_value(arg, "--preload")
            || arg == "-r"
            || is_flag_or_value(arg, "--config")
            || arg == "-c"
    })
}

/// 按指定平台词法规则将单条简单命令分类到 ADR-0012 第 4 节受控安全前缀白名单；
/// 任何未加引号重定向/通配符/命令组、跨平台引号分歧、禁用参数、包装器/环境变量前缀或白名单外命令均返回 `None`。
#[must_use]
pub fn classify_safe_command_prefix_for(
    cmd: &SimpleCommand,
    is_windows: bool,
) -> Option<SafeCommandPrefix> {
    if has_unquoted_redirection_or_wildcard_for(&cmd.raw, is_windows) {
        return None;
    }
    let first = cmd.tokens.first()?.as_str();
    let second = cmd.tokens.get(1)?.as_str();
    if !starts_with_bare_program(&cmd.raw, first) {
        return None;
    }

    match (first, second) {
        ("git", "status") => {
            if cmd.tokens[2..]
                .iter()
                .any(|arg| is_flag_or_value(arg, "--output"))
            {
                return None;
            }
            Some(SafeCommandPrefix::GitStatus)
        }
        ("git", "diff") => {
            let args = &cmd.tokens[2..];
            if args.iter().any(|arg| {
                arg == "--no-index" || arg == "--ext-diff" || is_flag_or_value(arg, "--output")
            }) {
                return None;
            }
            Some(SafeCommandPrefix::GitDiff)
        }
        ("git", "log") => {
            let args = &cmd.tokens[2..];
            if args
                .iter()
                .any(|arg| is_flag_or_value(arg, "--output") || arg == "--ext-diff")
            {
                return None;
            }
            Some(SafeCommandPrefix::GitLog)
        }
        ("cargo", "check") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoCheck)
        }
        ("cargo", "test") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoTest)
        }
        ("cargo", "clippy") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoClippy)
        }
        ("cargo", "fmt") => {
            let args = &cmd.tokens[2..];
            if !args.iter().any(|arg| arg == "--check") {
                return None;
            }
            if has_forbidden_cargo_arg(args)
                || args.iter().any(|arg| {
                    is_flag_or_value(arg, "--config-path") || is_flag_or_value(arg, "--emit")
                })
            {
                return None;
            }
            Some(SafeCommandPrefix::CargoFmtCheck)
        }
        ("bun", "test") => {
            if has_forbidden_bun_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::BunTest)
        }
        ("bun", "run") => {
            let script = cmd.tokens.get(2)?.as_str();
            let rest = &cmd.tokens[3..];
            if has_forbidden_bun_arg(rest) {
                return None;
            }
            match script {
                "lint" => Some(SafeCommandPrefix::BunRunLint),
                "typecheck" => Some(SafeCommandPrefix::BunRunTypecheck),
                _ => None,
            }
        }
        _ => None,
    }
}

/// 按当前宿主平台将单条简单命令分类到受控安全前缀白名单。
#[must_use]
pub fn classify_safe_command_prefix(cmd: &SimpleCommand) -> Option<SafeCommandPrefix> {
    classify_safe_command_prefix_for(cmd, cfg!(windows))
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

/// 判断一次工具调用是否满足参与运行期内存“始终允许”升级/命中的全部前置安全条件。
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

    let is_registered_command_tool = base_engine
        .config()
        .command_tools
        .iter()
        .any(|spec| spec.tool_name == call.tool_name);
    if call.tool_name == TOOL_TERMINAL_EXEC {
        let Some(analysis) = &eval.command_analysis else {
            return false;
        };
        return is_registered_command_tool
            && !analysis.has_high_risk()
            && !analysis.has_parse_issues()
            && !analysis.simple_commands.is_empty();
    }
    if is_registered_command_tool {
        return false;
    }

    // 文件工具必须存在至少一个已校验且落在工作区内的路径参数。
    !eval.path_checks.is_empty()
}

/// 经 `validate_always_upgrade` 校验后允许写入内存存储的授权条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAlwaysGrant {
    FileTool(String),
    TerminalCommands {
        prefixes: Vec<SafeCommandPrefix>,
        exact_commands: Vec<String>,
    },
}

/// Rust 硬防线：在 `resolve_approval` 处理 `decision == "always"` 时对照基线策略重评，
/// 拒绝任何高风险、基线 `Deny`、显式 `Ask`、越界路径或命令解析异常调用。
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

    if call.tool_name == TOOL_TERMINAL_EXEC {
        let Some(analysis) = &eval.command_analysis else {
            return Err(IpcError::invalid_input("终端工具缺少可授权的命令解析结果"));
        };
        return validate_terminal_always_grant_for(analysis, cfg!(windows));
    }

    Ok(SessionAlwaysGrant::FileTool(call.tool_name.clone()))
}

fn validate_terminal_always_grant_for(
    analysis: &approval_policy::CommandAnalysis,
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
            return Ok(SessionAlwaysGrant::TerminalCommands {
                prefixes,
                exact_commands: Vec::new(),
            });
        }
    }

    Ok(SessionAlwaysGrant::TerminalCommands {
        prefixes: Vec::new(),
        exact_commands: vec![trimmed_raw.to_owned()],
    })
}

#[derive(Debug, Default, Clone)]
struct WorkspaceApprovals {
    allowed_file_tools: HashSet<String>,
    allowed_safe_prefixes: HashSet<SafeCommandPrefix>,
    exact_terminal_commands: HashSet<String>,
}

impl WorkspaceApprovals {
    fn is_empty(&self) -> bool {
        self.allowed_file_tools.is_empty()
            && self.allowed_safe_prefixes.is_empty()
            && self.exact_terminal_commands.is_empty()
    }
}

/// 写入 `SessionApprovalStore` 时返回的回滚句柄，仅撤回本次新增条目（不误删先前已存在的条目）。
#[derive(Debug)]
pub struct AlwaysGrantRollback {
    session_id: String,
    canonical_workspace_root: String,
    inserted_file_tool: Option<String>,
    inserted_prefixes: Vec<SafeCommandPrefix>,
    inserted_exact_commands: Vec<String>,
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

        let mut inserted_file_tool = None;
        let mut inserted_prefixes = Vec::new();
        let mut inserted_exact_commands = Vec::new();

        match grant {
            SessionAlwaysGrant::FileTool(name) => {
                if entry.allowed_file_tools.insert(name.clone()) {
                    inserted_file_tool = Some(name);
                }
            }
            SessionAlwaysGrant::TerminalCommands {
                prefixes,
                exact_commands,
            } => {
                for prefix in prefixes {
                    if entry.allowed_safe_prefixes.insert(prefix) {
                        inserted_prefixes.push(prefix);
                    }
                }
                for cmd in exact_commands {
                    if entry.exact_terminal_commands.insert(cmd.clone()) {
                        inserted_exact_commands.push(cmd);
                    }
                }
            }
        }

        AlwaysGrantRollback {
            session_id: session_id.to_owned(),
            canonical_workspace_root: canonical_workspace_root.to_owned(),
            inserted_file_tool,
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
            if let Some(tool) = token.inserted_file_tool {
                entry.allowed_file_tools.remove(&tool);
            }
            for prefix in token.inserted_prefixes {
                entry.allowed_safe_prefixes.remove(&prefix);
            }
            for cmd in token.inserted_exact_commands {
                entry.exact_terminal_commands.remove(&cmd);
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
    /// 终端命令同时复检整条 `analysis.raw_command` 与全部 `simple_commands`。
    #[must_use]
    pub fn matches(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        call: &ToolCallContext,
        eval: &PolicyEvaluation,
    ) -> bool {
        self.matches_for_platform(
            session_id,
            canonical_workspace_root,
            call,
            eval,
            cfg!(windows),
        )
    }

    /// 按显式目标平台标志执行内存规则匹配（便于跨平台 CI 直接覆盖 Windows `cmd.exe` 与 POSIX 词法分支）。
    #[must_use]
    pub fn matches_for_platform(
        &self,
        session_id: &str,
        canonical_workspace_root: &str,
        call: &ToolCallContext,
        eval: &PolicyEvaluation,
        is_windows: bool,
    ) -> bool {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = guard.get(&(session_id.to_owned(), canonical_workspace_root.to_owned()))
        else {
            return false;
        };

        if call.tool_name == TOOL_TERMINAL_EXEC {
            let Some(analysis) = &eval.command_analysis else {
                return false;
            };
            let trimmed_raw = analysis.raw_command.trim();
            if trimmed_raw.is_empty() || analysis.simple_commands.is_empty() {
                return false;
            }
            // 1. 精确字面匹配仅比对整条原始命令，防止外层 `(cat README.md) > .env` 被 unwrap 后命中 `cat README.md`。
            if entry.exact_terminal_commands.contains(trimmed_raw) {
                return true;
            }
            // 2. 安全前缀匹配必须先确保整条原始命令本身通过平台词法复检（拦截外层命令组重定向与 Windows/POSIX 引号分歧），
            //    再确认每一条 simple_command 均属于已授权的安全前缀。
            if has_unquoted_redirection_or_wildcard_for(&analysis.raw_command, is_windows) {
                return false;
            }
            return analysis.simple_commands.iter().all(|cmd| {
                classify_safe_command_prefix_for(cmd, is_windows)
                    .is_some_and(|prefix| entry.allowed_safe_prefixes.contains(&prefix))
            });
        }

        !eval.path_checks.is_empty()
            && eval
                .path_checks
                .iter()
                .all(|check| matches!(check.outcome, PathCheckOutcome::InsideWorkspace { .. }))
            && entry.allowed_file_tools.contains(&call.tool_name)
    }
}

/// 挂接至 `AgentRuntime::with_hooks` 的会话审批钩子：不可变基线引擎 + 内存“始终允许”复检。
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
                if is_eligible_for_session_always(&self.base_engine, call, &eval)
                    && self.store.matches(
                        &self.session_id,
                        &self.canonical_workspace_root,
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

    use agent_core::{RiskLevel, ToolCallContext, ToolHookDecision};
    use approval_policy::{
        ApprovalPolicyEngine, CommandAnalyzer, PolicyEffect, PolicyRule, RuleMatcher,
        WorkspaceBoundary,
    };
    use serde_json::{Value, json};

    use super::{
        SafeCommandPrefix, SessionApprovalHook, SessionApprovalStore, build_default_policy_config,
        classify_safe_command_prefix, has_unquoted_redirection_or_wildcard,
        validate_always_upgrade,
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
                tool_name: Some("terminal_exec".to_owned()),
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
            super::SessionAlwaysGrant::TerminalCommands {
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
        let call = make_call("s1", "terminal_exec", json!({ "command": "git status" }));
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
            super::SessionAlwaysGrant::TerminalCommands {
                prefixes: vec![SafeCommandPrefix::GitStatus],
                exact_commands: vec![],
            },
        );
        let second = store.insert_grant(
            "s1",
            ws,
            super::SessionAlwaysGrant::TerminalCommands {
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
                .allowed_safe_prefixes
                .contains(&SafeCommandPrefix::GitStatus)
        );
        assert!(
            !entry
                .allowed_safe_prefixes
                .contains(&SafeCommandPrefix::CargoTest)
        );
        assert!(!entry.exact_terminal_commands.contains("cat README.md"));
    }

    #[test]
    fn outer_command_group_and_windows_cmd_quoting_differentials_cannot_bypass_session_always() {
        let ws = temp_workspace("bypass-guards");
        let ws_str = ws.to_str().expect("UTF-8");
        let engine = Arc::new(
            ApprovalPolicyEngine::new(build_default_policy_config(ws_str, &[]))
                .expect("初始化策略引擎失败"),
        );
        let store = Arc::new(SessionApprovalStore::new());
        let _rb = store.insert_grant(
            "s1",
            ws_str,
            super::SessionAlwaysGrant::TerminalCommands {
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
            let call = make_call("s1", "terminal_exec", json!({ "command": group_bypass }));
            let eval = engine.evaluate(&call);
            assert!(
                !store.matches_for_platform("s1", ws_str, &call, &eval, true),
                "Windows 必须拦截外层命令组/转义绕过 `{group_bypass}`"
            );
            assert!(
                !store.matches_for_platform("s1", ws_str, &call, &eval, false),
                "POSIX 必须拦截外层命令组/转义绕过 `{group_bypass}`"
            );
            // 即使人为对 `(git status) > .env` 调用 always 升级，也绝不得拆出 GitStatus 前缀。
            if let Ok(super::SessionAlwaysGrant::TerminalCommands {
                prefixes,
                exact_commands,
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
            let call = make_call("s1", "terminal_exec", json!({ "command": win_bypass }));
            let eval = engine.evaluate(&call);
            assert!(
                !store.matches_for_platform("s1", ws_str, &call, &eval, true),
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
            let call = make_call("s1", "terminal_exec", json!({ "command": safe_cmd }));
            let eval = engine.evaluate(&call);
            assert!(
                store.matches_for_platform("s1", ws_str, &call, &eval, true),
                "Windows 合法命令 `{safe_cmd}` 应命中始终允许"
            );
            assert!(
                store.matches_for_platform("s1", ws_str, &call, &eval, false),
                "POSIX 合法命令 `{safe_cmd}` 应命中始终允许"
            );
        }

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn fs_path_tool_specs_covers_all_builtin_file_tools_and_denies_missing_path() {
        let specs = super::fs_path_tool_specs();
        let expected_names = [
            super::TOOL_FILE_READ,
            super::TOOL_FILE_WRITE,
            super::TOOL_FILE_EDIT,
            super::TOOL_FILE_LIST,
        ];
        assert_eq!(specs.len(), 4);
        for (spec, expected_name) in specs.iter().zip(expected_names.iter()) {
            assert_eq!(spec.tool_name, *expected_name);
            assert_eq!(spec.required_path_keys, vec!["path".to_owned()]);
            assert!(spec.optional_path_keys.is_empty());
        }

        let ws = temp_workspace("fs-specs");
        let ws_str = ws.to_str().expect("UTF-8 路径");
        let engine = ApprovalPolicyEngine::new(build_default_policy_config(ws_str, &[]))
            .expect("策略引擎初始化失败");
        let eval = engine.evaluate(&make_call("s1", super::TOOL_FILE_LIST, json!({})));
        assert!(
            matches!(eval.decision, ToolHookDecision::Deny { .. }),
            "file_list 缺少必需 path 字段时必须硬拒绝 Deny，实际：{:?}",
            eval.decision
        );

        let _ = fs::remove_dir_all(&ws);
    }
}
