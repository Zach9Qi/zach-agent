//! 命令组解包、程序名归一化、包装器剥离与内联脚本提取。

use crate::ShellSyntax;
use crate::lexer::{
    RedirectionTokenKind, classify_redirection_token, is_only_shell_redirections,
    is_posix_line_comment_start, is_ps_double_quote, is_ps_single_quote, strip_leading_bangs,
    unwrap_powershell_outer_group,
};
use crate::powershell_baseline::{extract_iex_inline_script, normalize_dash_flag};

pub(crate) struct EffectiveCommand<'a> {
    pub(crate) program: Option<String>,
    pub(crate) args: &'a [String],
    pub(crate) extra_scripts: Vec<String>,
}

pub(crate) fn unwrap_outer_command_group_for(s: &str, syntax: ShellSyntax) -> Option<(&str, &str)> {
    match syntax {
        ShellSyntax::Posix => unwrap_outer_command_group(s),
        ShellSyntax::PowerShell => unwrap_powershell_outer_group(s),
    }
}

/// 检测整段文本是否由外层配对的子壳 `(...)` 或花括号命令组 `{ ... }` 构成
/// （允许附带前导 `!` 以及闭合符后跟随合法 shell 重定向如 `2>&1`、`>/dev/null`），
/// 若是则返回 `(内部脚本文本, 闭合符后的尾部重定向文本)`。
pub(crate) fn unwrap_outer_command_group(s: &str) -> Option<(&str, &str)> {
    let trimmed = strip_leading_bangs(s).trim_end();
    if trimmed.len() < 2 {
        return None;
    }
    let (open, close, require_group_body) = match trimmed.as_bytes()[0] {
        b'(' => ('(', ')', false),
        b'{' => ('{', '}', true),
        _ => return None,
    };

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let plain: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let mut i = 1usize;
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;

    while i < chars.len() {
        let (byte_pos, ch) = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if ch == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if ch == '`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        if is_posix_line_comment_start(&plain, i) {
            while i < plain.len() && !matches!(plain[i], '\n' | '\r') {
                i += 1;
            }
            continue;
        }
        if ch == '$' && i + 1 < chars.len() && chars[i + 1].1 == '\'' {
            i += 2;
            while i < chars.len() {
                let (_, c) = chars[i];
                if c == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                i += 1;
                if c == '\'' {
                    break;
                }
            }
            continue;
        }
        if ch == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            i += 1;
            continue;
        }
        if ch == '`' {
            in_backtick = true;
            i += 1;
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                let inner = &trimmed[1..byte_pos];
                let trailing = trimmed[byte_pos + close.len_utf8()..].trim();
                if require_group_body {
                    // 花括号命令组首字符须为空白/换行，或内部含空白/`;`/`|`/`&`/`\n`
                    let starts_with_ws = inner.chars().next().is_some_and(char::is_whitespace);
                    let has_cmd_sep = inner
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '\n'));
                    if !(starts_with_ws || has_cmd_sep) {
                        return None;
                    }
                }
                // 仅当尾部为空或全部为合法重定向时才解包（排除 `(a) && (b)` 或普通拼接语法）
                if trailing.is_empty() || is_only_shell_redirections(trailing) {
                    return Some((inner.trim(), trailing));
                }
                return None;
            }
        }
        i += 1;
    }

    None
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_windows_backslash_command_path(token: &str) -> bool {
    if !token.contains('\\') {
        return false;
    }
    let bytes = token.as_bytes();
    let has_drive_backslash =
        token.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if has_drive_backslash
        || token.starts_with(r"\\")
        || token.starts_with(r".\")
        || token.starts_with(r"..\")
    {
        return true;
    }
    let lower = token.to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".com", ".ps1"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// 按目标 `ShellSyntax` 归一化可执行程序名：
/// - PowerShell 下反斜杠 `\` 永不为转义符（支持 `Microsoft.PowerShell.Management\Remove-Item`、`Storage\Format-Volume` 模块限定名与 Windows 路径），一律按 `\` 或 `/` 取末段再剥离反引号；
/// - POSIX 下保留路径末段抽取与反斜杠去混淆（阻止 `/bin/r\m`、`r\m` 绕过）；
/// - 统一剥离 `.exe`/`.cmd`/`.bat`/`.com` 后缀并转 ASCII 小写。
pub(crate) fn normalize_program_name_for(token: &str, syntax: ShellSyntax) -> String {
    let raw_name = if token.contains('/') {
        let tail = token.rsplit('/').next().unwrap_or(token);
        if syntax == ShellSyntax::PowerShell {
            tail.rsplit('\\').next().unwrap_or(tail).replace('`', "")
        } else {
            tail.replace(['\\', '`'], "")
        }
    } else if (syntax == ShellSyntax::PowerShell && token.contains('\\'))
        || is_windows_backslash_command_path(token)
    {
        token.rsplit('\\').next().unwrap_or(token).replace('`', "")
    } else {
        token.replace(['\\', '`'], "")
    };

    let lower = raw_name.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stripped) = lower.strip_suffix(suffix)
            && !stripped.is_empty()
        {
            return stripped.to_owned();
        }
    }
    lower
}

/// 按 POSIX 壳层单字符转义语义剥离单个反斜杠（`\-` -> `-`，`\\` -> `\`）。
pub(crate) fn unescape_posix_shell_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 剥离首尾空白及最外层成对单引号或双引号（含 PowerShell Unicode 智能引号族）。
pub(crate) fn strip_matching_outer_quotes(s: &str) -> &str {
    let trimmed = s.trim();
    let mut chars = trimmed.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else {
        return trimmed;
    };
    if (is_ps_double_quote(first) && is_ps_double_quote(last))
        || (is_ps_single_quote(first) && is_ps_single_quote(last))
    {
        &trimmed[first.len_utf8()..trimmed.len() - last.len_utf8()]
    } else {
        trimmed
    }
}

/// 归一化 POSIX 选项词元，剥离前导与内部单字符反斜杠混淆（如 `\-R`、`\-\-reference=ref.txt`、`\-c`、`\+O`）。
///
/// 若词元含 `=` 或 `:`，仅对首个分隔符左侧的选项名执行反斜杠去混淆并保留右侧路径/值原文；
/// 仅当归一化结果以 `-` 或 `+` 开头时返回 `Some(...)`，防止将 Windows 路径误判为选项。
pub(crate) fn normalize_posix_flag_token(arg: &str) -> Option<String> {
    if !arg.contains('\\') {
        return (arg.starts_with('-') || arg.starts_with('+')).then(|| arg.to_owned());
    }
    if let Some(sep_idx) = arg.find(['=', ':']) {
        let (lhs, rest) = arg.split_at(sep_idx);
        let clean_lhs = unescape_posix_shell_chars(lhs);
        if clean_lhs.starts_with('-') || clean_lhs.starts_with('+') {
            return Some(format!("{clean_lhs}{rest}"));
        }
        return None;
    }
    let clean = unescape_posix_shell_chars(arg);
    (clean.starts_with('-') || clean.starts_with('+')).then_some(clean)
}

/// 仅接受以 `-` 开头的 POSIX 选项词元（含反斜杠去混淆，如 `\-rf`、`\-\-recursive`、`\-S`）。
pub(crate) fn normalize_posix_dash_flag(arg: &str) -> Option<String> {
    normalize_posix_flag_token(arg).filter(|clean| clean.starts_with('-'))
}

fn skip_env_wrapper(tokens: &[String], idx: &mut usize, extra_scripts: &mut Vec<String>) {
    *idx += 1;
    while *idx < tokens.len() {
        let raw_arg = tokens[*idx].as_str();
        if is_env_assignment(raw_arg) {
            *idx += 1;
            continue;
        }
        let Some(flag) = normalize_posix_dash_flag(raw_arg) else {
            break;
        };
        if flag == "-" {
            break;
        }
        if flag == "--" {
            *idx += 1;
            break;
        }
        if let Some(script) = flag
            .strip_prefix("--split-string=")
            .or_else(|| flag.strip_prefix("-S").filter(|s| !s.is_empty()))
        {
            extra_scripts.push(script.to_owned());
            *idx += 1;
            continue;
        }
        if flag == "-S" || flag == "--split-string" {
            *idx += 1;
            if *idx < tokens.len() {
                extra_scripts.push(tokens[*idx].clone());
                *idx += 1;
            }
            continue;
        }
        // 消费带值选项：-u/--unset、-C/--chdir、-P
        if matches!(flag.as_str(), "-u" | "--unset" | "-C" | "--chdir" | "-P") {
            *idx += 1;
            if *idx < tokens.len() {
                *idx += 1;
            }
            continue;
        }
        *idx += 1;
    }
}

fn skip_wrapper_flags(tokens: &[String], idx: &mut usize, value_flags: &[&str]) {
    *idx += 1;
    while *idx < tokens.len() {
        let Some(flag) = normalize_posix_dash_flag(&tokens[*idx]) else {
            break;
        };
        *idx += 1;
        if flag == "--" {
            break;
        }
        if value_flags.contains(&flag.as_str()) && *idx < tokens.len() {
            *idx += 1;
        }
    }
}

/// 剥离前导环境变量赋值、PowerShell 调用/点源符（`&`/`.`）与常见命令包装器（`env`/`command`/`nohup`/`time`/`nice`/`timeout`/`stdbuf`/`exec`/`xargs`），
/// 正确消费其带值选项，并收集 `env -S` 携带的额外内联脚本。
pub(crate) fn extract_effective_command_for(
    tokens: &[String],
    syntax: ShellSyntax,
) -> EffectiveCommand<'_> {
    let mut idx = 0usize;
    let mut extra_scripts = Vec::new();

    while idx < tokens.len() {
        let tok = &tokens[idx];
        if syntax == ShellSyntax::PowerShell {
            if tok == "&" || (tok == "." && idx + 1 < tokens.len()) {
                idx += 1;
                continue;
            }
            if tok.starts_with('$')
                && tok.len() > 1
                && tokens.get(idx + 1).is_some_and(|next| next == "=")
                && idx + 2 < tokens.len()
            {
                idx += 2;
                continue;
            }
        }
        // 剥离前导 POSIX 逻辑取反符 `!`（如 `! rm -rf /`、`! curl ... | sh`）与环境变量赋值
        if tok == "!" || is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        // 剥离命令前导重定向（如 `>/dev/null rm -rf /`、`2>&1 rm -rf /`）
        match classify_redirection_token(tok) {
            RedirectionTokenKind::SelfContained => {
                idx += 1;
                continue;
            }
            RedirectionTokenKind::NeedsTarget => {
                idx += 2;
                continue;
            }
            RedirectionTokenKind::NotRedirection => {}
        }
        let prog = normalize_program_name_for(tok, syntax);
        match prog.as_str() {
            "env" => skip_env_wrapper(tokens, &mut idx, &mut extra_scripts),
            "command" | "builtin" | "nohup" | "time" => skip_wrapper_flags(tokens, &mut idx, &[]),
            "exec" => skip_wrapper_flags(tokens, &mut idx, &["-a"]),
            "nice" => skip_wrapper_flags(tokens, &mut idx, &["-n", "--adjustment"]),
            "timeout" => {
                skip_wrapper_flags(tokens, &mut idx, &["-s", "--signal", "-k", "--kill-after"]);
                // `timeout` 第一个非选项位置参数为 DURATION（如 `5`、`10s`、`0.5m`）
                if idx < tokens.len() {
                    idx += 1;
                }
            }
            "stdbuf" => skip_wrapper_flags(
                tokens,
                &mut idx,
                &["-i", "-o", "-e", "--input", "--output", "--error"],
            ),
            "xargs" => skip_wrapper_flags(
                tokens,
                &mut idx,
                &["-n", "-I", "-L", "-P", "-d", "-E", "-s", "-a"],
            ),
            _ => {
                return EffectiveCommand {
                    program: Some(prog),
                    args: &tokens[idx + 1..],
                    extra_scripts,
                };
            }
        }
    }

    EffectiveCommand {
        program: None,
        args: &[],
        extra_scripts,
    }
}

/// 提取 `sh -c "..."`、`bash -c -- "..."`、`cmd /c "..."`、`powershell -Command:...` 与 `iex "..."` 内联脚本，
/// 并返回该子脚本应采用的真实目标 `ShellSyntax`。
pub(crate) fn extract_shell_inline_script(
    prog: &str,
    args: &[String],
    current_syntax: ShellSyntax,
) -> Option<(String, ShellSyntax)> {
    match prog {
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" => {
            extract_posix_shell_inline_script(args).map(|s| (s, ShellSyntax::Posix))
        }
        "cmd" => extract_cmd_inline_script(args).map(|s| (s, current_syntax)),
        "powershell" | "pwsh" => {
            extract_powershell_inline_script(args).map(|s| (s, ShellSyntax::PowerShell))
        }
        "iex" | "invoke-expression" => {
            extract_iex_inline_script(args).map(|s| (s, ShellSyntax::PowerShell))
        }
        _ => None,
    }
}

fn extract_posix_shell_inline_script(args: &[String]) -> Option<String> {
    // 按 POSIX sh 语义：`-c` 是开关标志，其对应脚本为跳过后续选项及 `--` 后的第一个位置参数。
    let mut saw_c = false;
    let mut after_double_dash = false;
    let mut i = 0usize;
    while i < args.len() {
        let raw_arg = args[i].as_str();
        if after_double_dash {
            return saw_c.then(|| raw_arg.to_owned());
        }
        let Some(flag) = normalize_posix_flag_token(raw_arg) else {
            return saw_c.then(|| raw_arg.to_owned());
        };
        if flag == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if matches!(
            flag.as_str(),
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
        ) {
            // `-o`/`+o`（set）、`-O`/`+O`（bash shopt）与 `--rcfile`/`--init-file` 消费 1 个选项值
            i += 2;
            continue;
        }
        if flag == "-c" {
            saw_c = true;
            i += 1;
            continue;
        }
        if flag.starts_with('-') && !flag.starts_with("--") && flag.len() > 2 {
            if let Some(pos) = flag[1..].find('c') {
                let after_c = &flag[1 + pos + 1..];
                // 支持 `-c"rm -rf /"` 无空格紧贴内联脚本，同时兼容 `-ce` / `-lc` 等组合短标志
                if pos == 0 && (after_c.contains(' ') || after_c.contains('/')) {
                    return Some(after_c.to_owned());
                }
                saw_c = true;
            }
            // 组合短选项以 `o` 或 `O` 结尾时（如 `-eO extglob`）消费后续 1 个选项名
            if flag.ends_with('o') || flag.ends_with('O') {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if flag.starts_with('+') && flag.len() > 2 && (flag.ends_with('o') || flag.ends_with('O')) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

fn extract_cmd_inline_script(args: &[String]) -> Option<String> {
    for (i, arg) in args.iter().enumerate() {
        let lower = arg.to_ascii_lowercase();
        if lower == "/c" || lower == "/k" {
            let rest = &args[i + 1..];
            if !rest.is_empty() {
                return Some(rest.join(" "));
            }
        } else if (lower.starts_with("/c") || lower.starts_with("/k")) && arg.len() > 2 {
            let mut parts = vec![arg[2..].to_owned()];
            parts.extend(args[i + 1..].iter().cloned());
            return Some(parts.join(" "));
        }
    }
    None
}

fn is_powershell_version_value(token: &str) -> bool {
    !token.is_empty()
        && token.as_bytes()[0].is_ascii_digit()
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-'))
}

fn is_powershell_command_flag(opt_name: &str) -> bool {
    opt_name == "cwa"
        || (!opt_name.is_empty() && "command".starts_with(opt_name))
        || (opt_name.len() >= 8 && "commandwithargs".starts_with(opt_name))
}

fn is_powershell_non_inline_terminal_flag(opt_name: &str) -> bool {
    opt_name == "?"
        || opt_name == "e"
        || opt_name == "ec"
        || (!opt_name.is_empty() && "file".starts_with(opt_name))
        || (!opt_name.is_empty() && "help".starts_with(opt_name))
        || (opt_name.len() >= 2 && "encodedcommand".starts_with(opt_name))
}

fn is_powershell_value_flag(opt_name: &str) -> bool {
    matches!(opt_name, "ep" | "w" | "wd" | "if" | "of" | "ea")
        || (!opt_name.is_empty() && "outputformat".starts_with(opt_name))
        || (opt_name.len() >= 2
            && ("executionpolicy".starts_with(opt_name)
                || "windowstyle".starts_with(opt_name)
                || "workingdirectory".starts_with(opt_name)
                || "inputformat".starts_with(opt_name)
                || "custompipename".starts_with(opt_name)
                || "settingsfile".starts_with(opt_name)
                || "psconsolefile".starts_with(opt_name)))
        || (opt_name.len() >= 4
            && ("configurationname".starts_with(opt_name)
                || "configurationfile".starts_with(opt_name)))
        || (opt_name.len() >= 8 && "encodedarguments".starts_with(opt_name))
}

fn is_powershell_switch_flag(opt_name: &str) -> bool {
    matches!(opt_name, "sta" | "mta" | "i" | "sshs")
        || (!opt_name.is_empty() && "login".starts_with(opt_name))
        || (opt_name.len() >= 3
            && ("noprofile".starts_with(opt_name)
                || "nologo".starts_with(opt_name)
                || "noninteractive".starts_with(opt_name)
                || "noexit".starts_with(opt_name)
                || "interactive".starts_with(opt_name)
                || "importsystemmodules".starts_with(opt_name)
                || "sshservermode".starts_with(opt_name)
                || "removeworkingdirectorytrailingcharacter".starts_with(opt_name)))
        || (opt_name.len() >= 10 && "noprofileloadtime".starts_with(opt_name))
}

fn join_powershell_command_tail(inline_val: Option<&str>, rest: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(val) = inline_val {
        let unquoted = strip_matching_outer_quotes(val);
        if !unquoted.is_empty() {
            parts.push(unquoted.to_owned());
        }
    }
    parts.extend(rest.iter().cloned());
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn extract_powershell_inline_script(args: &[String]) -> Option<String> {
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-" {
            return None;
        }
        let dash_norm = normalize_dash_flag(arg);
        let slash_norm = if dash_norm.is_none() && arg.starts_with('/') {
            Some(arg.replace('`', ""))
        } else {
            None
        };
        let effective = dash_norm.as_deref().or(slash_norm.as_deref());
        if let Some(eff) = effective {
            if eff.eq_ignore_ascii_case("--help") || eff.eq_ignore_ascii_case("--version") {
                return None;
            }
            if let Some(rest_raw) = eff.strip_prefix('-').or_else(|| eff.strip_prefix('/')) {
                let (opt_raw, inline_val) = match rest_raw.split_once(':') {
                    Some((k, v)) => (k, Some(v)),
                    None => (rest_raw, None),
                };
                let opt_name = opt_raw.to_ascii_lowercase();
                if is_powershell_command_flag(&opt_name) {
                    return join_powershell_command_tail(inline_val, &args[i + 1..]);
                }
                if is_powershell_non_inline_terminal_flag(&opt_name) {
                    return None;
                }
                if is_powershell_value_flag(&opt_name) {
                    i += if inline_val.is_some() { 1 } else { 2 };
                    continue;
                }
                if !opt_name.is_empty() && "version".starts_with(opt_name.as_str()) {
                    if inline_val.is_none()
                        && args
                            .get(i + 1)
                            .is_some_and(|next| is_powershell_version_value(next))
                    {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if is_powershell_switch_flag(&opt_name) {
                    i += 1;
                    continue;
                }
            }
        }
        return Some(args[i..].join(" "));
    }
    None
}
