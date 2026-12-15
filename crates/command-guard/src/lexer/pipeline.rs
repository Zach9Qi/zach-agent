//! 管道段切分与简单命令词元化。

use super::{flush_non_empty, is_posix_line_comment_start};

/// 沿未加引号的 `|` 与 `|&` 将单条管道语句拆分为多个简单命令段（跳过嵌套 `(...)`/`{...}`/`...` 与 `$'...'` 内部）。
pub(crate) fn split_pipeline_segments(stmt: &str) -> Vec<String> {
    let chars: Vec<char> = stmt.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();

    while i < len {
        let ch = chars[i];
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            current.push(ch);
            if ch == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if ch == '\\' && i + 1 < len {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            current.push(ch);
            if ch == '`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }

        if is_posix_line_comment_start(&chars, i) {
            while i < len && !matches!(chars[i], '\n' | '\r') {
                i += 1;
            }
            continue;
        }

        // 引号外 ANSI-C 引号 `$'...'`：正确消费内部的 `\'` 转义，防止后续管道符被吞入单引号！
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            current.push('$');
            current.push('\'');
            i += 2;
            while i < len {
                let c = chars[i];
                current.push(c);
                if c == '\\' && i + 1 < len {
                    current.push(chars[i + 1]);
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

        if ch == '\\' && i + 1 < len {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                current.push(ch);
                i += 1;
            }
            '"' => {
                in_double = true;
                current.push(ch);
                i += 1;
            }
            '`' => {
                in_backtick = true;
                current.push(ch);
                i += 1;
            }
            '(' => {
                paren_depth += 1;
                current.push(ch);
                i += 1;
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(ch);
                i += 1;
            }
            '{' => {
                brace_depth += 1;
                current.push(ch);
                i += 1;
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                current.push(ch);
                i += 1;
            }
            '|' if paren_depth == 0 && brace_depth == 0 => {
                if i + 1 < len && chars[i + 1] == '|' {
                    current.push('|');
                    current.push('|');
                    i += 2;
                } else {
                    flush_non_empty(&mut segments, &mut current);
                    i += if i + 1 < len && chars[i + 1] == '&' {
                        2
                    } else {
                        1
                    };
                }
            }
            _ => {
                current.push(ch);
                i += 1;
            }
        }
    }

    flush_non_empty(&mut segments, &mut current);
    segments
}

/// 将单条简单命令按空白与引号切分为词元（保留引号内空白，剥离外层定界引号，同步处理 `$'...'`）。
pub(crate) fn tokenize_simple_command(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' && i + 1 < len {
                let next = chars[i + 1];
                if next == '"' || next == '\\' || next == '$' || next == '`' {
                    current.push(next);
                } else {
                    current.push(ch);
                    current.push(next);
                }
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            } else {
                current.push(ch);
            }
            i += 1;
            continue;
        }

        if ch.is_whitespace() {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            i += 1;
            continue;
        }

        has_token = true;

        // 正确消费 `$'...'` 内的 `\'` 转义
        if ch == '$' && i + 1 < len && chars[i + 1] == '\'' {
            current.push('$');
            current.push('\'');
            i += 2;
            while i < len {
                let c = chars[i];
                current.push(c);
                if c == '\\' && i + 1 < len {
                    current.push(chars[i + 1]);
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
        if ch == '\\' && i + 1 < len {
            let next = chars[i + 1];
            // 保留 Windows 路径中的反斜杠（如 C:\*、\\.\PhysicalDrive0）不吞掉
            if next.is_whitespace() || matches!(next, ';' | '&' | '|' | '\'' | '"' | '$') {
                current.push(next);
                i += 2;
            } else {
                current.push(ch);
                i += 1;
            }
            continue;
        }
        current.push(ch);
        i += 1;
    }

    if has_token {
        tokens.push(current);
    }
    tokens
}
