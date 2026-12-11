//! 按 shell 语法（ADR-0022 第 4 节）的重定向/通配符/引号分歧词法复检与 ADR-0012 第 4 节受控安全前缀白名单。

use crate::SimpleCommand;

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

/// 真正执行命令的 shell 语法族（ADR-0022 第 4 节），决定引号/转义分歧复检规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellSyntax {
    /// POSIX sh 语法（`/bin/sh`、bash、zsh、Git Bash）。
    Posix,
    /// PowerShell 语法（PowerShell 7 与 Windows PowerShell 5.1）。
    PowerShell,
}

/// 按真正执行命令的 shell 语法检查原始命令或简单命令是否包含未加引号的重定向、通配符、命令组、
/// 命令替换或与 `CommandAnalyzer`（POSIX 语义）存在分歧的引号/转义语法；返回 `true` 表示不安全。
///
/// - `Posix`：引号外遇到 `>`、`<`、`*`、`?`、`[`、`]`、`(`、`)`、`{`、`}`、`` ` ``、`\n`、`\r`、`$(`、
///   `\"`、`\'` 或末尾悬空 `\` 一律判不安全；双引号内遇到 `` ` ``、`$(`、换行判不安全。
/// - `PowerShell`：按 ADR-0022 第 4 节的保守白名单判定（`is_powershell_conservative_safe`）。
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

        // --- 引号外 ---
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
            '>' | '<' | '*' | '?' | '[' | ']' | '(' | ')' | '{' | '}' | '`' | '$' | '\n' | '\r' => {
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

/// PowerShell 语法下的保守白名单判定（ADR-0022 第 4 节），返回 `true` 表示整条命令可参与安全前缀授权
/// 与持久化 `Allow` 命令规则匹配。规则同时防三层分歧：PowerShell 与 POSIX 词法器的分歧、
/// PowerShell 把 `-` 开头的参数记号在第一个 `.` 处切开、PowerShell 向原生程序传参时的 legacy 重新加引号。
///
/// - 引号外只允许 ASCII 字母数字、空格、制表符与 `- _ . / : = + ~`；`\` 只能出现在字母数字、`_`、`.`、`-` 之前；
/// - 单引号内只允许除 `'` `"` `\` 以外的可打印 ASCII，双引号内只允许除 `"` `` ` `` `$` `\` 以外的可打印 ASCII；
/// - 引号未闭合、空引号对（`''`/`""`，PowerShell 5.1 向原生程序传参时丢弃空参数）、闭合引号后紧跟非空白字符
///   （PowerShell 的 `''`/`""` 转义与以引号开头的参数在闭合处断开）一律判不安全；
/// - 以 `-` 开头的记号（含 `--`，以及以引号开头且内容以 `-` 开头的记号）不得含 `.`；
///   以 `-` 开头的裸记号末尾或引号前不得出现 `:`（防 PowerShell `ParameterToken` 带冒号吞并下一参数）；
///   单横线开头的记号不得含引号（防止参数名与值在引号处被拆开）。
fn is_powershell_conservative_safe(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    // 当前记号的首字符（引号外起始），用于参数记号规则。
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
                // 以引号开头、内容以 `-` 开头的记号在词法器眼里同样是参数记号，带点一律拒绝。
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
            // PowerShell 把以 `:` 结尾的 `-` 参数记号视为带冒号参数并吞并后续词元（如 `-n: 5` 拼成 `-n:5`）。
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

/// 按真正执行命令的 shell 语法将单条简单命令分类到 ADR-0012 第 4 节受控安全前缀白名单；
/// 任何未加引号重定向/通配符/命令组、shell 与词法器的引号分歧、禁用参数、包装器/环境变量前缀或白名单外命令均返回 `None`。
#[must_use]
pub fn classify_safe_command_prefix_for(
    cmd: &SimpleCommand,
    syntax: ShellSyntax,
) -> Option<SafeCommandPrefix> {
    if has_unquoted_redirection_or_wildcard_for(&cmd.raw, syntax) {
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

#[cfg(test)]
mod tests;
