//! 磁盘格式化、分区与裸设备直接写入高危基线检测。

use crate::lexer::{
    consume_here_string, is_posix_line_comment_start, is_ps_double_quote, is_ps_line_comment_start,
    is_ps_single_quote, skip_ps_block_comment, skip_ps_line_comment, try_start_here_string,
};
use crate::{HighRiskCategory, HighRiskMatch, ShellSyntax};

use super::delete::fold_segments;

/// 检查磁盘格式化、分区或 `dd` 裸设备写入命令；若命中相关命令族返回 `true`（无论参数是否触发告警）。
pub(super) fn check_disk_command(
    prog: &str,
    raw: &str,
    args: &[String],
    matches: &mut Vec<HighRiskMatch>,
) -> bool {
    if prog == "mkfs"
        || prog.starts_with("mkfs.")
        || matches!(
            prog,
            "mke2fs" | "newfs" | "fdisk" | "sfdisk" | "cfdisk" | "parted" | "gdisk" | "diskpart"
        )
    {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DiskFormatOrRawWrite,
            snippet: raw.to_owned(),
            reason: format!("禁止执行磁盘格式化或分区命令 `{prog}`"),
        });
        return true;
    }

    match prog {
        "format" => {
            if is_windows_disk_format_args(args) {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::DiskFormatOrRawWrite,
                    snippet: raw.to_owned(),
                    reason: "禁止执行磁盘格式化命令 `format`".to_owned(),
                });
            }
            true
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
                    snippet: raw.to_owned(),
                    reason: "禁止执行破坏性磁盘擦除命令 `diskutil`".to_owned(),
                });
            }
            true
        }
        "dd" => {
            if args.iter().any(|arg| is_dd_raw_device_output(arg)) {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::DiskFormatOrRawWrite,
                    snippet: raw.to_owned(),
                    reason: "禁止使用 `dd` 直接写入裸设备".to_owned(),
                });
            }
            true
        }
        _ => false,
    }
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
    if lower.starts_with('/') {
        let (_, stack) = fold_segments(&lower);
        if stack.first() == Some(&"dev") && stack.len() >= 2 {
            let is_safe_dev = match stack.as_slice() {
                ["dev", "null" | "stdout" | "stderr" | "tty"] => true,
                ["dev", "fd", fd] => !fd.is_empty() && fd.bytes().all(|b| b.is_ascii_digit()),
                _ => false,
            };
            return !is_safe_dev;
        }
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

fn strip_redirection_target_quotes(chars: &[char], is_ps: bool) -> String {
    chars
        .iter()
        .copied()
        .filter(|&c| {
            if is_ps {
                !is_ps_single_quote(c) && !is_ps_double_quote(c) && c != '`'
            } else {
                c != '\'' && c != '"'
            }
        })
        .collect()
}

pub(crate) fn detect_raw_device_redirection(raw: &str, syntax: ShellSyntax) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let is_ps = syntax == ShellSyntax::PowerShell;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let ch = chars[i];
        if in_single {
            if (is_ps && is_ps_single_quote(ch)) || (!is_ps && ch == '\'') {
                if is_ps && chars.get(i + 1).is_some_and(|&n| is_ps_single_quote(n)) {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if is_ps {
                if ch == '`' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if is_ps_double_quote(ch) {
                    if chars.get(i + 1).is_some_and(|&n| is_ps_double_quote(n)) {
                        i += 2;
                        continue;
                    }
                    in_double = false;
                }
            } else {
                if ch == '\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if ch == '"' {
                    in_double = false;
                }
            }
            i += 1;
            continue;
        }
        if is_ps {
            if ch == '<' && chars.get(i + 1) == Some(&'#') {
                let (next_i, _) = skip_ps_block_comment(&chars, i);
                i = next_i;
                continue;
            }
            if is_ps_line_comment_start(&chars, i) {
                i = skip_ps_line_comment(&chars, i);
                continue;
            }
            if let Some((is_double, body_start)) = try_start_here_string(&chars, i) {
                let (next_i, _) = consume_here_string(&chars, body_start, is_double, None, None);
                i = next_i;
                continue;
            }
            if ch == '`' && i + 1 < len {
                i += 2;
                continue;
            }
            if is_ps_single_quote(ch) {
                in_single = true;
                i += 1;
                continue;
            }
            if is_ps_double_quote(ch) {
                in_double = true;
                i += 1;
                continue;
            }
        } else {
            if is_posix_line_comment_start(&chars, i) {
                while i < len && !matches!(chars[i], '\n' | '\r') {
                    i += 1;
                }
                continue;
            }
            if ch == '\\' && i + 1 < len {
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
                let target = strip_redirection_target_quotes(&chars[start..i], is_ps);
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
