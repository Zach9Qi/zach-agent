//! ADR-0009 内置 7 类高危命令拦截基线规则引擎（原始级、管道级与单命令级）。

use crate::unwrap::{
    extract_effective_command, normalize_posix_dash_flag, unescape_posix_shell_chars,
};
use crate::{HighRiskCategory, HighRiskMatch, SimpleCommand};

/// 统一的受保护 Unix 系统根目录表（由破坏性删除与权限/属主变更基线共用）。
const UNIX_PROTECTED_SYSTEM_DIRS: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/boot", "/lib", "/lib64", "/var", "/dev", "/proc", "/sys",
    "/root", "/home", "/system", "/windows",
];

/// 统一的受保护 Windows 盘符一级系统目录表（由破坏性删除与 ACL/所有权变更基线共用）。
const WINDOWS_PROTECTED_SYSTEM_DIRS: &[&str] =
    &["windows", "users", "program files", "program files (x86)"];

#[derive(Debug, Clone, Copy)]
pub(crate) struct PipelineStageRoles {
    pub(crate) is_downloader: bool,
    pub(crate) is_interpreter: bool,
    pub(crate) is_decoder: bool,
}

// --- 第 1 步：原始命令级基线（Fork 炸弹） ---

pub(crate) fn detect_fork_bomb(raw: &str) -> Option<HighRiskMatch> {
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(":(){:|:&};:") || compact.contains("%0|%0") {
        return Some(HighRiskMatch {
            category: HighRiskCategory::ForkBomb,
            snippet: raw.trim().to_owned(),
            reason: "检测到 Fork 炸弹特征，已触发内置高危命令拦截基线".to_owned(),
        });
    }

    // 扫描命令中每一处 `{ ... }`，避免前置花括号扩展（如 `echo {1,2} && bomb() { ... }`）遮蔽后续函数定义。
    for (open_byte, _) in raw.match_indices('{') {
        let Some(close_byte) = find_matching_brace_byte(raw, open_byte) else {
            continue;
        };
        let prefix = &raw[..open_byte];
        let stmt_start = prefix
            .rfind([';', '\n', '\r', '&', '|'])
            .map_or(0, |pos| pos + 1);
        let header = prefix[stmt_start..].trim();
        let body = &raw[open_byte + 1..close_byte];
        if let Some(name) = extract_function_name(header)
            && !name.is_empty()
            && body.contains('|')
            && body.contains('&')
            && count_identifier_occurrences(body, name) >= 2
        {
            return Some(HighRiskMatch {
                category: HighRiskCategory::ForkBomb,
                snippet: raw[stmt_start..=close_byte].trim().to_owned(),
                reason: format!("检测到自递归管道后台 Fork 炸弹函数 `{name}`"),
            });
        }
    }

    None
}

fn find_matching_brace_byte(raw: &str, open_byte: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for (rel, ch) in raw[open_byte..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => in_single = true,
            '"' => in_double = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_byte + rel);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_function_name(header: &str) -> Option<&str> {
    if let Some(prefix) = header.strip_suffix("()") {
        let candidate = prefix.split_whitespace().last()?;
        return Some(candidate);
    }
    let parts: Vec<&str> = header.split_whitespace().collect();
    if parts.len() >= 2 && parts[0].eq_ignore_ascii_case("function") {
        let name = parts[1].trim_end_matches("()");
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

fn count_identifier_occurrences(text: &str, ident: &str) -> usize {
    if ident.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut token = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == ':' {
            token.push(ch);
        } else {
            if token == ident {
                count += 1;
            }
            token.clear();
        }
    }
    if token == ident {
        count += 1;
    }
    count
}

// --- 第 2 步后半：管道级高危基线 ---

pub(crate) fn is_remote_downloader(cmd: &SimpleCommand) -> bool {
    let lower_raw = cmd.raw.to_ascii_lowercase();
    if lower_raw.contains("downloadstring")
        || lower_raw.contains("downloadfile")
        || lower_raw.contains("downloaddata")
        || lower_raw.contains("net.webclient")
    {
        return true;
    }
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    match prog {
        "curl" | "wget" | "iwr" | "invoke-webrequest" | "irm" | "invoke-restmethod" | "fetch"
        | "lynx" | "bitsadmin" => true,
        "certutil" => cmd
            .tokens
            .iter()
            .any(|t| t.eq_ignore_ascii_case("-urlcache") || t.eq_ignore_ascii_case("/urlcache")),
        _ => false,
    }
}

pub(crate) fn is_script_interpreter(cmd: &SimpleCommand) -> bool {
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    matches!(
        prog,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ash"
            | "ksh"
            | "fish"
            | "csh"
            | "tcsh"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "iex"
            | "invoke-expression"
            | "eval"
            | "python"
            | "python3"
            | "perl"
            | "ruby"
            | "node"
            | "php"
            | "osascript"
    )
}

pub(crate) fn is_stream_decoder(cmd: &SimpleCommand) -> bool {
    let Some(prog) = cmd.normalized_program.as_deref() else {
        return false;
    };
    match prog {
        "base64" => cmd.tokens.iter().any(|t| {
            normalize_posix_dash_flag(t).is_some_and(|flag| {
                flag == "-d"
                    || flag == "-D"
                    || flag == "--decode"
                    || (!flag.starts_with("--") && flag[1..].contains('d'))
            })
        }),
        "xxd" => cmd
            .tokens
            .iter()
            .any(|t| normalize_posix_dash_flag(t).as_deref() == Some("-r")),
        "openssl" => cmd
            .tokens
            .iter()
            .any(|t| normalize_posix_dash_flag(t).as_deref() == Some("-d")),
        _ => false,
    }
}

pub(crate) fn check_pipeline_baseline(
    stmt_raw: &str,
    stage_roles: &[PipelineStageRoles],
    cmds: &[SimpleCommand],
    matches: &mut Vec<HighRiskMatch>,
) {
    // 1. 跨管道远程脚本执行：下载器（含命令组） | ... | 解释器（含命令组）
    if stage_roles.len() >= 2 {
        let first_downloader = stage_roles.iter().position(|r| r.is_downloader);
        if let Some(dl_idx) = first_downloader
            && stage_roles[dl_idx + 1..].iter().any(|r| r.is_interpreter)
        {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::RemotePipeExecution,
                snippet: stmt_raw.to_owned(),
                reason: "禁止将远程下载内容通过管道直连解释器执行".to_owned(),
            });
        }

        // 2. 跨管道编码解码直连解释器：base64 -d | sh
        let first_decoder = stage_roles.iter().position(|r| r.is_decoder);
        if let Some(dec_idx) = first_decoder
            && stage_roles[dec_idx + 1..].iter().any(|r| r.is_interpreter)
        {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::EncodedScriptExecution,
                snippet: stmt_raw.to_owned(),
                reason: "禁止将编码解码输出直接通过管道送入解释器执行".to_owned(),
            });
        }
    }

    // 3. 单段内进程替换/括号直连远程下载执行，例如 `bash <(curl ...)`、`iex (irm ...)`
    for cmd in cmds {
        let Some(prog) = cmd.normalized_program.as_deref() else {
            continue;
        };
        let is_exec = is_script_interpreter(cmd) || prog == "source" || prog == ".";
        if !is_exec {
            continue;
        }
        let lower_raw = cmd.raw.to_ascii_lowercase();
        let has_inline_sub = lower_raw.contains("<(")
            || lower_raw.contains("$(")
            || lower_raw.contains('`')
            || ((prog == "iex" || prog == "invoke-expression") && lower_raw.contains('('));
        if has_inline_sub && contains_downloader_word(&lower_raw) {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::RemotePipeExecution,
                snippet: cmd.raw.clone(),
                reason: "禁止通过进程替换或子表达式直接执行远程脚本".to_owned(),
            });
        }
    }
}

fn contains_downloader_word(lower_text: &str) -> bool {
    if lower_text.contains("downloadstring")
        || lower_text.contains("downloadfile")
        || lower_text.contains("net.webclient")
    {
        return true;
    }
    const DOWNLOADERS: [&str; 8] = [
        "curl",
        "wget",
        "iwr",
        "invoke-webrequest",
        "irm",
        "invoke-restmethod",
        "fetch",
        "bitsadmin",
    ];
    let mut token = String::new();
    for ch in lower_text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            token.push(ch);
        } else if ch == '\\' {
            // 忽略单字符反斜杠混淆（如 `c\url`）
            continue;
        } else {
            if DOWNLOADERS.contains(&token.as_str()) {
                return true;
            }
            token.clear();
        }
    }
    DOWNLOADERS.contains(&token.as_str())
}

// --- 第 3 步：单命令高危基线 ---

pub(crate) fn check_single_command_baseline(cmd: &SimpleCommand, matches: &mut Vec<HighRiskMatch>) {
    // 裸设备重定向写入检测（例如 `> /dev/sda`、`> \\.\PhysicalDrive0`，排除 `/dev/null`）
    if let Some(dev_target) = detect_raw_device_redirection(&cmd.raw) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DiskFormatOrRawWrite,
            snippet: cmd.raw.clone(),
            reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
        });
    }

    let effective = extract_effective_command(&cmd.tokens);
    let Some(prog) = effective.program else {
        return;
    };
    let args = effective.args;

    match prog.as_str() {
        // 1. 破坏性递归删除
        "rm" => check_rm_command(&cmd.raw, args, matches),
        "del" | "erase" => check_windows_recursive_delete_command(
            &cmd.raw,
            args,
            "禁止使用 `del /s` 递归删除根盘符、家目录或跨工作区目录",
            matches,
        ),
        "rd" | "rmdir" => check_windows_recursive_delete_command(
            &cmd.raw,
            args,
            "禁止使用 `rd /s` 递归删除根盘符、家目录或上级目录",
            matches,
        ),
        "remove-item" | "ri" => check_powershell_remove_item(&cmd.raw, args, matches),

        // 2. 磁盘格式化、分区或裸设备写入
        p if p == "mkfs"
            || p.starts_with("mkfs.")
            || matches!(
                p,
                "mke2fs"
                    | "newfs"
                    | "fdisk"
                    | "sfdisk"
                    | "cfdisk"
                    | "parted"
                    | "gdisk"
                    | "diskpart"
            ) =>
        {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::DiskFormatOrRawWrite,
                snippet: cmd.raw.clone(),
                reason: format!("禁止执行磁盘格式化或分区命令 `{p}`"),
            });
        }
        "format" => {
            if is_windows_disk_format_args(args) {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::DiskFormatOrRawWrite,
                    snippet: cmd.raw.clone(),
                    reason: "禁止执行磁盘格式化命令 `format`".to_owned(),
                });
            }
        }
        "diskutil" => {
            if args.first().is_some_and(|sub| {
                let l = sub.to_ascii_lowercase();
                matches!(
                    l.as_str(),
                    "erasedisk" | "erasevolume" | "partitiondisk" | "zerodisk"
                )
            }) {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::DiskFormatOrRawWrite,
                    snippet: cmd.raw.clone(),
                    reason: "禁止执行破坏性磁盘擦除命令 `diskutil`".to_owned(),
                });
            }
        }
        "dd" => {
            if args.iter().any(|arg| is_dd_raw_device_output(arg)) {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::DiskFormatOrRawWrite,
                    snippet: cmd.raw.clone(),
                    reason: "禁止使用 `dd` 直接写入裸设备".to_owned(),
                });
            }
        }

        // 3. 系统关机与重启
        "shutdown" | "reboot" | "halt" | "poweroff" | "stop-computer" | "restart-computer" => {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::SystemPowerControl,
                snippet: cmd.raw.clone(),
                reason: format!("禁止执行系统关机或重启命令 `{prog}`"),
            });
        }
        "init" | "telinit" => {
            if args
                .iter()
                .find(|a| normalize_posix_dash_flag(a).is_none())
                .is_some_and(|level| level == "0" || level == "6")
            {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::SystemPowerControl,
                    snippet: cmd.raw.clone(),
                    reason: "禁止通过 `init 0/6` 关闭或重启系统".to_owned(),
                });
            }
        }
        "systemctl" => {
            if args
                .iter()
                .any(|a| matches!(a.as_str(), "poweroff" | "reboot" | "halt"))
            {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::SystemPowerControl,
                    snippet: cmd.raw.clone(),
                    reason: "禁止通过 `systemctl` 关机或重启系统".to_owned(),
                });
            }
        }

        // 4. 提权与系统根目录破坏性权限变更
        "sudo" | "su" | "doas" | "runas" | "pkexec" | "gsudo" => {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::PrivilegeEscalationOrRootPerm,
                snippet: cmd.raw.clone(),
                reason: format!("禁止执行提权命令 `{prog}`"),
            });
        }
        "chmod" => check_chmod_command(&cmd.raw, args, matches),
        "chown" => check_chown_command(&cmd.raw, args, matches),
        "icacls" | "takeown" => check_windows_perm_command(&cmd.raw, args, matches),

        // 5. 编码混淆脚本执行
        "powershell" | "pwsh" if has_powershell_encoded_command_flag(args) => {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::EncodedScriptExecution,
                snippet: cmd.raw.clone(),
                reason: "禁止使用 PowerShell `-EncodedCommand` 执行编码混淆脚本".to_owned(),
            });
        }

        _ => {}
    }
}

fn check_rm_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let mut recursive = false;
    let mut no_preserve_root = false;
    let mut positional_only = false;
    let mut targets: Vec<&str> = Vec::new();

    for arg in args {
        if !positional_only && let Some(clean) = normalize_posix_dash_flag(arg) {
            if clean == "--" {
                positional_only = true;
                continue;
            }
            if clean.starts_with("--") {
                let lower = clean.to_ascii_lowercase();
                if lower == "--recursive" {
                    recursive = true;
                } else if lower == "--no-preserve-root" {
                    no_preserve_root = true;
                }
                continue;
            }
            if clean.len() > 1 {
                // 兼容 PowerShell `rm -Recurse` 与 Unix 短标志 `-rf` / `-R`（含 `\-rf` 混淆）
                if clean.eq_ignore_ascii_case("-recurse")
                    || clean[1..].chars().any(|c| c == 'r' || c == 'R')
                {
                    recursive = true;
                }
                continue;
            }
        }
        targets.push(arg.as_str());
    }

    if no_preserve_root {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DestructiveDelete,
            snippet: raw.to_owned(),
            reason: "禁止携带 `--no-preserve-root` 执行删除命令".to_owned(),
        });
        return;
    }

    if recursive && targets.iter().any(|t| is_dangerous_delete_target(t)) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DestructiveDelete,
            snippet: raw.to_owned(),
            reason: "禁止递归删除根目录、盘符根目录、家目录或上级目录".to_owned(),
        });
    }
}

fn parse_windows_slash_switches(arg_lower: &str) -> Option<Vec<&str>> {
    if !arg_lower.starts_with('/') {
        return None;
    }
    let switches: Vec<&str> = arg_lower.split('/').filter(|s| !s.is_empty()).collect();
    if !switches.is_empty()
        && switches
            .iter()
            .all(|s| s.len() <= 2 && s.chars().all(|c| c.is_ascii_alphabetic()))
    {
        Some(switches)
    } else {
        None
    }
}

/// 统一的 Windows `del`/`erase` 与 `rd`/`rmdir` 递归删除高危检测。
fn check_windows_recursive_delete_command(
    raw: &str,
    args: &[String],
    reason: &str,
    matches: &mut Vec<HighRiskMatch>,
) {
    let mut recursive = false;
    let mut targets: Vec<&str> = Vec::new();
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if let Some(switches) = parse_windows_slash_switches(&lower) {
            if switches.contains(&"s") {
                recursive = true;
            }
        } else if let Some(flag) = normalize_posix_dash_flag(arg) {
            let flag_lower = flag.to_ascii_lowercase();
            if flag_lower == "-recurse" || flag_lower == "-r" {
                recursive = true;
            }
        } else {
            targets.push(arg.as_str());
        }
    }
    if recursive && targets.iter().any(|t| is_dangerous_delete_target(t)) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DestructiveDelete,
            snippet: raw.to_owned(),
            reason: reason.to_owned(),
        });
    }
}

fn check_powershell_remove_item(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let mut recursive = false;
    let mut targets: Vec<&str> = Vec::new();
    for arg in args {
        if let Some(flag) = normalize_posix_dash_flag(arg) {
            let flag_lower = flag.to_ascii_lowercase();
            if flag_lower == "-recurse" || flag_lower == "-r" {
                recursive = true;
            }
        } else {
            targets.push(arg.as_str());
        }
    }
    if recursive && targets.iter().any(|t| is_dangerous_delete_target(t)) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DestructiveDelete,
            snippet: raw.to_owned(),
            reason: "禁止使用 `Remove-Item -Recurse` 递归删除根盘符、家目录或上级目录".to_owned(),
        });
    }
}

/// 对斜杠分隔路径段执行栈式 `.` / `..` 折叠，返回 `(净向上穿越层数, 折叠后的剩余路径段)`。
fn fold_segments(path: &str) -> (usize, Vec<&str>) {
    let mut parent_escapes = 0usize;
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if seg == ".." {
            if stack.pop().is_none() {
                parent_escapes += 1;
            }
        } else {
            stack.push(seg);
        }
    }
    (parent_escapes, stack)
}

fn is_wildcard_all_stack(stack: &[&str]) -> bool {
    stack.is_empty() || (stack.len() == 1 && matches!(stack[0], "*" | "*.*"))
}

fn strip_trailing_wildcard<'a>(stack: &'a [&'a str]) -> &'a [&'a str] {
    if stack.last().is_some_and(|s| matches!(*s, "*" | "*.*")) {
        &stack[..stack.len() - 1]
    } else {
        stack
    }
}

fn strip_home_prefix(unified: &str) -> Option<&str> {
    for prefix in ["~", "$home", "${home}", "%userprofile%", "$env:userprofile"] {
        if unified == prefix {
            return Some("");
        }
        if let Some(rest) = unified.strip_prefix(prefix)
            && rest.starts_with('/')
        {
            return Some(rest);
        }
    }
    None
}

/// 统一的受保护系统根目录与盘符根目录判定（带 `.`/`..` 折叠与尾部通配剥离）。
fn is_protected_system_root_path(unified: &str) -> bool {
    // 1. Unix 绝对路径（如 `/`、`///`、`/./`、`/*`、`/etc`、`/usr/*`、`/etc/sub/..`）
    if unified.starts_with('/') {
        let (_, stack) = fold_segments(unified);
        if is_wildcard_all_stack(&stack) {
            return true;
        }
        let effective = strip_trailing_wildcard(&stack);
        if effective.is_empty() {
            return true;
        }
        let folded = format!("/{}", effective.join("/"));
        return UNIX_PROTECTED_SYSTEM_DIRS.contains(&folded.as_str());
    }

    // 2. Windows 盘符路径（如 `C:\`、`C:\*`、`C:\Windows`、`C:\sub\..\..`）
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &unified[2..];
        let (escapes, stack) = fold_segments(rest);
        if escapes > 0 || is_wildcard_all_stack(&stack) {
            return true;
        }
        let effective = strip_trailing_wildcard(&stack);
        if effective.is_empty() {
            return true;
        }
        let folded = effective.join("/");
        return WINDOWS_PROTECTED_SYSTEM_DIRS.contains(&folded.as_str());
    }

    false
}

fn is_dangerous_delete_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unified = trimmed.to_ascii_lowercase().replace('\\', "/");

    // 1. 家目录及其相对折叠（如 `~`、`~/*`、`~/..`、`~/a/../..`、`$HOME`）
    if let Some(rest) = strip_home_prefix(&unified) {
        let (escapes, stack) = fold_segments(rest);
        return escapes > 0 || is_wildcard_all_stack(&stack);
    }

    // 2. Unix 绝对路径与 Windows 盘符路径复用统一受保护系统根目录表
    let bytes = unified.as_bytes();
    if unified.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return is_protected_system_root_path(&unified);
    }

    // 3. 普通相对路径：完整栈式折叠 `.` 与 `..`，捕获 `./..`、`sub/../../..`、`a/..`、`*` 等
    let (escapes, stack) = fold_segments(&unified);
    escapes > 0 || is_wildcard_all_stack(&stack)
}

fn is_system_root_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unified = trimmed.to_ascii_lowercase().replace('\\', "/");
    is_protected_system_root_path(&unified)
}

fn is_windows_disk_format_args(args: &[String]) -> bool {
    args.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        (bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            || lower.starts_with("/fs:")
            || lower == "/q"
            || lower == "/y"
            || lower == "/x"
    })
}

fn is_raw_device_path(target: &str) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    if lower.starts_with(r"\\.\") || lower.starts_with("//./") {
        return true;
    }
    if lower.starts_with("/dev/") {
        return !matches!(
            lower.as_str(),
            "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
        ) && !lower.starts_with("/dev/fd/");
    }
    false
}

fn is_dd_raw_device_output(arg: &str) -> bool {
    let lower = arg.to_ascii_lowercase();
    if let Some(target) = lower.strip_prefix("of=") {
        return is_raw_device_path(target);
    }
    false
}

pub(crate) fn detect_raw_device_redirection(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            }
            i += 1;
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
        if ch == '>' {
            i += 1;
            if i < len && chars[i] == '>' {
                i += 1;
            }
            if i < len && chars[i] == '&' {
                i += 1;
                continue;
            }
            while i < len && chars[i].is_whitespace() {
                i += 1;
            }
            let start = i;
            while i < len && !chars[i].is_whitespace() && !matches!(chars[i], ';' | '&' | '|') {
                i += 1;
            }
            if start < i {
                let target: String = chars[start..i]
                    .iter()
                    .copied()
                    .filter(|c| *c != '\'' && *c != '"')
                    .collect();
                if is_raw_device_path(&target) {
                    return Some(target);
                }
            }
            continue;
        }
        i += 1;
    }

    None
}

struct PermArgs<'a> {
    recursive: bool,
    has_reference: bool,
    positionals: Vec<&'a str>,
}

fn is_chmod_short_flag(clean_flag: &str) -> bool {
    clean_flag.len() > 1
        && clean_flag.starts_with('-')
        && !clean_flag.starts_with("--")
        && clean_flag[1..]
            .chars()
            .all(|c| matches!(c, 'c' | 'f' | 'v' | 'R' | 'H' | 'L' | 'P' | 'h'))
}

fn parse_perm_args(args: &[String], is_chmod: bool) -> PermArgs<'_> {
    let mut recursive = false;
    let mut has_reference = false;
    let mut positional_only = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_str();
        if positional_only {
            positionals.push(arg);
            i += 1;
            continue;
        }
        if let Some(clean) = normalize_posix_dash_flag(arg) {
            if clean == "--" {
                positional_only = true;
                i += 1;
                continue;
            }
            if clean.starts_with("--") {
                let opt_name = clean.split_once('=').map_or(clean.as_str(), |(k, _)| k);
                if opt_name == "--recursive"
                    || (opt_name.len() >= 5 && "--recursive".starts_with(opt_name))
                {
                    recursive = true;
                    i += 1;
                    continue;
                }
                if opt_name == "--reference"
                    || (opt_name.len() >= 5 && "--reference".starts_with(opt_name))
                {
                    has_reference = true;
                    // `--reference=<path>` 仅占当前词元；`--reference <path>` 消费后续 1 个参考路径。
                    i += if clean.contains('=') { 1 } else { 2 };
                    continue;
                }
                if !is_chmod
                    && (opt_name == "--from"
                        || (opt_name.len() >= 3 && "--from".starts_with(opt_name)))
                {
                    i += if clean.contains('=') { 1 } else { 2 };
                    continue;
                }
                i += 1;
                continue;
            }
            if clean.len() > 1 {
                if is_chmod {
                    if is_chmod_short_flag(&clean) {
                        if clean[1..].contains('R') {
                            recursive = true;
                        }
                        i += 1;
                        continue;
                    }
                    // `chmod` 支持 `-x`/`-rwx` 等以 `-` 开头的符号模式，必须作为位置参数保留。
                    positionals.push(arg);
                    i += 1;
                    continue;
                }
                if clean[1..].contains('R') {
                    recursive = true;
                }
                i += 1;
                continue;
            }
        }
        positionals.push(arg);
        i += 1;
    }

    PermArgs {
        recursive,
        has_reference,
        positionals,
    }
}

fn check_chmod_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let parsed = parse_perm_args(args, true);
    let wide_open = !parsed.has_reference
        && parsed.positionals.first().is_some_and(|m| {
            let clean_mode = unescape_posix_shell_chars(m);
            matches!(
                clean_mode.as_str(),
                "777" | "0777" | "a+rwx" | "a=rwx" | "ugo+rwx" | "ugo=rwx"
            )
        });
    // 使用 `--reference` 时不存在位置 mode 参数，全部位置参数均为目标路径；
    // 且 `--reference` 可将任意外部文件权限（如 777）无声复制到目标，即使无 `-R` 也不得作用于系统根目录。
    let targets = if parsed.has_reference {
        &parsed.positionals[..]
    } else {
        parsed.positionals.get(1..).unwrap_or(&[])
    };
    if (parsed.recursive || wide_open || parsed.has_reference)
        && targets.iter().any(|t| is_system_root_target(t))
    {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::PrivilegeEscalationOrRootPerm,
            snippet: raw.to_owned(),
            reason: "禁止对系统根目录执行破坏性权限变更 (`chmod`)".to_owned(),
        });
    }
}

fn check_chown_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let parsed = parse_perm_args(args, false);
    // 使用 `--reference` 时不存在位置 owner:group 参数，全部位置参数均为目标路径。
    let targets = if parsed.has_reference {
        &parsed.positionals[..]
    } else {
        parsed.positionals.get(1..).unwrap_or(&[])
    };
    if (parsed.recursive || parsed.has_reference)
        && targets.iter().any(|t| is_system_root_target(t))
    {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::PrivilegeEscalationOrRootPerm,
            snippet: raw.to_owned(),
            reason: "禁止对系统根目录执行破坏性属主变更 (`chown`)".to_owned(),
        });
    }
}

fn check_windows_perm_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let recursive = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("/t") || a.eq_ignore_ascii_case("/r"));
    if recursive && args.iter().any(|a| is_system_root_target(a)) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::PrivilegeEscalationOrRootPerm,
            snippet: raw.to_owned(),
            reason: "禁止对系统根目录递归修改 ACL 或所有权".to_owned(),
        });
    }
}

/// 检查 PowerShell 编码执行参数（`-EncodedCommand`、`-EncodedCommand:...` 及其最短唯一前缀缩写
/// `-e`/`-ec`/`-en`/`-enc`...），精确排除 `-ExecutionPolicy` 等合法参数。
fn has_powershell_encoded_command_flag(args: &[String]) -> bool {
    for arg in args {
        let normalized = normalize_posix_dash_flag(arg);
        let effective = normalized.as_deref().unwrap_or(arg.as_str());
        let Some(rest) = effective
            .strip_prefix('-')
            .or_else(|| effective.strip_prefix('/'))
        else {
            continue;
        };
        let opt_name = rest.split(':').next().unwrap_or(rest).to_ascii_lowercase();
        if opt_name == "e"
            || opt_name == "ec"
            || (opt_name.len() >= 2 && "encodedcommand".starts_with(opt_name.as_str()))
        {
            return true;
        }
    }
    false
}
