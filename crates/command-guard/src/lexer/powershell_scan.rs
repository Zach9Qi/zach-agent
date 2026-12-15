//! PowerShell 基础词法扫描原语：智能引号族、注释、Here-String、变量定界与双引号转义解码。

use crate::LexParseIssue;

use super::powershell::consume_ps_delimited;
use super::push_unique_issue;

/// PowerShell 5.1 / 7 识别的全部单引号字符族（ASCII `'` 与 Unicode 智能单引号 `‘ ’ ‚ ‛`）。
pub(crate) const fn is_ps_single_quote(ch: char) -> bool {
    matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}')
}

/// PowerShell 5.1 / 7 识别的全部双引号字符族（ASCII `"` 与 Unicode 智能双引号 `“ ” „`）。
pub(crate) const fn is_ps_double_quote(ch: char) -> bool {
    matches!(ch, '"' | '\u{201C}' | '\u{201D}' | '\u{201E}')
}

pub(crate) fn is_ps_line_comment_start(chars: &[char], i: usize) -> bool {
    if chars[i] != '#' {
        return false;
    }
    if i == 0 {
        return true;
    }
    let prev = chars[i - 1];
    prev.is_whitespace()
        || matches!(prev, ';' | '|' | '&' | '(' | ')' | '{' | '}' | '>')
        || is_ps_single_quote(prev)
        || is_ps_double_quote(prev)
}

pub(crate) fn skip_ps_block_comment(chars: &[char], start: usize) -> (usize, bool) {
    let mut i = start + 2;
    while i + 1 < chars.len() {
        if chars[i] == '#' && chars[i + 1] == '>' {
            return (i + 2, true);
        }
        i += 1;
    }
    (chars.len(), false)
}

pub(crate) fn skip_ps_line_comment(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() && !matches!(chars[i], '\n' | '\r') {
        i += 1;
    }
    i
}

/// 解码 PowerShell 双引号字符串及 `@"..."@` Here-String 内的反引号转义序列（`i` 指向 `` ` ``）。
/// 支持 `` `n ``、`` `r ``、`` `t ``、`` `0 ``、`` `u{HEX} `` 与通用单字符转义，返回 `(新下标, 解码字符)`。
pub(crate) fn decode_ps_double_quote_escape(chars: &[char], i: usize) -> (usize, Option<char>) {
    let Some(&next) = chars.get(i + 1) else {
        return (i + 1, Some('`'));
    };
    if next == 'u' && chars.get(i + 2) == Some(&'{') {
        let mut end = i + 3;
        while end < chars.len() && chars[end] != '}' && end - (i + 3) <= 6 {
            end += 1;
        }
        if end < chars.len() && chars[end] == '}' && end > i + 3 {
            let hex: String = chars[i + 3..end].iter().collect();
            if let Ok(code) = u32::from_str_radix(&hex, 16)
                && let Some(decoded) = char::from_u32(code)
            {
                return (end + 1, Some(decoded));
            }
        }
    }
    let decoded = match next {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '0' => '\0',
        other => other,
    };
    (i + 2, Some(decoded))
}

/// 若 `start` 指向 `@'`/`@"`（含 Unicode 智能引号）且随后仅跟可选水平空白与换行，则返回 `(是否双引号族, 正文起始下标)`。
pub(crate) fn try_start_here_string(chars: &[char], start: usize) -> Option<(bool, usize)> {
    if chars[start] != '@' {
        return None;
    }
    let q = *chars.get(start + 1)?;
    let is_double = if is_ps_double_quote(q) {
        true
    } else if is_ps_single_quote(q) {
        false
    } else {
        return None;
    };
    let mut i = start + 2;
    while i < chars.len() && matches!(chars[i], ' ' | '\t') {
        i += 1;
    }
    if i < chars.len() && chars[i] == '\r' {
        i += 1;
        if i < chars.len() && chars[i] == '\n' {
            i += 1;
        }
        return Some((is_double, i));
    }
    if i < chars.len() && chars[i] == '\n' {
        return Some((is_double, i + 1));
    }
    None
}

pub(crate) fn consume_here_string(
    chars: &[char],
    body_start: usize,
    is_double: bool,
    mut subs: Option<&mut Vec<String>>,
    mut issues: Option<&mut Vec<LexParseIssue>>,
) -> (usize, String) {
    let len = chars.len();
    let mut i = body_start;
    let mut at_line_start = true;
    let mut body = String::new();

    while i < len {
        let closing_quote_matches = if is_double {
            is_ps_double_quote(chars[i])
        } else {
            is_ps_single_quote(chars[i])
        };
        if at_line_start && closing_quote_matches && chars.get(i + 1) == Some(&'@') {
            return (i + 2, body);
        }
        let ch = chars[i];
        if is_double && ch == '`' && i + 1 < len {
            let (next_i, decoded) = decode_ps_double_quote_escape(chars, i);
            if let Some(c) = decoded {
                body.push(c);
            }
            // 仅源码物理换行可触发下行的 `"@` 结束符，反引号转义出的 `` `n `` / `` `r `` / `` `u{a} `` 不是物理行首
            at_line_start = false;
            i = next_i;
            continue;
        }
        if is_double && ch == '$' && chars.get(i + 1) == Some(&'(') {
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
        let issue = if is_double {
            LexParseIssue::UnclosedDoubleQuote
        } else {
            LexParseIssue::UnclosedSingleQuote
        };
        push_unique_issue(issue_vec, issue);
    }
    (len, body)
}

pub(crate) fn consume_ps_var_braces(chars: &[char], start: usize) -> usize {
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
