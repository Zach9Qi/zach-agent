//! 系统根目录破坏性权限与属主/ACL 变更基线（`chmod`、`chown`、`icacls`/`takeown`）。

use crate::unwrap::{normalize_posix_dash_flag, unescape_posix_shell_chars};
use crate::{HighRiskCategory, HighRiskMatch};

use super::delete::is_system_root_target;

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

pub(super) fn check_chmod_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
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

pub(super) fn check_chown_command(raw: &str, args: &[String], matches: &mut Vec<HighRiskMatch>) {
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

pub(super) fn check_windows_perm_command(
    raw: &str,
    args: &[String],
    matches: &mut Vec<HighRiskMatch>,
) {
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
