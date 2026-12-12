//! 敏感值引号闭合扫描、截断收敛边界与单行未闭合敏感引号检测。

use super::inline_kv::{is_simple_auth_scheme, match_sensitive_kv_prefix};
use super::pem::{PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, scan_unquoted_pem_end};
use super::{REDACTED, is_word_boundary_before, scan_unquoted_value_end};

/// 为单次文本扫描计算未闭合引号前向扫描步数总预算（线性上界，防对抗性大输入退化）。
pub(super) fn quote_scan_budget(input_len: usize) -> usize {
    input_len.saturating_mul(4).max(PEM_MAX_SUPPRESS_BYTES)
}

/// 敏感键后未闭合多行引号的定界形态：普通单/双引号或日志转义双引号（`\"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretQuote {
    Plain(char),
    EscapedDouble,
}

/// 查找匹配的闭合引号；单行优先，PEM 块仅认 `-----END ...-----` 后的紧邻引号，
/// 非 PEM 跨行遇到下一行的新字段起引号、认证方案起引号或超出有界行/字节/步数预算时返回 `None`，
/// 交由行尾截断路径安全收敛。
pub(super) fn find_closing_quote(
    bytes: &[u8],
    start: usize,
    quote: u8,
    scan_budget: &mut usize,
) -> Option<usize> {
    // 已被 PEM 阶段替换且直接换行的 `[REDACTED]` 不得跨行窃取后续普通文本的引号。
    if bytes[start..].starts_with(REDACTED.as_bytes()) {
        let after = start + REDACTED.len();
        if after >= bytes.len() || matches!(bytes[after], b'\n' | b'\r') {
            return None;
        }
    }
    if bytes[start..].starts_with(b"-----BEGIN ") {
        let pem_end = scan_unquoted_pem_end(bytes, start);
        let mut i = pem_end;
        while i < bytes.len() {
            if matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            } else if bytes[i] == b'\\' && matches!(bytes.get(i + 1), Some(b'n' | b'r')) {
                // 兼容单行 JSON 文本中的字面量 `\n`/`\r`（如 `-----END PRIVATE KEY-----\n"`）。
                i += 2;
            } else {
                break;
            }
        }
        if i < bytes.len() && bytes[i] == quote {
            return Some(i);
        }
        return None;
    }

    let mut i = start;
    let mut escaped = false;
    let mut crossed_newline = false;
    let mut lines_scanned = 0usize;
    let mut bytes_scanned = 0usize;
    while i < bytes.len() {
        if crossed_newline
            && (*scan_budget == 0
                || bytes_scanned >= PEM_MAX_SUPPRESS_BYTES
                || lines_scanned >= PEM_MAX_SUPPRESS_LINES)
        {
            return None;
        }
        let b = bytes[i];
        if crossed_newline {
            *scan_budget -= 1;
            bytes_scanned += 1;
        }
        if b == b'\n' || b == b'\r' {
            // 行尾反斜杠不得吞掉换行符导致 crossed_newline 失效，避免绕过下一行起引号防窃取检查。
            escaped = false;
            crossed_newline = true;
            if b == b'\n' || bytes.get(i + 1) != Some(&b'\n') {
                lines_scanned += 1;
            }
        } else if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == quote {
            if crossed_newline && is_next_line_opening_quote(bytes, i, quote) {
                return None;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

/// 查找匹配的闭合转义双引号 `\"`，跳过 `\\` 等转义对；
/// 与 `find_closing_quote` 对称：支持单行与 PEM 块，并在跨行遇下一行新起引号或超预算时拒绝窃取。
pub(super) fn find_closing_escaped_dquote(
    bytes: &[u8],
    start: usize,
    scan_budget: &mut usize,
) -> Option<usize> {
    if bytes[start..].starts_with(REDACTED.as_bytes()) {
        let after = start + REDACTED.len();
        if after >= bytes.len() || matches!(bytes[after], b'\n' | b'\r') {
            return None;
        }
    }
    if bytes[start..].starts_with(b"-----BEGIN ") {
        let pem_end = scan_unquoted_pem_end(bytes, start);
        let mut i = pem_end;
        while i < bytes.len() {
            if matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            } else if bytes[i] == b'\\' && matches!(bytes.get(i + 1), Some(b'n' | b'r')) {
                i += 2;
            } else {
                break;
            }
        }
        if i + 1 < bytes.len() && bytes[i] == b'\\' && bytes[i + 1] == b'"' {
            return Some(i);
        }
        return None;
    }

    let mut i = start;
    let mut crossed_newline = false;
    let mut lines_scanned = 0usize;
    let mut bytes_scanned = 0usize;
    while i < bytes.len() {
        if crossed_newline
            && (*scan_budget == 0
                || bytes_scanned >= PEM_MAX_SUPPRESS_BYTES
                || lines_scanned >= PEM_MAX_SUPPRESS_LINES)
        {
            return None;
        }
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            if crossed_newline {
                *scan_budget -= 1;
                bytes_scanned += 1;
            }
            crossed_newline = true;
            if b == b'\n' || bytes.get(i + 1) != Some(&b'\n') {
                lines_scanned += 1;
            }
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'"' {
                if crossed_newline && is_next_line_opening_escaped_dquote(bytes, i) {
                    return None;
                }
                return Some(i);
            }
            if crossed_newline {
                *scan_budget = scan_budget.saturating_sub(2);
                bytes_scanned += 2;
            }
            i += 2;
            continue;
        }
        if crossed_newline {
            *scan_budget -= 1;
            bytes_scanned += 1;
        }
        i += 1;
    }
    None
}

/// 判断跨行后遇到的普通引号是否属于下一行的新起引号（值起引号、键起引号或成对字面量起引号）。
pub(crate) fn is_next_line_opening_quote(bytes: &[u8], quote_pos: usize, quote: u8) -> bool {
    looks_like_new_kv_opening_quote(bytes, quote_pos)
        || looks_like_quoted_kv_key(bytes, quote_pos, quote)
        || count_remaining_unescaped_quotes_in_line(bytes, quote_pos + 1, quote) % 2 == 1
}

/// 判断跨行后遇到的转义引号 `\"` 是否属于下一行的新起引号。
pub(crate) fn is_next_line_opening_escaped_dquote(bytes: &[u8], backslash_pos: usize) -> bool {
    looks_like_new_kv_opening_quote(bytes, backslash_pos)
        || looks_like_escaped_quoted_kv_key(bytes, backslash_pos)
        || count_remaining_escaped_dquotes_in_line(bytes, backslash_pos + 2) % 2 == 1
}

/// 判断引号是否紧跟在 `=`、`:` 或简单认证方案词（`Bearer`/`Basic`/`Token`）之后
/// （即下一行 `key="...` 或 `Authorization: Bearer "...` 的值起引号）。
fn looks_like_new_kv_opening_quote(bytes: &[u8], quote_pos: usize) -> bool {
    let mut p = quote_pos;
    while p > 0 && matches!(bytes[p - 1], b' ' | b'\t') {
        p -= 1;
    }
    if p > 0 && matches!(bytes[p - 1], b'=' | b':') {
        return true;
    }
    if p == quote_pos || p == 0 {
        return false;
    }
    let word_end = p;
    while p > 0 && bytes[p - 1].is_ascii_alphabetic() {
        p -= 1;
    }
    if p == word_end || !is_word_boundary_before(bytes, p) {
        return false;
    }
    std::str::from_utf8(&bytes[p..word_end]).is_ok_and(is_simple_auth_scheme)
}

/// 判断 `quote_pos` 是否为带引号键名 `"<key>"[:=]` 的起引号。
fn looks_like_quoted_kv_key(bytes: &[u8], quote_pos: usize, quote: u8) -> bool {
    let mut i = quote_pos + 1;
    let key_start = i;
    while i < bytes.len()
        && bytes[i] != quote
        && bytes[i] != b'\n'
        && bytes[i] != b'\r'
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.'))
    {
        i += 1;
    }
    if i == key_start || i >= bytes.len() || bytes[i] != quote {
        return false;
    }
    i += 1;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    i < bytes.len() && matches!(bytes[i], b':' | b'=')
}

/// 判断 `backslash_pos` 是否为转义键名 `\"<key>\"[:=]` 的起引号。
fn looks_like_escaped_quoted_kv_key(bytes: &[u8], backslash_pos: usize) -> bool {
    let mut i = backslash_pos + 2;
    let key_start = i;
    while i < bytes.len()
        && bytes[i] != b'\n'
        && bytes[i] != b'\r'
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.'))
    {
        i += 1;
    }
    if i == key_start || i + 1 >= bytes.len() || bytes[i] != b'\\' || bytes[i + 1] != b'"' {
        return false;
    }
    i += 2;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    i < bytes.len() && matches!(bytes[i], b':' | b'=')
}

fn count_remaining_unescaped_quotes_in_line(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start;
    let mut escaped = false;
    let mut count = 0;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == quote {
            count += 1;
        }
        i += 1;
    }
    count
}

fn count_remaining_escaped_dquotes_in_line(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut count = 0;
    while i + 1 < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        if bytes[i] == b'\\' {
            if bytes[i + 1] == b'"' {
                count += 1;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    count
}

/// 遇到截断导致未闭合的引号值时，安全收敛到行尾（多行 PEM 块则收敛至块末/输入末尾），
/// 保证未闭合引号内的敏感凭据绝不原样落盘。
pub(super) fn scan_unclosed_quoted_end(bytes: &[u8], start: usize) -> usize {
    if bytes[start..].starts_with(b"-----BEGIN ") {
        return scan_unquoted_pem_end(bytes, start);
    }
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    i
}

/// 判断单行中是否存在敏感键（或 `Bearer`）后紧跟的未闭合引号值，返回待闭合的引号形态（普通引号或 `\"`）。
#[must_use]
pub fn unclosed_secret_quote(line: &str) -> Option<SecretQuote> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let bytes = trimmed.as_bytes();
    let lower = trimmed.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut scan_budget = quote_scan_budget(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        // 1. `Bearer "<unclosed>` / `Bearer '<unclosed>` / `Bearer \"<unclosed>`
        if is_word_boundary_before(bytes, i) && lower_bytes[i..].starts_with(b"bearer") {
            let after_kw = i + 6;
            if after_kw < bytes.len() && matches!(bytes[after_kw], b' ' | b'\t') {
                let mut pos = after_kw;
                while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                    pos += 1;
                }
                if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
                    if let Some(close) =
                        find_closing_escaped_dquote(bytes, pos + 2, &mut scan_budget)
                    {
                        i = close + 2;
                        continue;
                    }
                    return Some(SecretQuote::EscapedDouble);
                }
                if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                    let quote = bytes[pos];
                    if let Some(close) = find_closing_quote(bytes, pos + 1, quote, &mut scan_budget)
                    {
                        i = close + 1;
                        continue;
                    }
                    return Some(SecretQuote::Plain(quote as char));
                }
            }
        }

        // 2. 复用唯一敏感键表 `INLINE_KV_KEYS_LOWER`（`match_sensitive_kv_prefix`）。
        if let Some((key_name, after_sep)) = match_sensitive_kv_prefix(bytes, lower_bytes, i) {
            let mut pos = after_sep;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            // `Authorization: Bearer|Basic|Token "<unclosed>` 跳过简单方案词后再检查引号。
            if key_name == "authorization" && bytes[after_sep - 1] == b':' {
                let scheme_end = scan_unquoted_value_end(bytes, pos);
                if scheme_end > pos && is_simple_auth_scheme(&trimmed[pos..scheme_end]) {
                    let mut after_scheme = scheme_end;
                    while after_scheme < bytes.len() && matches!(bytes[after_scheme], b' ' | b'\t')
                    {
                        after_scheme += 1;
                    }
                    if after_scheme > scheme_end {
                        pos = after_scheme;
                    }
                }
            }
            if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
                if let Some(close) = find_closing_escaped_dquote(bytes, pos + 2, &mut scan_budget) {
                    i = close + 2;
                    continue;
                }
                return Some(SecretQuote::EscapedDouble);
            }
            if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                let quote = bytes[pos];
                if let Some(close) = find_closing_quote(bytes, pos + 1, quote, &mut scan_budget) {
                    i = close + 1;
                    continue;
                }
                return Some(SecretQuote::Plain(quote as char));
            }
            i = after_sep;
            continue;
        }

        let Some(ch) = trimmed[i..].chars().next() else {
            break;
        };
        i += ch.len_utf8();
    }
    None
}
