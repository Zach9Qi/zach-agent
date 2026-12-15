//! PowerShell 管道段切分、简单命令词元化与外层命令组/脚本块解包。

use crate::ShellSyntax;

use super::powershell::{consume_ps_delimited, step_ps_quoted_slice, try_copy_ps_trivia_or_escape};
use super::powershell_scan::{
    consume_here_string, decode_ps_double_quote_escape, is_ps_double_quote,
    is_ps_line_comment_start, is_ps_single_quote, skip_ps_block_comment, skip_ps_line_comment,
    try_start_here_string,
};
use super::{flush_non_empty, is_only_shell_redirections_for};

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
        if is_ps_single_quote(ch) {
            in_single = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if is_ps_double_quote(ch) {
            in_double = true;
            current.push(ch);
            i += 1;
            continue;
        }
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '|' if paren_depth == 0 && brace_depth == 0 => {
                if chars.get(i + 1) == Some(&'|') {
                    current.push('|');
                    current.push('|');
                    i += 2;
                } else {
                    flush_non_empty(&mut segments, &mut current);
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        current.push(ch);
        i += 1;
    }

    flush_non_empty(&mut segments, &mut current);
    segments
}

const MAX_LITERAL_GROUP_EXPAND_DEPTH: usize = 4;

/// 尝试将词元位置（或 `-Param:` 冒号参数值位置）的 `@(...)` / `$(...)` / `(...)` 简单字面量列表
/// 扁平展开为词元切片；若内部含复合分隔符或多词命令则返回 `None`，保留原词元。
fn try_expand_ps_literal_group(
    chars: &[char],
    start: usize,
    expand_depth: usize,
) -> Option<(usize, Vec<String>)> {
    if expand_depth >= MAX_LITERAL_GROUP_EXPAND_DEPTH {
        return None;
    }
    let is_array_subexpr = chars[start] == '@' && chars.get(start + 1) == Some(&'(');
    let body_start = if chars[start] == '(' {
        start + 1
    } else if matches!(chars[start], '@' | '$') && chars.get(start + 1) == Some(&'(') {
        start + 2
    } else {
        return None;
    };
    let (next_i, inner, closed) = consume_ps_delimited(chars, body_start, '(', ')', 0, None);
    if !closed || inner.trim().is_empty() {
        return None;
    }
    // 按顶层逗号（`@(...)` 同步支持顶层物理换行分隔元素）拆分，跳过注释并拒绝未加引号 `;`/`|`/`&`
    let parts = split_ps_top_level_items(&inner, is_array_subexpr)?;
    let mut expanded = Vec::with_capacity(parts.len());
    for part in parts {
        let sub_tokens = tokenize_powershell_command_inner(part.trim(), expand_depth + 1);
        if sub_tokens.len() != 1 {
            return None;
        }
        expanded.push(sub_tokens.into_iter().next()?);
    }
    Some((next_i, expanded))
}

fn split_ps_top_level_items(inner: &str, split_on_newline: bool) -> Option<Vec<String>> {
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;
    let mut current = String::new();
    let mut parts = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            current.push(ch);
            if is_ps_single_quote(ch) {
                if chars.get(i + 1).is_some_and(|&n| is_ps_single_quote(n)) {
                    current.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '`' && i + 1 < chars.len() {
                current.push(ch);
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '$' && chars.get(i + 1) == Some(&'(') {
                return None;
            }
            current.push(ch);
            if is_ps_double_quote(ch) {
                if chars.get(i + 1).is_some_and(|&n| is_ps_double_quote(n)) {
                    current.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if ch == '<' && chars.get(i + 1) == Some(&'#') {
            let (next_i, closed) = skip_ps_block_comment(&chars, i);
            if !closed {
                return None;
            }
            current.push(' ');
            i = next_i;
            continue;
        }
        if is_ps_line_comment_start(&chars, i) {
            i = skip_ps_line_comment(&chars, i);
            continue;
        }
        if is_ps_single_quote(ch) {
            in_single = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if is_ps_double_quote(ch) {
            in_double = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if matches!(ch, ';' | '|' | '&') {
            return None;
        }
        if matches!(ch, '(' | '{') {
            depth += 1;
        } else if matches!(ch, ')' | '}') {
            depth = depth.saturating_sub(1);
        } else if ch == ',' && depth == 0 {
            let trimmed = current.trim();
            if trimmed.is_empty() {
                return None;
            }
            parts.push(trimmed.to_owned());
            current.clear();
            i += 1;
            continue;
        } else if matches!(ch, '\n' | '\r') && depth == 0 && split_on_newline {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
                current.clear();
            }
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_owned());
    }
    (!parts.is_empty()).then_some(parts)
}

fn step_ps_token_in_quote(
    chars: &[char],
    i: usize,
    in_single: &mut bool,
    in_double: &mut bool,
    current: &mut String,
) -> Option<usize> {
    let ch = chars[i];
    if *in_single {
        if is_ps_single_quote(ch) {
            if chars.get(i + 1).is_some_and(|&n| is_ps_single_quote(n)) {
                current.push('\'');
                return Some(i + 2);
            }
            *in_single = false;
        } else {
            current.push(ch);
        }
        return Some(i + 1);
    }
    if *in_double {
        if ch == '`' && i + 1 < chars.len() {
            let (next_i, decoded) = decode_ps_double_quote_escape(chars, i);
            if let Some(c) = decoded {
                current.push(c);
            }
            return Some(next_i);
        }
        if is_ps_double_quote(ch) {
            if chars.get(i + 1).is_some_and(|&n| is_ps_double_quote(n)) {
                current.push('"');
                return Some(i + 2);
            }
            *in_double = false;
        } else {
            current.push(ch);
        }
        return Some(i + 1);
    }
    None
}

pub(crate) fn tokenize_powershell_command(raw: &str) -> Vec<String> {
    tokenize_powershell_command_inner(raw, 0)
}

fn at_ps_cmd_head(tokens: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = tokens[idx].as_str();
        if matches!(tok, "!" | "&" | ".") {
            idx += 1;
            continue;
        }
        if tok.starts_with('$')
            && tok.len() > 1
            && tokens.get(idx + 1).is_some_and(|next| next == "=")
        {
            idx += 2;
            continue;
        }
        return false;
    }
    true
}

fn tokenize_powershell_command_inner(raw: &str, expand_depth: usize) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        if let Some(next_i) =
            step_ps_token_in_quote(&chars, i, &mut in_single, &mut in_double, &mut current)
        {
            i = next_i;
            continue;
        }

        let ch = chars[i];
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
        if let Some((is_double, body_start)) = try_start_here_string(&chars, i) {
            let (next_i, body) = consume_here_string(&chars, body_start, is_double, None, None);
            has_token = true;
            current.push_str(&body);
            i = next_i;
            continue;
        }

        // 独立拆分紧贴前导调用符 `&`、点源符 `.`（后跟引号或分组）与简单字面量列表 `@(...)`/`(...)`
        if !has_token {
            if ch == '&' && chars.get(i + 1) != Some(&'>') {
                tokens.push("&".to_owned());
                i += 1;
                continue;
            }
            if ch == '.'
                && at_ps_cmd_head(&tokens)
                && chars.get(i + 1).is_some_and(|&n| {
                    is_ps_single_quote(n) || is_ps_double_quote(n) || matches!(n, '(' | '{')
                })
            {
                tokens.push(".".to_owned());
                i += 1;
                continue;
            }
            if let Some((next_i, expanded)) = try_expand_ps_literal_group(&chars, i, expand_depth) {
                tokens.extend(expanded);
                i = next_i;
                continue;
            }
        } else if current.ends_with(':')
            && current.starts_with(['-', '\u{2013}', '\u{2014}', '\u{2015}'])
            && let Some((next_i, expanded)) = try_expand_ps_literal_group(&chars, i, expand_depth)
        {
            // 支持冒号绑定字面量分组 `-Path:('C:\')`、`-Path:@('C:\')`、`-LiteralPath:$('C:\')`
            current.push_str(&expanded.join(","));
            i = next_i;
            continue;
        }

        // 支持无空格单级及链式变量赋值前缀 `$null=Remove-Item ...`、`$a = $b=Remove-Item ...`
        if ch == '='
            && at_ps_cmd_head(&tokens)
            && current.starts_with('$')
            && current.len() > 1
            && chars.get(i + 1) != Some(&'=')
        {
            tokens.push(std::mem::take(&mut current));
            tokens.push("=".to_owned());
            has_token = false;
            i += 1;
            continue;
        }

        has_token = true;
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
            && rest.chars().next().is_some_and(|c| {
                c.is_whitespace() || matches!(c, '(' | '{' | '&' | '.' | '$' | '@')
            })
        {
            s = rest;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('&')
            && rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{' | '$' | '@'))
        {
            s = rest;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('.')
            && rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{' | '$' | '@'))
        {
            s = rest;
            continue;
        }
        return trimmed;
    }
}

fn parse_ps_leading_group(s: &str) -> Option<(&str, &str)> {
    let trimmed = strip_ps_leading_call_prefix(s).trim_end();
    if trimmed.len() < 2 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let (body_offset, open, close) = if bytes[0] == b'(' {
        (1usize, '(', ')')
    } else if bytes[0] == b'{' {
        (1usize, '{', '}')
    } else if bytes.len() >= 3 && matches!(bytes[0], b'$' | b'@') && bytes[1] == b'(' {
        (2usize, '(', ')')
    } else {
        return None;
    };

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let plain: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let (next_idx, _, closed) = consume_ps_delimited(&plain, body_offset, open, close, 0, None);
    if !closed || next_idx == 0 {
        return None;
    }
    let close_byte = chars[next_idx - 1].0;
    let inner = trimmed[body_offset..close_byte].trim();
    let trailing = trimmed[close_byte + close.len_utf8()..].trim();
    Some((inner, trailing))
}

/// 按 PowerShell 真实语法解包外层命令组 `(...)`/`$(...)`/`@(...)` 或脚本块 `{ ... }`（兼容前导 `&`/`.`/`!` 及尾部重定向）。
pub(crate) fn unwrap_powershell_outer_group(s: &str) -> Option<(&str, &str)> {
    let (inner, trailing) = parse_ps_leading_group(s)?;
    if trailing.is_empty() || is_only_shell_redirections_for(trailing, ShellSyntax::PowerShell) {
        Some((inner, trailing))
    } else {
        None
    }
}

/// 当语句段前导为 PowerShell 分组/脚本块但尾部含非重定向后缀（如 `(Remove-Item ...).ToString()`）时，
/// 单独提取一次前导分组内部脚本，供上层在不重复入队的前提下递归扫描。
pub(crate) fn extract_ps_leading_group_if_unwrapped(s: &str) -> Option<&str> {
    let (inner, trailing) = parse_ps_leading_group(s)?;
    if !trailing.is_empty() && !is_only_shell_redirections_for(trailing, ShellSyntax::PowerShell) {
        Some(inner)
    } else {
        None
    }
}
