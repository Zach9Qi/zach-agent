//! 破坏性递归删除基线（`rm`、`del`/`erase`、`rd`/`rmdir`）与受保护系统根目录表。

use crate::powershell_baseline::{
    expand_powershell_env_target, extract_powershell_colon_path_target,
    is_powershell_remove_item_non_recursive_flag, normalize_dash_flag,
    push_powershell_colon_targets, recurse_switch_value,
};
use crate::{HighRiskCategory, HighRiskMatch};

/// 统一的受保护 Unix 系统根目录表（由破坏性删除与权限/属主变更基线共用）。
const UNIX_PROTECTED_SYSTEM_DIRS: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/boot", "/lib", "/lib64", "/var", "/dev", "/proc", "/sys",
    "/root", "/home", "/system", "/windows",
];

/// 统一的受保护 Windows 盘符一级系统目录表（由破坏性删除与 ACL/所有权变更基线共用）。
const WINDOWS_PROTECTED_SYSTEM_DIRS: &[&str] =
    &["windows", "users", "program files", "program files (x86)"];

pub(super) fn check_rm_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
    let mut recursive = false;
    let mut no_preserve_root = false;
    let mut positional_only = false;
    let mut targets: Vec<String> = Vec::new();

    for arg in args {
        if !positional_only && let Some(clean) = normalize_dash_flag(arg) {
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
                if let Some(enabled) = recurse_switch_value(&clean) {
                    if enabled {
                        recursive = true;
                    }
                    continue;
                }
                if clean.contains(':') {
                    if let Some(path_val) = extract_powershell_colon_path_target(&clean) {
                        push_powershell_colon_targets(path_val, &mut targets);
                    }
                    continue;
                }
                // 兼容 Unix 短标志 `-rf` / `-R`（含 `\-rf` 混淆），同时排除 PowerShell 非递归参数
                if !is_powershell_remove_item_non_recursive_flag(&clean)
                    && clean[1..].chars().any(|c| c == 'r' || c == 'R')
                {
                    recursive = true;
                }
                continue;
            }
        }
        targets.push(arg.clone());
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
pub(super) fn check_windows_recursive_delete_command(
    raw: &str,
    args: &[String],
    reason: &str,
    matches: &mut Vec<HighRiskMatch>,
) {
    let mut recursive = false;
    let mut targets: Vec<String> = Vec::new();
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if let Some(switches) = parse_windows_slash_switches(&lower) {
            if switches.contains(&"s") {
                recursive = true;
            }
        } else if let Some(flag) = normalize_dash_flag(arg) {
            if recurse_switch_value(&flag) == Some(true) {
                recursive = true;
            } else if let Some(path_val) = extract_powershell_colon_path_target(&flag) {
                push_powershell_colon_targets(path_val, &mut targets);
            }
        } else {
            targets.push(arg.clone());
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

/// 对斜杠分隔路径段执行栈式 `.` / `..` 折叠，返回 `(净向上穿越层数, 折叠后的剩余路径段)`。
pub(super) fn fold_segments(path: &str) -> (usize, Vec<&str>) {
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
    for prefix in [
        "~",
        "$home",
        "${home}",
        "%userprofile%",
        "$env:userprofile",
        "${env:userprofile}",
    ] {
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

pub(crate) fn is_dangerous_delete_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut unified = trimmed.to_ascii_lowercase().replace('\\', "/");
    if let Some(expanded) = expand_powershell_env_target(&unified) {
        unified = expanded;
    }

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

pub(super) fn is_system_root_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unified = trimmed.to_ascii_lowercase().replace('\\', "/");
    let expanded = expand_powershell_env_target(&unified);
    is_protected_system_root_path(expanded.as_deref().unwrap_or(&unified))
}
