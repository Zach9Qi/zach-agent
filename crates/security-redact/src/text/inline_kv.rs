//! 内联 `key[:=]value` 与 HTTP `Authorization` 头多方案凭据扫描脱敏。

use super::pem::scan_unquoted_pem_end;
use super::quotes::{
    find_closing_escaped_dquote, find_closing_quote, quote_scan_budget, scan_unclosed_quoted_end,
};
use super::{REDACTED, is_escape_boundary, scan_unquoted_value_end};

/// 内联 `key[:=]value` 匹配用的敏感键名列表（按长度降序，避免短名称抢先截断长键名；
/// 同步覆盖 `_`、`-` 与无分隔符形态）。
pub(super) const INLINE_KV_KEYS_LOWER: &[&str] = &[
    "x-amz-security-token",
    "x_amz_security_token",
    "x-amz-credential",
    "x_amz_credential",
    "x-amz-signature",
    "x_amz_signature",
    "x-goog-credential",
    "x_goog_credential",
    "x-goog-signature",
    "x_goog_signature",
    "authorization",
    "refresh_token",
    "refresh-token",
    "session_token",
    "session-token",
    "client_secret",
    "client-secret",
    "access_token",
    "access-token",
    "bearer_token",
    "bearer-token",
    "refreshtoken",
    "sessiontoken",
    "clientsecret",
    "accesstoken",
    "bearertoken",
    "private_key",
    "private-key",
    "privatekey",
    "credential",
    "auth_token",
    "auth-token",
    "x-api-key",
    "x_api_key",
    "authtoken",
    "password",
    "id_token",
    "id-token",
    "api_key",
    "api-key",
    "xapikey",
    "idtoken",
    "apikey",
    "passwd",
    "secret",
    "token",
];

/// 允许 `--api-key=xxx` 这类 CLI 选项前缀，同时排除 `my-token=1` 这类非敏感复合词。
fn is_kv_key_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    if prev.is_ascii_alphanumeric() || prev == b'_' {
        return false;
    }
    if prev == b'-' {
        let mut p = idx;
        while p > 0 && bytes[p - 1] == b'-' {
            p -= 1;
        }
        return p == 0 || !(bytes[p - 1].is_ascii_alphanumeric() || bytes[p - 1] == b'_');
    }
    true
}

/// 扫描 `x-api-key[:=]<token>`、`authorization[:=]<token>` 与 `api_key=/token=/secret=/password=` 参数串。
pub(super) fn redact_inline_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut scan_budget = quote_scan_budget(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if let Some((key_name, after_sep)) = match_sensitive_kv_prefix(bytes, lower_bytes, i) {
            let mut pos = after_sep;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }

            // 1. 兼容日志中转义的 JSON 字符串值（如 `\"api_key\": \"secret\"`，含截断未闭合）。
            if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
                if let Some(close_pos) =
                    find_closing_escaped_dquote(bytes, pos + 2, &mut scan_budget)
                {
                    let inner = &input[pos + 2..close_pos];
                    out.push_str(&input[i..pos + 2]);
                    if !inner.is_empty() {
                        if key_name == "authorization" {
                            out.push_str(&redact_auth_scheme_value(inner));
                        } else {
                            out.push_str(REDACTED);
                        }
                    }
                    out.push_str("\\\"");
                    i = close_pos + 2;
                    continue;
                }
                let tail_end = scan_unclosed_quoted_end(bytes, pos + 2);
                if tail_end > pos + 2 {
                    out.push_str(&input[i..pos + 2]);
                    out.push_str(REDACTED);
                    i = tail_end;
                    continue;
                }
            }

            // 2. 引号包裹值（支持单行、跨行 PEM 私钥与截断未闭合引号，绝不静默跳过）。
            if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                let quote = bytes[pos];
                if let Some(close_quote) =
                    find_closing_quote(bytes, pos + 1, quote, &mut scan_budget)
                {
                    let inner = &input[pos + 1..close_quote];
                    out.push_str(&input[i..=pos]);
                    if !inner.is_empty() {
                        if key_name == "authorization" {
                            out.push_str(&redact_auth_scheme_value(inner));
                        } else {
                            out.push_str(REDACTED);
                        }
                    }
                    out.push(quote as char);
                    i = close_quote + 1;
                    continue;
                }
                let tail_end = scan_unclosed_quoted_end(bytes, pos + 1);
                if tail_end > pos + 1 {
                    out.push_str(&input[i..=pos]);
                    out.push_str(REDACTED);
                    i = tail_end;
                    continue;
                }
            }

            // 3. 未加引号的 PEM 私钥块（`-----BEGIN ...----- ... -----END ...-----`）。
            if bytes[pos..].starts_with(b"-----BEGIN ") {
                let pem_end = scan_unquoted_pem_end(bytes, pos);
                out.push_str(&input[i..pos]);
                out.push_str(REDACTED);
                i = pem_end;
                continue;
            }

            // 4. 未加引号的普通值：检查 JSON `null` 字面量保持原样。
            let val_start = pos;
            let val_end = scan_unquoted_value_end(bytes, val_start);
            if val_end > val_start {
                let first_token = &input[val_start..val_end];
                if bytes[after_sep - 1] == b':' && first_token.eq_ignore_ascii_case("null") {
                    out.push_str(&input[i..val_end]);
                    i = val_end;
                    continue;
                }

                // HTTP `Authorization:` 头支持简单双段方案（Bearer/Basic/Token，含引号包裹值）、
                // 任意自定义双段方案（ApiKey/Bot/SSWS 等）以及多段参数方案（Digest/AWS4-HMAC-SHA256）。
                if key_name == "authorization" && bytes[after_sep - 1] == b':' {
                    if is_simple_auth_scheme(first_token)
                        && let Some(next_pos) = redact_quoted_auth_scheme_credential(
                            bytes,
                            input,
                            i,
                            val_end,
                            &mut scan_budget,
                            &mut out,
                        )
                    {
                        i = next_pos;
                        continue;
                    }
                    if let Some((replace_start, replace_end)) =
                        match_unquoted_authorization_span(bytes, input, val_start, val_end)
                    {
                        out.push_str(&input[i..replace_start]);
                        out.push_str(REDACTED);
                        i = replace_end;
                        continue;
                    }
                }

                out.push_str(&input[i..val_start]);
                out.push_str(REDACTED);
                i = val_end;
                continue;
            }
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 处理 `Authorization: Bearer|Basic|Token "<secret>"` / `'<secret>'` / `\"<secret>\"` 形态：
/// 保留方案词，将引号内凭据脱敏为 `[REDACTED]`，返回消费后的新字节位置。
fn redact_quoted_auth_scheme_credential(
    bytes: &[u8],
    input: &str,
    entry_start: usize,
    scheme_end: usize,
    scan_budget: &mut usize,
    out: &mut String,
) -> Option<usize> {
    let mut pos = scheme_end;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if pos == scheme_end || pos >= bytes.len() {
        return None;
    }
    if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
        if let Some(close_pos) = find_closing_escaped_dquote(bytes, pos + 2, scan_budget) {
            out.push_str(&input[entry_start..pos + 2]);
            if close_pos > pos + 2 {
                out.push_str(REDACTED);
            }
            out.push_str("\\\"");
            return Some(close_pos + 2);
        }
        let tail_end = scan_unclosed_quoted_end(bytes, pos + 2);
        if tail_end > pos + 2 {
            out.push_str(&input[entry_start..pos + 2]);
            out.push_str(REDACTED);
            return Some(tail_end);
        }
        return None;
    }
    if matches!(bytes[pos], b'"' | b'\'') {
        let quote = bytes[pos];
        if let Some(close_quote) = find_closing_quote(bytes, pos + 1, quote, scan_budget) {
            out.push_str(&input[entry_start..=pos]);
            if close_quote > pos + 1 {
                out.push_str(REDACTED);
            }
            out.push(quote as char);
            return Some(close_quote + 1);
        }
        let tail_end = scan_unclosed_quoted_end(bytes, pos + 1);
        if tail_end > pos + 1 {
            out.push_str(&input[entry_start..=pos]);
            out.push_str(REDACTED);
            return Some(tail_end);
        }
    }
    None
}

/// 定位未加引号 `Authorization:` 头值的脱敏字节区间 `(replace_start, replace_end)`。
///
/// - `Bearer`/`Basic`/`Token` 紧接单凭据时保留方案词，仅脱敏凭据区间；
/// - 其余认证方案（如 `ApiKey <key>`、`Bot <tok>`、`SSWS <tok>`）及多段参数方案
///   （如 `Digest username="...", response="..."`、`AWS4-HMAC-SHA256 Credential=..., Signature=...`）
///   整体替换为 `[REDACTED]`，与加引号路径 `redact_auth_scheme_value` 语义对齐。
fn match_unquoted_authorization_span(
    bytes: &[u8],
    input: &str,
    val_start: usize,
    first_end: usize,
) -> Option<(usize, usize)> {
    let first_token = &input[val_start..first_end];
    let mut after_scheme = first_end;
    while after_scheme < bytes.len() && matches!(bytes[after_scheme], b' ' | b'\t') {
        after_scheme += 1;
    }
    if after_scheme == first_end || after_scheme >= bytes.len() {
        return None;
    }

    // 紧随的并非凭据（如 CLI 参数 `-H`/`--data` 或新 URL）则只脱敏首词本身。
    if !looks_like_auth_credential_continuation(bytes, input, after_scheme) {
        return None;
    }

    let cred_end = scan_authorization_params_end(bytes, after_scheme);
    if cred_end <= after_scheme {
        return None;
    }

    if is_simple_auth_scheme(first_token) {
        Some((after_scheme, cred_end))
    } else if is_valid_auth_scheme_token(first_token) {
        Some((val_start, cred_end))
    } else {
        None
    }
}

fn looks_like_auth_credential_continuation(bytes: &[u8], input: &str, pos: usize) -> bool {
    let b = bytes[pos];
    if !b.is_ascii()
        || b.is_ascii_whitespace()
        || b == b'-'
        || matches!(b, b'"' | b'\'' | b',' | b'}' | b')' | b']' | b';' | b'<')
        || is_escape_boundary(bytes, pos)
    {
        return false;
    }
    let tok_end = scan_unquoted_value_end(bytes, pos);
    if tok_end == pos {
        return false;
    }
    let next_word = &input[pos..tok_end];
    !next_word.contains("://")
}

/// 扫描 `Authorization:` 方案词之后的凭据内容，覆盖单 token 与逗号分隔的多段 `k=v` 参数
/// （含带双引号的参数值，如 `Digest username="alice", response="secret_hash"`）。
fn scan_authorization_params_end(bytes: &[u8], start: usize) -> usize {
    if bytes[start..].starts_with(REDACTED.as_bytes()) {
        return start + REDACTED.len();
    }
    let mut i = start;
    let mut has_kv_or_comma = false;
    let mut in_dquote = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_dquote {
            if b == b'\n' || b == b'\r' {
                break;
            }
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_dquote = false;
            }
            i += 1;
            continue;
        }

        if !b.is_ascii() || b == b'\n' || b == b'\r' {
            break;
        }
        if is_escape_boundary(bytes, i) {
            break;
        }
        if b == b'"' && has_kv_or_comma {
            in_dquote = true;
            i += 1;
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'}' | b')' | b']' | b';' | b'<' | b'>') {
            break;
        }
        if b == b'=' {
            has_kv_or_comma = true;
            i += 1;
            continue;
        }
        if b == b',' {
            // 仅在逗号后接空白及 `k=v` 认证参数时继续吞并多段参数。
            let mut look = i + 1;
            while look < bytes.len() && matches!(bytes[look], b' ' | b'\t') {
                look += 1;
            }
            if has_kv_or_comma && looks_like_auth_param_start(bytes, look) {
                i = look;
                continue;
            }
            break;
        }
        if matches!(b, b' ' | b'\t') {
            // 空白后仅当属于多段 `k=v` 认证参数续段时继续，否则当前单凭据到此结束。
            let mut look = i;
            while look < bytes.len() && matches!(bytes[look], b' ' | b'\t') {
                look += 1;
            }
            if has_kv_or_comma && looks_like_auth_param_start(bytes, look) {
                i = look;
                continue;
            }
            break;
        }
        i += 1;
    }
    i
}

fn looks_like_auth_param_start(bytes: &[u8], start: usize) -> bool {
    let mut i = start;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
        i += 1;
    }
    i > start && i < bytes.len() && bytes[i] == b'='
}

/// 匹配当前位置起头的 `<key>[:=]`、`"<key>"[:=]` 或转义 `\"<key>\"[:=]`，
/// 返回 `(匹配键名小写, 分隔符之后字节下标)`。
pub(super) fn match_sensitive_kv_prefix(
    bytes: &[u8],
    lower_bytes: &[u8],
    start: usize,
) -> Option<(&'static str, usize)> {
    let escaped_dquote =
        start + 1 < bytes.len() && bytes[start] == b'\\' && bytes[start + 1] == b'"';
    let key_quote = if !escaped_dquote && matches!(bytes[start], b'"' | b'\'') {
        Some(bytes[start])
    } else {
        None
    };

    let key_start = if escaped_dquote {
        start + 2
    } else if key_quote.is_some() {
        start + 1
    } else {
        if !is_kv_key_boundary_before(bytes, start) {
            return None;
        }
        start
    };

    for &key in INLINE_KV_KEYS_LOWER {
        let key_bytes = key.as_bytes();
        if !lower_bytes[key_start..].starts_with(key_bytes) {
            continue;
        }
        let mut pos = key_start + key_bytes.len();
        if escaped_dquote {
            if pos + 1 >= bytes.len() || bytes[pos] != b'\\' || bytes[pos + 1] != b'"' {
                continue;
            }
            pos += 2;
        } else if let Some(q) = key_quote {
            if pos >= bytes.len() || bytes[pos] != q {
                continue;
            }
            pos += 1;
        } else if pos < bytes.len()
            && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'-'))
        {
            // 后方紧接标识符字符说明不是完整键名（如 `tokens=` 不应命中 `token=`）。
            continue;
        }
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos < bytes.len() && matches!(bytes[pos], b':' | b'=') {
            return Some((key, pos + 1));
        }
    }
    None
}

pub(super) fn is_simple_auth_scheme(word: &str) -> bool {
    word.eq_ignore_ascii_case("bearer")
        || word.eq_ignore_ascii_case("basic")
        || word.eq_ignore_ascii_case("token")
}

fn is_valid_auth_scheme_token(word: &str) -> bool {
    let mut bytes = word.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn redact_auth_scheme_value(inner: &str) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed == REDACTED {
        return REDACTED.to_owned();
    }
    if let Some((scheme, rest)) = trimmed.split_once([' ', '\t'])
        && is_simple_auth_scheme(scheme)
        && !rest.trim().is_empty()
    {
        return format!("{scheme} {REDACTED}");
    }
    REDACTED.to_owned()
}
