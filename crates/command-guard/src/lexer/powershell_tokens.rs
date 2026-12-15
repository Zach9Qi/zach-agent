//! PowerShell 基础扫描原语、管道段切分、简单命令词元化与外层命令组/脚本块解包。

use crate::{LexParseIssue, ShellSyntax};

use super::powershell::{consume_ps_delimited, step_ps_quoted_slice, try_copy_ps_trivia_or_escape};
use super::{flush_non_empty, is_only_shell_redirections_for, push_unique_issue};

pub(super) fn is_ps_line_comment_start(chars: &[char], i: usize) -> bool {
    chars[i] == '#'
        && (i == 0
            || chars[i - 1].is_whitespace()
            || matches!(chars[i - 1], ';' | '|' | '&' | '(' | '{' | '>'))
}

pub(super) fn skip_ps_block_comment(chars: &[char], start: usize) -> (usize, bool) {
    let mut i = start + 2;
    while i + 1 < chars.len() {
        if chars[i] == '#' && chars[i + 1] == '>' {
            return (i + 2, true);
        }
        i += 1;
    }
    (chars.len(), false)
}

pub(super) fn skip_ps_line_comment(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() && !matches!(chars[i], '\n' | '\r') {
        i += 1;
    }
    i
}

/// 若 `start` 指向 `@'` 或 `@"` 且随后仅跟可选水平空白与换行，则返回 `(引号字符, 正文起始下标)`。
pub(super) fn try_start_here_string(chars: &[char], start: usize) -> Option<(char, usize)> {
    if chars[start] != '@' {
        return None;
    }
    let quote = *chars.get(start + 1)?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut i = start + 2;
    while i < chars.len() && matches!(chars[i], ' ' | '\t') {
        i += 1;
    }
    if i < chars.len() && chars[i] == '\r' {
        i += 1;
        if i < chars.len() && chars[i] == '\n' {
            i += 1;
        }
        return Some((quote, i));
    }
    if i < chars.len() && chars[i] == '\n' {
        return Some((quote, i + 1));
    }
    None
}

pub(super) fn consume_here_string(
    chars: &[char],
    body_start: usize,
    quote: char,
    mut subs: Option<&mut Vec<String>>,
    mut issues: Option<&mut Vec<LexParseIssue>>,
) -> (usize, String) {
    let len = chars.len();
    let mut i = body_start;
    let mut at_line_start = true;
    let mut body = String::new();

    while i < len {
        if at_line_start && chars[i] == quote && chars.get(i + 1) == Some(&'@') {
            return (i + 2, body);
        }
        let ch = chars[i];
        if quote == '"' && ch == '`' && i + 1 < len {
            let next = chars[i + 1];
            body.push(next);
            at_line_start = matches!(next, '\n' | '\r');
            i += 2;
            continue;
        }
        if quote == '"' && ch == '$' && chars.get(i + 1) == Some(&'(') {
            let (next_i, extracted, _) =
                consume_ps_delimited(chars, i + 2, '(', ')', 0, issues.as_deref_mut());
            body.extend(&chars[i..next_i]);
            if let Some(sub_vec) = subs.as_deref_mut() {
                sub_vec.push(extracted);
            }
            at_line_start = next_i > i && matches!(chars[next_i - 1], '\n' | '\r');
            i = next_i;
            continue;
        }
        body.push(ch);
        at_line_start = matches!(ch, '\n' | '\r');
        i += 1;
    }

    if let Some(issue_vec) = issues {
        let issue = if quote == '\'' {
            LexParseIssue::UnclosedSingleQuote
        } else {
            LexParseIssue::UnclosedDoubleQuote
        };
        push_unique_issue(issue_vec, issue);
    }
    (len, body)
}

pub(super) fn consume_ps_var_braces(chars: &[char], start: usize) -> usize {
    let mut i = start + 2;
    while i < chars.len() {
        if chars[i] == '`' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if chars[i] == '}' {
            return i + 1;
        }
        i += 1;
    }
    chars.len()
}

pub(crate) fn split_powershell_pipeline_segments(stmt: &str) -> Vec<String> {
    let chars: Vec<char> = stmt.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();

    while i < len {
        if let Some(next_i) = step_ps_quoted_slice(
            &chars,
            i,
            &mut in_single,
            &mut in_double,
            0,
            &mut current,
            None,
        ) {
            i = next_i;
            continue;
        }
        if let Some(next_i) = try_copy_ps_trivia_or_escape(&chars, i, &mut current, None, true) {
            i = next_i;
            continue;
        }

        let ch = chars[i];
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
                if chars.get(i + 1) == Some(&'|') {
                    current.push('|');
                    current.push('|');
                    i += 2;
                } else {
                    flush_non_empty(&mut segments, &mut current);
                    i += 1;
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

pub(crate) fn tokenize_powershell_command(raw: &str) -> Vec<String> {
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
                if chars.get(i + 1) == Some(&'\'') {
                    current.push('\'');
                    i += 2;
                    continue;
                }
                in_single = false;
            } else {
                current.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '`' && i + 1 < len {
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    current.push('"');
                    i += 2;
                    continue;
                }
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
        if ch == '<' && chars.get(i + 1) == Some(&'#') {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            let (next_i, _) = skip_ps_block_comment(&chars, i);
            i = next_i;
            continue;
        }
        if is_ps_line_comment_start(&chars, i) {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            i = skip_ps_line_comment(&chars, i);
            continue;
        }
        if let Some((quote, body_start)) = try_start_here_string(&chars, i) {
            let (next_i, body) = consume_here_string(&chars, body_start, quote, None, None);
            has_token = true;
            current.push_str(&body);
            i = next_i;
            continue;
        }

        if ch == '&' && !has_token && chars.get(i + 1) != Some(&'>') {
            tokens.push("&".to_owned());
            i += 1;
            continue;
        }

        has_token = true;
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
        if ch == '`' && i + 1 < len {
            let next = chars[i + 1];
            if matches!(next, '\n' | '\r') {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                has_token = false;
                i += if next == '\r' && chars.get(i + 2) == Some(&'\n') {
                    3
                } else {
                    2
                };
            } else {
                current.push(next);
                i += 2;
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

fn strip_ps_leading_call_prefix(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        if let Some(rest) = trimmed.strip_prefix('!')
            && rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{' | '&' | '.'))
        {
            s = rest;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('&')
            && rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{'))
        {
            s = rest;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('.')
            && rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{'))
        {
            s = rest;
            continue;
        }
        return trimmed;
    }
}

/// 按 PowerShell 真实语法解包外层命令组 `(...)` 或脚本块 `{ ... }`（兼容前导 `&`、`.`、`!` 及尾部重定向）。
pub(crate) fn unwrap_powershell_outer_group(s: &str) -> Option<(&str, &str)> {
    let trimmed = strip_ps_leading_call_prefix(s).trim_end();
    if trimmed.len() < 2 {
        return None;
    }
    let (open, close) = match trimmed.as_bytes()[0] {
        b'(' => ('(', ')'),
        b'{' => ('{', '}'),
        _ => return None,
    };

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let plain: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let (next_idx, _, closed) = consume_ps_delimited(&plain, 1, open, close, 0, None);
    if !closed || next_idx == 0 {
        return None;
    }
    let close_byte = chars[next_idx - 1].0;
    let inner = trimmed[1..close_byte].trim();
    let trailing = trimmed[close_byte + close.len_utf8()..].trim();
    if trailing.is_empty() || is_only_shell_redirections_for(trailing, ShellSyntax::PowerShell) {
        Some((inner, trailing))
    } else {
        None
    }
}
