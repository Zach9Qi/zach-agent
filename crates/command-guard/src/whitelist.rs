//! 按当前 Shell 语法执行的保守单命令安全前缀抽取、二次复检匹配与内置只读白名单。

use crate::analyze_internal;
use crate::lexer::{split_pipeline_segments, split_statements_and_extract_subs};

/// 真正执行命令的 Shell 语法族，决定引号、重定向、分号与转义复检规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellSyntax {
    /// POSIX sh 语法（`/bin/sh`、bash、zsh、Git Bash）。
    Posix,
    /// PowerShell 语法（PowerShell 7 与 Windows PowerShell 5.1）。
    PowerShell,
}

const SUBCOMMAND_TOOLS: &[&str] = &[
    "git", "cargo", "bun", "npm", "pnpm", "yarn", "uv", "pip", "docker", "kubectl", "gh", "go",
    "dotnet", "rustup",
];

const FORBIDDEN_PREFIX_TOOLS: &[&str] = &[
    // Shells & interpreters
    "sh",
    "bash",
    "zsh",
    "dash",
    "ash",
    "ksh",
    "fish",
    "csh",
    "tcsh",
    "pwsh",
    "powershell",
    "cmd",
    "python",
    "python2",
    "python3",
    "node",
    "nodejs",
    "deno",
    "ruby",
    "perl",
    "php",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "sed",
    "lua",
    "tclsh",
    "wish",
    "iex",
    "invoke-expression",
    "eval",
    "source",
    // Runners & indirect launchers
    "npx",
    "bunx",
    "pnpx",
    "pipx",
    "uvx",
    "env",
    "xargs",
    "find",
    "exec",
    "nohup",
    "timeout",
    "watch",
    "nice",
    "stdbuf",
    "strace",
    "ltrace",
    "sudo",
    "su",
    "doas",
    "runas",
    "pkexec",
    "gsudo",
    "start-process",
    "invoke-command",
    "icm",
    // Permission / deletion / move / disk / download tools
    "chmod",
    "chown",
    "chgrp",
    "icacls",
    "takeown",
    "cacls",
    "rm",
    "unlink",
    "shred",
    "del",
    "erase",
    "rd",
    "rmdir",
    "remove-item",
    "ri",
    "mv",
    "move-item",
    "mi",
    "move",
    "dd",
    "mkfs",
    "fdisk",
    "parted",
    "diskpart",
    "format",
    "curl",
    "wget",
    "iwr",
    "invoke-webrequest",
    "irm",
    "invoke-restmethod",
    "fetch",
    "bitsadmin",
    "certutil",
];

/// 按真实 Shell 语法检查原始命令是否包含未加引号的元字符、管道/语句分隔符、重定向、通配符或引号分歧；返回 `true` 表示不安全。
#[must_use]
pub fn has_unquoted_redirection_or_wildcard_for(raw: &str, syntax: ShellSyntax) -> bool {
    match syntax {
        ShellSyntax::Posix => has_posix_unsafe_syntax(raw),
        ShellSyntax::PowerShell => !is_powershell_conservative_safe(raw),
    }
}

fn has_posix_unsafe_syntax(raw: &str) -> bool {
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
            if ch == '\\' && matches!(chars.get(i + 1), Some('\\' | '"' | '$')) {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '`' || ch == '$' {
                return true;
            }
            i += 1;
            continue;
        }

        if ch == '\\' {
            match chars.get(i + 1) {
                Some('"' | '\'') | None => return true,
                Some(_) => {}
            }
            i += 1;
            continue;
        }
        let at_word_start = i == 0 || matches!(chars[i - 1], ' ' | '\t');
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            ';' | '&' | '|' | '>' | '<' | '*' | '?' | '[' | ']' | '(' | ')' | '{' | '}' | '`'
            | '$' | '\n' | '\r' => {
                return true;
            }
            '~' if at_word_start || (i > 0 && matches!(chars[i - 1], '=' | ':')) => return true,
            '#' if at_word_start => return true,
            _ => {}
        }
        i += 1;
    }

    in_single || in_double
}

const fn is_powershell_bare_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            ' ' | '\t' | '-' | '_' | '.' | '/' | ':' | '=' | '+' | '~'
        )
}

const fn is_powershell_backslash_successor(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')
}

const fn is_printable_ascii(ch: char) -> bool {
    matches!(ch, ' '..='~')
}

fn is_powershell_conservative_safe(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut token_start: Option<char> = None;
    let mut token_is_single_dash = false;

    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' {
            token_start = None;
            token_is_single_dash = false;
            i += 1;
            continue;
        }
        if token_start.is_none() {
            token_start = Some(ch);
            token_is_single_dash = ch == '-' && chars.get(i + 1) != Some(&'-');
        }
        let in_dash_token = token_start == Some('-');

        match ch {
            '\'' | '"' => {
                if token_is_single_dash {
                    return false;
                }
                let quote = ch;
                let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == quote) else {
                    return false;
                };
                let close = i + 1 + close_rel;
                if close == i + 1 {
                    return false;
                }
                let inner_ok = chars[i + 1..close].iter().all(|&c| {
                    is_printable_ascii(c)
                        && c != '"'
                        && c != '\\'
                        && !(quote == '"' && matches!(c, '`' | '$'))
                });
                if !inner_ok {
                    return false;
                }
                let quoted_dash_token = token_start == Some(quote) && chars[i + 1] == '-';
                if (in_dash_token || quoted_dash_token) && chars[i + 1..close].contains(&'.') {
                    return false;
                }
                if chars
                    .get(close + 1)
                    .is_some_and(|&next| next != ' ' && next != '\t')
                {
                    return false;
                }
                i = close + 1;
            }
            '\\' => {
                if !chars
                    .get(i + 1)
                    .is_some_and(|&next| is_powershell_backslash_successor(next))
                {
                    return false;
                }
                i += 1;
            }
            '.' if in_dash_token => return false,
            ':' if in_dash_token
                && chars
                    .get(i + 1)
                    .is_none_or(|&next| matches!(next, ' ' | '\t' | '\'' | '"')) =>
            {
                return false;
            }
            c if is_powershell_bare_char(c) => i += 1,
            _ => return false,
        }
    }

    true
}

fn starts_with_bare_token(raw: &str, token: &str) -> bool {
    let trimmed = raw.trim_start();
    match trimmed.strip_prefix(token) {
        Some(rest) => rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace),
        None => false,
    }
}

fn is_valid_bare_command_word(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('-')
        && !word.starts_with('.')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn normalize_program_base(raw_prog: &str) -> String {
    let lower = raw_prog.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

fn is_forbidden_prefix_program(prog_base: &str) -> bool {
    FORBIDDEN_PREFIX_TOOLS.contains(&prog_base) || prog_base.starts_with("mkfs.")
}

fn is_flag_or_value(arg: &str, flag: &str) -> bool {
    arg == flag || arg.starts_with(&format!("{flag}="))
}

fn has_dangerous_tool_args(prog_base: &str, args: &[String]) -> bool {
    match prog_base {
        "git" => args.iter().any(|arg| {
            arg == "-c"
                || arg.starts_with("-c=")
                || (arg.starts_with("-c") && arg.contains('='))
                || arg == "-C"
                || (arg.starts_with("-C")
                    && arg.len() > 2
                    && !arg[2..].chars().all(|c| c.is_ascii_digit()))
                || is_flag_or_value(arg, "--git-dir")
                || is_flag_or_value(arg, "--work-tree")
                || is_flag_or_value(arg, "--ext-diff")
                || is_flag_or_value(arg, "--output")
                || is_flag_or_value(arg, "--no-index")
                || is_flag_or_value(arg, "--exec-path")
        }),
        "cargo" => args.iter().any(|arg| {
            is_flag_or_value(arg, "--config")
                || is_flag_or_value(arg, "--manifest-path")
                || arg == "-Z"
                || arg.starts_with("-Z")
        }),
        "bun" | "npm" | "pnpm" => args.iter().any(|arg| {
            is_flag_or_value(arg, "--preload")
                || arg == "-r"
                || arg.starts_with("-r=")
                || (arg.starts_with("-r") && arg.len() > 2)
                || is_flag_or_value(arg, "--config")
                || arg == "-c"
                || arg.starts_with("-c=")
                || (arg.starts_with("-c") && arg.len() > 2)
                || is_flag_or_value(arg, "--cwd")
                || is_flag_or_value(arg, "--eval")
                || arg == "-e"
                || arg.starts_with("-e=")
                || (arg.starts_with("-e") && arg.len() > 2)
        }),
        _ => false,
    }
}

struct SafeSingleCommand {
    prog_base: String,
    tokens: Vec<String>,
}

fn parse_safe_single_command(raw: &str, syntax: ShellSyntax) -> Option<SafeSingleCommand> {
    if raw.trim().is_empty() {
        return None;
    }
    if has_unquoted_redirection_or_wildcard_for(raw, syntax) {
        return None;
    }

    let report = analyze_internal(raw);
    if report.has_high_risk()
        || !report.parse_issues.is_empty()
        || report.simple_commands.len() != 1
    {
        return None;
    }

    let split = split_statements_and_extract_subs(raw);
    if !split.parse_issues.is_empty()
        || !split.subcommands.is_empty()
        || split.statements.len() != 1
    {
        return None;
    }
    let pipe_segments = split_pipeline_segments(&split.statements[0]);
    if pipe_segments.len() != 1 {
        return None;
    }

    let simple = report.simple_commands.into_iter().next()?;
    let first = simple.tokens.first()?;
    if !starts_with_bare_token(raw, first) || !is_valid_bare_command_word(first) {
        return None;
    }
    let prog_base = normalize_program_base(first);
    if has_dangerous_tool_args(&prog_base, &simple.tokens[1..]) {
        return None;
    }

    Some(SafeSingleCommand {
        prog_base,
        tokens: simple.tokens,
    })
}

/// 从单条安全简单命令中保守抽取可记住前缀：
/// 子命令型工具（`git`/`cargo`/`bun`/`npm`/`pnpm`/`yarn`/`uv`/`pip`/`docker`/`kubectl`/`gh`/`go`/`dotnet`/`rustup`）取 2 段 `[program, subcommand]`，其余允许工具取 1 段 `[program]`；
/// 任何复合命令、元字符/重定向/通配符、禁用解释器/包装器/运行器或高危参数均返回 `None`。
#[must_use]
pub fn extract_safe_command_prefix(raw: &str, syntax: ShellSyntax) -> Option<Vec<String>> {
    let parsed = parse_safe_single_command(raw, syntax)?;
    if is_forbidden_prefix_program(&parsed.prog_base) {
        return None;
    }
    if SUBCOMMAND_TOOLS.contains(&parsed.prog_base.as_str()) {
        let sub = parsed.tokens.get(1)?;
        if !is_valid_bare_command_word(sub) {
            return None;
        }
        return Some(vec![parsed.prog_base, sub.clone()]);
    }
    Some(vec![parsed.prog_base])
}

/// 在第 5 步重放核验一条已记住的 `prefix`：
/// 按当前 Shell 语法与危险参数黑名单重新从 `raw` 抽取实际前缀并比对，确保 `rm`/`bash`/`-c`/元字符拼接无法绕过。
#[must_use]
pub fn matches_remembered_command_prefix(
    raw: &str,
    syntax: ShellSyntax,
    stored_prefix: &[String],
) -> bool {
    if stored_prefix.is_empty() {
        return false;
    }
    let Some(actual_prefix) = extract_safe_command_prefix(raw, syntax) else {
        return false;
    };
    actual_prefix == stored_prefix
}

/// 判断命令是否命中内置保守只读白名单：`git status`、`git diff`、`git log`、`git branch`（严格只读查询）、`ls`、`pwd`。
///
/// 与安全前缀匹配一样要求单条安全简单命令且未携带任何禁用高危参数或修改分支参数（如 `-d`/`-D`/`-m`/`-M`/`-c`/`-C`/`-f`/新建分支名）。
#[must_use]
pub fn is_builtin_read_only_command(raw: &str, syntax: ShellSyntax) -> bool {
    let Some(parsed) = parse_safe_single_command(raw, syntax) else {
        return false;
    };
    match parsed.prog_base.as_str() {
        "ls" => true,
        "pwd" => parsed.tokens[1..].iter().all(|a| a == "-L" || a == "-P"),
        "git" => match parsed.tokens.get(1).map(String::as_str) {
            Some("status" | "diff" | "log") => true,
            Some("branch") => parsed.tokens[2..].iter().all(|arg| {
                matches!(
                    arg.as_str(),
                    "--list"
                        | "-a"
                        | "--all"
                        | "-r"
                        | "--remotes"
                        | "-v"
                        | "-vv"
                        | "--verbose"
                        | "--show-current"
                        | "-q"
                        | "--quiet"
                        | "--no-color"
                        | "--no-column"
                )
            }),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests;
