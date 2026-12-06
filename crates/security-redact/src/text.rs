//! 文本、JSON、URL、PEM 私钥块与内联键值对的强制脱敏规则（见 ADR-0008 第 5 节、ADR-0020 第 1 节）。
//!
//! 覆盖：
//! 1. 深层 JSON 敏感键递归替换（忽略大小写与 `-`/`_` 分隔符，`null` 保持原样）；
//! 2. 混合文本中的内嵌 JSON 对象、裸/缩进 PEM 私钥块与内联凭据模式清洗；
//! 3. URL 内嵌 `userinfo@` 与敏感查询/片段参数清洗。

use serde_json::Value;

/// 脱敏后统一替换占位符。
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// 内部简写，保持与既有逻辑一致。
const REDACTED: &str = REDACTED_PLACEHOLDER;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 400 行（ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_LINES: usize = 400;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 32 KiB（ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_BYTES: usize = 32 * 1024;

const PEM_BEGIN_MARKER: &str = "-----BEGIN ";
const PEM_END_MARKER: &str = "-----END ";
const PEM_PRIVATE_KEY_TAG: &str = "PRIVATE KEY";

/// 防止深度转义嵌套 JSON 字符串导致无限递归的最大展开层数。
const MAX_EMBEDDED_JSON_DEPTH: u8 = 4;

/// ADR-0008 第 5.1 节冻结的 JSON 敏感键集合（已去除 `-`/`_` 并转小写）。
const SENSITIVE_JSON_KEYS: &[&str] = &[
    "apikey",
    "xapikey",
    "authorization",
    "authtoken",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "secret",
    "clientsecret",
    "password",
    "passwd",
    "privatekey",
    "credential",
    "sessiontoken",
    "bearertoken",
];

/// URL 查询参数与片段参数的敏感键集合（归一化后匹配，不含泛化的 `key` 以免误伤对象路径）。
const SENSITIVE_URL_PARAM_KEYS: &[&str] = &[
    "token",
    "apikey",
    "xapikey",
    "authorization",
    "authtoken",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "secret",
    "clientsecret",
    "password",
    "passwd",
    "privatekey",
    "credential",
    "sessiontoken",
    "bearertoken",
    "xamzsecuritytoken",
    "xamzsignature",
    "xamzcredential",
    "xgoogsignature",
    "xgoogcredential",
];

/// 内联 `key[:=]value` 匹配用的敏感键名列表（按长度降序，避免短名称抢先截断长键名；
/// 同步覆盖 `_`、`-` 与无分隔符形态）。
const INLINE_KV_KEYS_LOWER: &[&str] = &[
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

fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|&ch| ch != '-' && ch != '_')
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn is_sensitive_json_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    SENSITIVE_JSON_KEYS.contains(&normalized.as_str())
}

fn is_sensitive_url_param_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    SENSITIVE_URL_PARAM_KEYS.contains(&normalized.as_str())
}

/// 递归脱敏 `serde_json::Value`，返回是否产生修改。
pub(crate) fn redact_json_value(value: &mut Value, depth: u8) -> bool {
    match value {
        Value::Object(map) => {
            let mut changed = false;
            for (k, v) in map.iter_mut() {
                if is_sensitive_json_key(k) {
                    if !v.is_null() && v.as_str() != Some(REDACTED) {
                        *v = Value::String(REDACTED.to_owned());
                        changed = true;
                    }
                } else if redact_json_value(v, depth) {
                    changed = true;
                }
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items.iter_mut() {
                if redact_json_value(item, depth) {
                    changed = true;
                }
            }
            changed
        }
        Value::String(text) => {
            let redacted = redact_text_with_depth(text, depth);
            if redacted != *text {
                *text = redacted;
                true
            } else {
                false
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// 对任意文本执行完整脱敏：整段 JSON 识别、混合文本内嵌 JSON 识别、URL 清洗、前缀密钥与内联键值清洗。
pub(crate) fn redact_text_with_depth(input: &str, depth: u8) -> String {
    if input.is_empty() {
        return String::new();
    }

    // 1. 若整段文本是合法 JSON 对象或数组，优先按 JSON 结构深层脱敏以保留合法 JSON 语法。
    if depth < MAX_EMBEDDED_JSON_DEPTH {
        let trimmed = input.trim();
        if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']')))
            && let Ok(mut parsed @ (Value::Object(_) | Value::Array(_))) =
                serde_json::from_str::<Value>(trimmed)
        {
            let changed = redact_json_value(&mut parsed, depth + 1);
            if changed && let Ok(serialized) = serde_json::to_string(&parsed) {
                return serialized;
            }
            return input.to_owned();
        }
    }

    // 2. 对混合文本中嵌入的顶层 JSON 对象片段执行结构化脱敏（线性扫描，无回溯）。
    let mut result = if depth < MAX_EMBEDDED_JSON_DEPTH && input.contains('{') {
        redact_embedded_json_objects(input, depth + 1)
    } else {
        input.to_owned()
    };

    // 2.5 裸 PEM 私钥块（含行号/缩进/diff 前缀及同行转义 PEM）按统一上限替换为 `[REDACTED]`（ADR-0008 / ADR-0015 第 5 节）。
    if result.contains(PEM_BEGIN_MARKER) {
        result = redact_pem_private_key_blocks(&result);
    }

    // 3. URL 内嵌 userinfo@ 与敏感查询参数清洗。
    if result.contains("://") {
        result = redact_urls_in_text(&result);
    }

    // 4. 固定前缀密钥模式（sk- / sk-ant- / ghp_ / gho_ / AIza / AKIA）。
    result = redact_prefixed_tokens(&result);

    // 5. Bearer 与 header/query/env 风格敏感键值对。
    result = redact_bearer_tokens(&result);
    result = redact_inline_key_values(&result);

    result
}

/// 扫描混合文本中的闭合 `{ ... }` 片段，对其中合法的 JSON 对象执行递归脱敏。
///
/// 通过扫描步数预算保证对大量未闭合 `{` 的恶意输入仍保持线性时间复杂度。
fn redact_embedded_json_objects(input: &str, next_depth: u8) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut scan_budget = input.len().saturating_mul(4).max(1024);
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'{'
            && scan_budget > 0
            && let Some(end) = find_balanced_json_object_end(bytes, i, &mut scan_budget)
        {
            let candidate = &input[i..=end];
            if let Ok(mut val @ Value::Object(_)) = serde_json::from_str::<Value>(candidate) {
                if redact_json_value(&mut val, next_depth)
                    && let Ok(serialized) = serde_json::to_string(&val)
                {
                    out.push_str(&serialized);
                } else {
                    out.push_str(candidate);
                }
                i = end + 1;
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

/// 在给定起点 `{` 处按 JSON 字符串与大括号嵌套规则寻找闭合 `}` 的字节下标。
fn find_balanced_json_object_end(
    bytes: &[u8],
    start: usize,
    scan_budget: &mut usize,
) -> Option<usize> {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;

    for (offset, &b) in bytes[start..].iter().enumerate() {
        if *scan_budget == 0 {
            return None;
        }
        *scan_budget -= 1;

        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

/// 仅清洗单个 URL 的内嵌 `userinfo@` 凭据段与敏感查询/片段参数，保留路径、主机与非敏感参数。
#[must_use]
pub fn redact_url(url: &str) -> String {
    let Some(scheme_pos) = url.find("://") else {
        return url.to_owned();
    };
    if !is_valid_url_scheme(&url[..scheme_pos]) {
        return url.to_owned();
    }

    let after_scheme = scheme_pos + 3;
    let rest = &url[after_scheme..];
    let authority_end_rel = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end_rel];
    let tail = &rest[authority_end_rel..];

    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..after_scheme]);

    // RFC 3986：authority 内最后一个 `@` 之前为 userinfo（可能含未编码 `@`）。
    if let Some(at_pos) = authority.rfind('@') {
        if at_pos > 0 {
            out.push_str(REDACTED);
        }
        out.push_str(&authority[at_pos..]);
    } else {
        out.push_str(authority);
    }

    // 拆分 path / ?query / #fragment，分别清洗 query 与 fragment 中的敏感键值对。
    let (path_and_query, fragment) = match tail.find('#') {
        Some(hash_pos) => (&tail[..hash_pos], Some(&tail[hash_pos + 1..])),
        None => (tail, None),
    };
    match path_and_query.find('?') {
        Some(q_pos) => {
            out.push_str(&path_and_query[..=q_pos]);
            out.push_str(&redact_query_string(&path_and_query[q_pos + 1..]));
        }
        None => out.push_str(path_and_query),
    }
    if let Some(frag) = fragment {
        out.push('#');
        if frag.contains('=') {
            out.push_str(&redact_query_string(frag));
        } else {
            out.push_str(frag);
        }
    }
    out
}

fn is_valid_url_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn redact_query_string(query: &str) -> String {
    query
        .split('&')
        .map(|pair| {
            let Some((key, val)) = pair.split_once('=') else {
                return pair.to_owned();
            };
            if is_sensitive_url_param_key(key) && !val.is_empty() && val != REDACTED {
                format!("{key}={REDACTED}")
            } else {
                pair.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// 扫描自由文本中出现的全部带 `://` 的 URL 并逐个执行 `redact_url`。
///
/// 识别 authority 阶段的 IPv6 字面量 `[...]` 并在转义反斜杠（如 `\"`、`\\`、`\n`）前停止，
/// 避免截断 IPv6 URL 或破坏转义 JSON 字符串结构。
fn redact_urls_in_text(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while let Some(rel) = input[cursor..].find("://") {
        let sep_pos = cursor + rel;
        let mut scheme_start = sep_pos;
        while scheme_start > cursor
            && (bytes[scheme_start - 1].is_ascii_alphanumeric()
                || matches!(bytes[scheme_start - 1], b'+' | b'-' | b'.'))
        {
            scheme_start -= 1;
        }
        let scheme = &input[scheme_start..sep_pos];
        if !is_valid_url_scheme(scheme) {
            out.push_str(&input[cursor..sep_pos + 3]);
            cursor = sep_pos + 3;
            continue;
        }

        let mut url_end = sep_pos + 3;
        let mut in_authority = true;
        let mut in_ipv6_brackets = false;
        while url_end < bytes.len() {
            let b = bytes[url_end];
            if !b.is_ascii() || b.is_ascii_whitespace() {
                break;
            }
            if is_escape_boundary(bytes, url_end) {
                break;
            }
            if in_ipv6_brackets {
                if b == b']' {
                    in_ipv6_brackets = false;
                    url_end += 1;
                    continue;
                }
                if b.is_ascii_hexdigit() || matches!(b, b':' | b'.' | b'%') {
                    url_end += 1;
                    continue;
                }
                break;
            }
            if in_authority
                && b == b'['
                && (url_end == sep_pos + 3 || bytes[url_end - 1] == b'@')
                && has_ipv6_closing_bracket(bytes, url_end)
            {
                in_ipv6_brackets = true;
                url_end += 1;
                continue;
            }
            if matches!(
                b,
                b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'}' | b',' | b';'
            ) {
                break;
            }
            if matches!(b, b'/' | b'?' | b'#') {
                in_authority = false;
            }
            url_end += 1;
        }
        // 避免吞掉句子末尾的英文句号。
        while url_end > sep_pos + 3 && bytes[url_end - 1] == b'.' {
            url_end -= 1;
        }

        out.push_str(&input[cursor..scheme_start]);
        out.push_str(&redact_url(&input[scheme_start..url_end]));
        cursor = url_end;
    }

    out.push_str(&input[cursor..]);
    out
}

fn has_ipv6_closing_bracket(bytes: &[u8], open_bracket: usize) -> bool {
    let mut i = open_bracket + 1;
    let mut has_colon = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b']' {
            return has_colon && i > open_bracket + 1;
        }
        if b == b':' {
            has_colon = true;
        } else if !(b.is_ascii_hexdigit() || matches!(b, b'.' | b'%')) {
            return false;
        }
        i += 1;
    }
    false
}

/// 识别日志/转义 JSON 中的反斜杠转义边界（如 `\"`、`\'`、`\\`、`\n`、`\r`、`\t`），
/// 防止未加引号扫描吞掉闭合转义引号的反斜杠。
fn is_escape_boundary(bytes: &[u8], idx: usize) -> bool {
    bytes[idx] == b'\\'
        && matches!(
            bytes.get(idx + 1),
            Some(b'"' | b'\'' | b'\\' | b'n' | b'r' | b't')
        )
}

fn is_word_boundary_before(bytes: &[u8], idx: usize) -> bool {
    idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_')
}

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

fn is_secret_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn is_sk_token_char(b: u8) -> bool {
    is_secret_token_char(b) || b == b'.'
}

/// 扫描 `sk-` / `sk-ant-` 令牌结尾：支持内嵌 `.`（如 `sk-proj.secret123`），但不吞句末连续英文句号。
fn scan_sk_token_end(bytes: &[u8], start: usize) -> usize {
    let mut end = scan_token_end(bytes, start, is_sk_token_char);
    while end > start && bytes[end - 1] == b'.' {
        end -= 1;
    }
    end
}

/// 清洗常见云/模型 API 密钥前缀（`sk-`、`sk-ant-`、`ghp_`、`gho_` 等、`AIza`、`AKIA`）。
fn redact_prefixed_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if is_word_boundary_before(bytes, i)
            && let Some(end) = match_prefixed_token(bytes, i)
        {
            out.push_str(REDACTED);
            i = end;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_prefixed_token(bytes: &[u8], start: usize) -> Option<usize> {
    let tail = &bytes[start..];

    if tail.starts_with(b"sk-ant-") {
        let end = scan_sk_token_end(bytes, start + 7);
        let body = &bytes[start + 7..end];
        if !body.is_empty() && body.iter().any(u8::is_ascii_alphanumeric) {
            return Some(end);
        }
    }
    if tail.starts_with(b"sk-") {
        let end = scan_sk_token_end(bytes, start + 3);
        let body = &bytes[start + 3..end];
        if body.len() >= 4 && body.iter().any(u8::is_ascii_alphanumeric) {
            return Some(end);
        }
    }
    for gh_prefix in [
        &b"github_pat_"[..],
        &b"ghp_"[..],
        &b"gho_"[..],
        &b"ghu_"[..],
        &b"ghs_"[..],
        &b"ghr_"[..],
    ] {
        if tail.starts_with(gh_prefix) {
            let body_start = start + gh_prefix.len();
            let end = scan_token_end(bytes, body_start, |b| {
                b.is_ascii_alphanumeric() || b == b'_'
            });
            if end - body_start >= 4 {
                return Some(end);
            }
        }
    }
    if tail.starts_with(b"AIza") {
        let end = scan_token_end(bytes, start + 4, is_secret_token_char);
        if end - (start + 4) >= 6 {
            return Some(end);
        }
    }
    if tail.starts_with(b"AKIA") {
        let end = scan_token_end(bytes, start + 4, |b| b.is_ascii_alphanumeric());
        if end - (start + 4) >= 8 {
            return Some(end);
        }
    }
    None
}

fn scan_token_end(bytes: &[u8], mut idx: usize, pred: impl Fn(u8) -> bool) -> usize {
    while idx < bytes.len() && pred(bytes[idx]) {
        idx += 1;
    }
    idx
}

/// 扫描并脱敏 `Bearer <token>`（支持未加引号、单/双引号、转义 `\"...\"` 以及截断未闭合引号）。
fn redact_bearer_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if is_word_boundary_before(bytes, i) && lower_bytes[i..].starts_with(b"bearer") {
            let after_kw = i + 6;
            if after_kw < bytes.len() && matches!(bytes[after_kw], b' ' | b'\t') {
                let mut pos = after_kw;
                while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                    pos += 1;
                }

                // 1. 转义双引号 `Bearer \"<token>\"`（含截断未闭合）。
                if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
                    if let Some(close_pos) = find_closing_escaped_dquote(bytes, pos + 2) {
                        out.push_str(&input[i..pos + 2]);
                        if close_pos > pos + 2 {
                            out.push_str(REDACTED);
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

                // 2. 普通引号 `Bearer "<token>"` / `Bearer '<token>'`（含多行与截断未闭合）。
                if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                    let quote = bytes[pos];
                    if let Some(close_quote) = find_closing_quote(bytes, pos + 1, quote) {
                        out.push_str(&input[i..=pos]);
                        if close_quote > pos + 1 {
                            out.push_str(REDACTED);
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

                // 3. 未加引号 token（在 `\"` / 中文 / 常见分隔符前停止）。
                let val_start = pos;
                let val_end = scan_unquoted_value_end(bytes, val_start);
                if val_end > val_start {
                    out.push_str(&input[i..val_start]);
                    out.push_str(REDACTED);
                    i = val_end;
                    continue;
                }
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

/// 扫描 `x-api-key[:=]<token>`、`authorization[:=]<token>` 与 `api_key=/token=/secret=/password=` 参数串。
fn redact_inline_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if let Some((key_name, after_sep)) = match_sensitive_kv_prefix(bytes, lower_bytes, i) {
            let mut pos = after_sep;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }

            // 1. 兼容日志中转义的 JSON 字符串值（如 `\"api_key\": \"secret\"`，含截断未闭合）。
            if pos + 1 < bytes.len() && bytes[pos] == b'\\' && bytes[pos + 1] == b'"' {
                if let Some(close_pos) = find_closing_escaped_dquote(bytes, pos + 2) {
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
                if let Some(close_quote) = find_closing_quote(bytes, pos + 1, quote) {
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
                        && let Some(next_pos) =
                            redact_quoted_auth_scheme_credential(bytes, input, i, val_end, &mut out)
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
        if let Some(close_pos) = find_closing_escaped_dquote(bytes, pos + 2) {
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
        if let Some(close_quote) = find_closing_quote(bytes, pos + 1, quote) {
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
fn match_sensitive_kv_prefix(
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

fn is_simple_auth_scheme(word: &str) -> bool {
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

/// 查找匹配的闭合引号；单行优先，PEM 块仅认 `-----END ...-----` 后的紧邻引号，
/// 非 PEM 跨行遇到下一行的新字段起引号或成对字符串起引号时返回 `None`，交由行尾截断路径处理。
fn find_closing_quote(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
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
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'\n' || b == b'\r' {
            crossed_newline = true;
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
/// 与 `find_closing_quote` 对称：支持单行与 PEM 块，并在跨行遇下一行新起引号时拒绝窃取。
fn find_closing_escaped_dquote(bytes: &[u8], start: usize) -> Option<usize> {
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
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            crossed_newline = true;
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
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// 判断跨行后遇到的普通引号是否属于下一行的新起引号（值起引号、键起引号或成对字面量起引号）。
fn is_next_line_opening_quote(bytes: &[u8], quote_pos: usize, quote: u8) -> bool {
    looks_like_new_kv_opening_quote(bytes, quote_pos)
        || looks_like_quoted_kv_key(bytes, quote_pos, quote)
        || count_remaining_unescaped_quotes_in_line(bytes, quote_pos + 1, quote) % 2 == 1
}

/// 判断跨行后遇到的转义引号 `\"` 是否属于下一行的新起引号。
fn is_next_line_opening_escaped_dquote(bytes: &[u8], backslash_pos: usize) -> bool {
    looks_like_new_kv_opening_quote(bytes, backslash_pos)
        || looks_like_escaped_quoted_kv_key(bytes, backslash_pos)
        || count_remaining_escaped_dquotes_in_line(bytes, backslash_pos + 2) % 2 == 1
}

/// 判断引号是否紧跟在 `=` 或 `:` 之后（即下一行 `key="...` 的值起引号）。
fn looks_like_new_kv_opening_quote(bytes: &[u8], quote_pos: usize) -> bool {
    let mut p = quote_pos;
    while p > 0 && matches!(bytes[p - 1], b' ' | b'\t') {
        p -= 1;
    }
    p > 0 && matches!(bytes[p - 1], b'=' | b':')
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
fn scan_unclosed_quoted_end(bytes: &[u8], start: usize) -> usize {
    if bytes[start..].starts_with(b"-----BEGIN ") {
        return scan_unquoted_pem_end(bytes, start);
    }
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    i
}

fn scan_unquoted_pem_end(bytes: &[u8], start: usize) -> usize {
    // 非 PRIVATE KEY 的键值后 PEM 同样受 400 行 / 32 KiB 上限约束，不预读上限之外的 END。
    let mut i = start;
    // 先走完 BEGIN 所在行。
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        if bytes[i..].starts_with(PEM_END_MARKER.as_bytes()) {
            return scan_pem_end_line_suffix(bytes, i);
        }
        i += 1;
    }
    let mut lines_after_begin = 0usize;
    let mut bytes_after_begin = 0usize;
    while i < bytes.len() {
        let line_start = skip_single_line_ending(bytes, i);
        if line_start == bytes.len() {
            return bytes.len();
        }
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let next_pos = skip_single_line_ending(bytes, line_end);
        let line = &bytes[line_start..line_end];
        if let Some(rel) = find_subslice(line, PEM_END_MARKER.as_bytes()) {
            return scan_pem_end_line_suffix(bytes, line_start + rel);
        }
        lines_after_begin += 1;
        bytes_after_begin += next_pos - line_start;
        if lines_after_begin >= PEM_MAX_SUPPRESS_LINES
            || bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
        {
            return line_end;
        }
        i = line_end;
    }
    bytes.len()
}

fn scan_pem_end_line_suffix(bytes: &[u8], end_marker_pos: usize) -> usize {
    let mut i = end_marker_pos + PEM_END_MARKER.len();
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
        if bytes[end_marker_pos..i].ends_with(b"-----") {
            return i;
        }
    }
    i
}

fn skip_single_line_ending(bytes: &[u8], pos: usize) -> usize {
    if pos >= bytes.len() {
        return pos;
    }
    if bytes[pos] == b'\r' {
        if bytes.get(pos + 1) == Some(&b'\n') {
            pos + 2
        } else {
            pos + 1
        }
    } else if bytes[pos] == b'\n' {
        pos + 1
    } else {
        pos
    }
}

/// 敏感键后未闭合多行引号的定界形态：普通单/双引号或日志转义双引号（`\"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretQuote {
    Plain(char),
    EscapedDouble,
}

/// 判断单行中是否存在 PEM 私钥块起始标记（`-----BEGIN ` 且头含 `PRIVATE KEY`），返回其字节偏移。
fn pem_private_key_begin_offset(line: &str) -> Option<usize> {
    let mut cursor = 0;
    while let Some(rel) = line[cursor..].find(PEM_BEGIN_MARKER) {
        let pos = cursor + rel;
        let after_begin = &line[pos + PEM_BEGIN_MARKER.len()..];
        let header_end = after_begin.find("-----").unwrap_or(after_begin.len());
        if after_begin[..header_end].contains(PEM_PRIVATE_KEY_TAG) {
            return Some(pos);
        }
        cursor = pos + PEM_BEGIN_MARKER.len();
    }
    None
}

/// 查找单行中首个 PEM 结束标记 `-----END ...-----` 结束后的字节偏移。
#[must_use]
pub fn pem_end_marker_end_offset(line: &str) -> Option<usize> {
    let end_rel = line.find(PEM_END_MARKER)?;
    Some(scan_pem_end_line_suffix(line.as_bytes(), end_rel))
}

/// 按行切分文本并保留每行精确行尾（`\r\n`、`\n`、`\r` 或末行空串）。
fn split_lines_preserving_endings(input: &str) -> Vec<(&str, &str)> {
    let bytes = input.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            let end_len = if bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            lines.push((&input[start..i], &input[i..i + end_len]));
            i += end_len;
            start = i;
        } else if bytes[i] == b'\n' {
            lines.push((&input[start..i], &input[i..=i]));
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        lines.push((&input[start..], ""));
    }
    lines
}

/// 扫描单行中全部完整的内联 PEM 私钥片段并替换为 `[REDACTED]`；
/// 若行尾还开启了无同行 END 的跨行 PEM 私钥块，返回 `(前缀替换结果, Some(未闭合 BEGIN 字节偏移))`。
#[must_use]
pub fn scan_pem_line_inline(content: &str) -> (String, Option<usize>) {
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0;
    while let Some(begin_rel) = pem_private_key_begin_offset(&content[cursor..]) {
        let begin_pos = cursor + begin_rel;
        if let Some(end_rel) = pem_end_marker_end_offset(&content[begin_pos..]) {
            out.push_str(&content[cursor..begin_pos]);
            out.push_str(REDACTED);
            cursor = begin_pos + end_rel;
        } else {
            out.push_str(&content[cursor..begin_pos]);
            return (out, Some(begin_pos));
        }
    }
    out.push_str(&content[cursor..]);
    (out, None)
}

/// 裸 PEM 私钥块与带前缀/缩进/diff 前缀的 PEM 私钥块整块脱敏（ADR-0015 第 5 节）。
///
/// 块边界与 `src-tauri::stream_redact` 实时抑制态完全一致：
/// 结束于“含 `-----END ` 的行”与“BEGIN 之后满 400 行或累计 32 KiB”中先到者，不预读上限之外的 END。
/// 若同一行先出现完整内联 PEM 再开启跨行 BEGIN，或 END 标记尾部紧跟新 BEGIN，均继续进入下一段抑制态。
fn redact_pem_private_key_blocks(input: &str) -> String {
    let lines = split_lines_preserving_endings(input);
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;

    while idx < lines.len() {
        let (content, ending) = lines[idx];
        let (prefix_redacted, unclosed_begin) = scan_pem_line_inline(content);
        if unclosed_begin.is_none() {
            out.push_str(&prefix_redacted);
            out.push_str(ending);
            idx += 1;
            continue;
        }

        out.push_str(&prefix_redacted);
        out.push_str(REDACTED);

        let mut j = idx + 1;
        let mut lines_after_begin = 0usize;
        let mut bytes_after_begin = 0usize;
        let mut closed_with_tail = false;

        while j < lines.len() {
            let (next_content, next_ending) = lines[j];
            if let Some(end_pos) = pem_end_marker_end_offset(next_content) {
                let (tail_redacted, next_unclosed) = scan_pem_line_inline(&next_content[end_pos..]);
                if next_unclosed.is_some() {
                    if !tail_redacted.is_empty() {
                        out.push_str(&tail_redacted);
                        out.push_str(REDACTED);
                    }
                    lines_after_begin = 0;
                    bytes_after_begin = 0;
                    j += 1;
                    continue;
                }
                out.push_str(&tail_redacted);
                out.push_str(next_ending);
                j += 1;
                closed_with_tail = true;
                break;
            }
            lines_after_begin += 1;
            bytes_after_begin += next_content.len() + next_ending.len();
            if lines_after_begin >= PEM_MAX_SUPPRESS_LINES
                || bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
            {
                out.push_str(next_ending);
                j += 1;
                closed_with_tail = true;
                break;
            }
            j += 1;
        }

        if !closed_with_tail {
            // 到达文本末尾仍未遇 END 或上限：保留末行原有的行尾形态（无换行时不强加换行）。
            let last_ending = lines[j - 1].1;
            out.push_str(last_ending);
        }
        idx = j;
    }

    out
}

/// 判断单行中是否存在敏感键（或 `Bearer`）后紧跟的未闭合引号值，返回待闭合的引号形态（普通引号或 `\"`）。
#[must_use]
pub fn unclosed_secret_quote(line: &str) -> Option<SecretQuote> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let bytes = trimmed.as_bytes();
    let lower = trimmed.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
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
                    if let Some(close) = find_closing_escaped_dquote(bytes, pos + 2) {
                        i = close + 2;
                        continue;
                    }
                    return Some(SecretQuote::EscapedDouble);
                }
                if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                    let quote = bytes[pos];
                    if let Some(close) = find_closing_quote(bytes, pos + 1, quote) {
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
                if let Some(close) = find_closing_escaped_dquote(bytes, pos + 2) {
                    i = close + 2;
                    continue;
                }
                return Some(SecretQuote::EscapedDouble);
            }
            if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                let quote = bytes[pos];
                if let Some(close) = find_closing_quote(bytes, pos + 1, quote) {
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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// 仅吞掉 ASCII token 字符，遇空白、常见定界符、转义反斜杠边界或非 ASCII 多字节字符（如中文）立即停止。
fn scan_unquoted_value_end(bytes: &[u8], mut idx: usize) -> usize {
    if bytes[idx..].starts_with(REDACTED.as_bytes()) {
        return idx + REDACTED.len();
    }
    while idx < bytes.len()
        && bytes[idx].is_ascii()
        && !bytes[idx].is_ascii_whitespace()
        && !is_escape_boundary(bytes, idx)
        && !matches!(
            bytes[idx],
            b'"' | b'\'' | b',' | b'}' | b')' | b']' | b'&' | b';' | b'#' | b'<' | b'>'
        )
    {
        idx += 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, REDACTED, SecretQuote, redact_json_value,
        redact_text_with_depth as redact_text, redact_url, unclosed_secret_quote,
    };

    #[test]
    fn redacts_all_adr_sensitive_json_keys_case_and_separator_insensitively() {
        let mut val = json!({
            "api_key": "k1",
            "apikey": "k2",
            "API-KEY": "k3",
            "x-api-key": "k4",
            "X_API_KEY": "k5",
            "Authorization": "Bearer k6",
            "auth_token": "k7",
            "access-token": "k8",
            "refreshToken": "k9",
            "id_token": "k10",
            "secret": "k11",
            "client_secret": "k12",
            "password": "k13",
            "passwd": "k14",
            "private_key": "k15",
            "credential": {"nested": "k16"},
            "session_token": "k17",
            "bearer_token": "k18",
            "null_secret": null,
            "api_key_null_check": {"password": null, "count": 3},
            "arr": [{"secret": 12345}, {"safe": "ok"}],
            "token_count": 99
        });

        let changed = redact_json_value(&mut val, 0);
        assert!(changed);
        for key in [
            "api_key",
            "apikey",
            "API-KEY",
            "x-api-key",
            "X_API_KEY",
            "Authorization",
            "auth_token",
            "access-token",
            "refreshToken",
            "id_token",
            "secret",
            "client_secret",
            "password",
            "passwd",
            "private_key",
            "credential",
            "session_token",
            "bearer_token",
        ] {
            assert_eq!(
                val[key],
                Value::String(REDACTED.into()),
                "键 `{key}` 未脱敏"
            );
        }
        assert!(val["api_key_null_check"]["password"].is_null());
        assert_eq!(val["api_key_null_check"]["count"], 3);
        assert_eq!(val["arr"][0]["secret"], REDACTED);
        assert_eq!(val["arr"][1]["safe"], "ok");
        assert_eq!(val["token_count"], 99);
    }

    #[test]
    fn redacts_inline_tokens_headers_params_and_preserves_utf8_and_non_secrets() {
        let raw = concat!(
            "sk-ant-api03-aaaa1111 ",
            "sk-proj-bbbb2222 ",
            "ghp_cccc3333 ",
            "gho_dddd4444 ",
            "AIzaSyeeee5555 ",
            "AKIAFFFF66667777 ",
            "Bearer gggg8888 ",
            "Authorization: Basic hhhh9999 ",
            "x-api-key: iiii0000 ",
            "authorization=jjjj1111 ",
            "--api-key=kkkk2222 ",
            "token=llll3333&secret=mmmm4444&password=nnnn5555&max_tokens=4096 ",
            "Bearer oooo6666中文尾巴 ",
            "task-12345678 dev@example.com"
        );
        let cleaned = redact_text(raw, 0);
        for secret in [
            "aaaa1111",
            "bbbb2222",
            "cccc3333",
            "dddd4444",
            "eeee5555",
            "AKIAFFFF66667777",
            "gggg8888",
            "hhhh9999",
            "iiii0000",
            "jjjj1111",
            "kkkk2222",
            "llll3333",
            "mmmm4444",
            "nnnn5555",
            "oooo6666",
        ] {
            assert!(!cleaned.contains(secret), "残留密钥 `{secret}`: {cleaned}");
        }
        assert!(
            cleaned.contains("max_tokens=4096"),
            "误伤 max_tokens: {cleaned}"
        );
        assert!(cleaned.contains("中文尾巴"), "吞掉紧邻中文: {cleaned}");
        assert!(
            cleaned.contains("task-12345678"),
            "误伤普通 task- 词: {cleaned}"
        );
        assert!(
            cleaned.contains("dev@example.com"),
            "误伤邮箱地址: {cleaned}"
        );

        // 幂等性：重复脱敏不改变结果。
        assert_eq!(redact_text(&cleaned, 0), cleaned);

        // 大量未闭合 `{` 仍线性结束并脱敏尾部凭据。
        let many_braces = format!("{} password=tail_pwd", "{".repeat(500));
        let braces_cleaned = redact_text(&many_braces, 0);
        assert!(!braces_cleaned.contains("tail_pwd"));
        assert!(braces_cleaned.ends_with("password=[REDACTED]"));
    }

    #[test]
    fn redacts_custom_and_multi_part_authorization_schemes_consistently() {
        assert_eq!(
            redact_text(
                "curl -H 'Authorization: ApiKey prod_elastic_secret_99' https://es.internal",
                0
            ),
            "curl -H 'Authorization: [REDACTED]' https://es.internal"
        );
        assert_eq!(
            redact_text("Authorization: Bot MTk4NjIy.secret", 0),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_text("Authorization: SSWS 00okta_secret_token -X GET", 0),
            "Authorization: [REDACTED] -X GET"
        );
        assert_eq!(
            redact_text(
                "Authorization: Digest username=\"alice\", realm=\"api\", response=\"secret_hash\"",
                0
            ),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_text(
                "Authorization: AWS4-HMAC-SHA256 Credential=EXAMPLE/20261202/us-east-1/s3/aws4_request, SignedHeaders=host, Signature=deadbeef0123",
                0
            ),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_text("Authorization: Bearer tok_keep_scheme", 0),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            redact_text("Authorization: \"ApiKey quoted_elastic_99\"", 0),
            "Authorization: \"[REDACTED]\""
        );
    }

    #[test]
    fn redacts_multiline_pem_and_truncated_unclosed_quoted_values() {
        let pem = "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG\n-----END PRIVATE KEY-----\" ok=1";
        assert_eq!(redact_text(pem, 0), "private_key=\"[REDACTED]\" ok=1");

        let truncated_pem = "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG";
        assert_eq!(redact_text(truncated_pem, 0), "private_key=\"[REDACTED]");

        assert_eq!(
            redact_text("Bearer \"eyJ_truncated_secret", 0),
            "Bearer \"[REDACTED]"
        );
        assert_eq!(
            redact_text("api_key=\"truncated_key", 0),
            "api_key=\"[REDACTED]"
        );
        assert_eq!(
            redact_text("api_key=\"truncated_key\nnext=ok", 0),
            "api_key=\"[REDACTED]\nnext=ok"
        );
        assert_eq!(
            redact_text("api_key=\"truncated_key\nnext=\"keep_me\"", 0),
            "api_key=\"[REDACTED]\nnext=\"keep_me\""
        );
        assert_eq!(
            redact_text("secret=\"multi\nline_secret\" tail=1", 0),
            "secret=\"[REDACTED]\" tail=1"
        );
        // 首行未闭合引号紧接下一行带引号敏感键时，绝不窃取下一行起引号导致第二行密钥明文泄漏。
        assert_eq!(
            redact_text("Bearer \"trunc_1\n\"password\": \"secret_2\"", 0),
            "Bearer \"[REDACTED]\n\"password\": \"[REDACTED]\""
        );
        assert_eq!(
            redact_text("api_key=\"trunc_1\n{\"password\": \"secret_2", 0),
            "api_key=\"[REDACTED]\n{\"password\": \"[REDACTED]"
        );
        assert_eq!(
            redact_text(
                "raw1: \\\"api_key\\\": \\\"trunc_1\nraw2: \\\"password\\\": \\\"secret_2\\\"",
                0
            ),
            "raw1: \\\"api_key\\\": \\\"[REDACTED]\nraw2: \\\"password\\\": \\\"[REDACTED]\\\""
        );
        assert_eq!(
            redact_text(
                "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEv_PEM\n-----END PRIVATE KEY-----\n\"password\": \"after_pem_secret\"",
                0
            ),
            "private_key=\"[REDACTED]\n\"password\": \"[REDACTED]\""
        );
    }

    #[test]
    fn redacts_escaped_json_logs_and_escaped_bearer_preserving_structure() {
        let escaped_log = r#"raw: \"api_key\": \"esc_secret_1\", \"authorization\": \"Bearer esc_secret_2\", \"url\": \"https://u:p@host/p?token=sec\" Bearer \"leaked_tok_123\" Bearer "quoted space tok""#;
        assert_eq!(
            redact_text(escaped_log, 0),
            r#"raw: \"api_key\": \"[REDACTED]\", \"authorization\": \"Bearer [REDACTED]\", \"url\": \"https://[REDACTED]@host/p?token=[REDACTED]\" Bearer \"[REDACTED]\" Bearer "[REDACTED]""#
        );

        let escaped_truncated = r#"Bearer \"trunc_esc_tok"#;
        assert_eq!(redact_text(escaped_truncated, 0), r#"Bearer \"[REDACTED]"#);
    }

    #[test]
    fn redacts_url_userinfo_ipv6_and_sensitive_query_params_only() {
        let u1 = "https://alice:s3cr3t@api.example.com:8443/v1/img?token=tok1&api_key=ak2&width=800#access_token=frag3";
        assert_eq!(
            redact_url(u1),
            "https://[REDACTED]@api.example.com:8443/v1/img?token=[REDACTED]&api_key=[REDACTED]&width=800#access_token=[REDACTED]"
        );

        let clean = "https://cdn.example.com/photos/cat.png?width=640&format=webp#top";
        assert_eq!(redact_url(clean), clean);

        let ipv6_text = "fetched https://[::1]:8080/callback?accesstoken=secret_99&keep=1 and [https://u:p@[2001:db8::1]/img?token=t2]";
        assert_eq!(
            redact_text(ipv6_text, 0),
            "fetched https://[::1]:8080/callback?accesstoken=[REDACTED]&keep=1 and [https://[REDACTED]@[2001:db8::1]/img?token=[REDACTED]]"
        );
    }

    #[test]
    fn redacts_sk_tokens_with_embedded_dots_and_preserves_trailing_period() {
        assert_eq!(
            redact_text("token sk-proj.secret123 failed.", 0),
            "token [REDACTED] failed."
        );
        assert_eq!(
            redact_text("bad key sk-ant-api03.v2.secret99.", 0),
            "bad key [REDACTED]."
        );
        assert_eq!(
            redact_text("see sk-123456. next sentence", 0),
            "see [REDACTED]. next sentence"
        );
        // 含内嵌点号但不含字母数字的片段不误伤。
        assert_eq!(redact_text("prefix sk-.... tail", 0), "prefix sk-.... tail");
    }

    #[test]
    fn redacts_quoted_authorization_scheme_credentials_and_detects_unclosed() {
        assert_eq!(
            redact_text("Authorization: Bearer \"quoted_auth_bearer_89\"", 0),
            "Authorization: Bearer \"[REDACTED]\""
        );
        assert_eq!(
            redact_text("Authorization: Basic 'quoted_basic_90'", 0),
            "Authorization: Basic '[REDACTED]'"
        );
        assert_eq!(
            redact_text(r#"Authorization: Basic \"escaped_basic_91\""#, 0),
            r#"Authorization: Basic \"[REDACTED]\""#
        );
        assert_eq!(
            redact_text("Authorization: Token 'quoted_token_92'", 0),
            "Authorization: Token '[REDACTED]'"
        );
        // 未闭合单引号、双引号与转义双引号兜底分支（截断到行尾，不吞下一行正常键值）
        assert_eq!(
            redact_text("Authorization: Basic 'open_basic\nnext=ok", 0),
            "Authorization: Basic '[REDACTED]\nnext=ok"
        );
        assert_eq!(
            redact_text("Authorization: Token \"open_token\nnext=ok", 0),
            "Authorization: Token \"[REDACTED]\nnext=ok"
        );
        assert_eq!(
            redact_text(r#"Authorization: Basic \"open_escaped"#, 0),
            r#"Authorization: Basic \"[REDACTED]"#
        );
        assert_eq!(
            redact_text("Authorization: Basic \\\"open_escaped\nnext=ok", 0),
            "Authorization: Basic \\\"[REDACTED]\nnext=ok"
        );
        assert_eq!(
            unclosed_secret_quote("Authorization: Basic 'open_basic"),
            Some(SecretQuote::Plain('\''))
        );
        assert_eq!(
            unclosed_secret_quote(r#"Authorization: Basic \"open_escaped"#),
            Some(SecretQuote::EscapedDouble)
        );
        assert_eq!(
            unclosed_secret_quote("Authorization: Token \"open_token"),
            Some(SecretQuote::Plain('"'))
        );
    }

    #[test]
    fn redacts_bare_inline_prefixed_and_pgp_pem_private_key_blocks() {
        // 1. 裸 PEM 私钥块（无敏感键前缀，如 cat ~/.ssh/id_rsa）
        let bare = concat!(
            "before\n",
            "-----BEGIN OPENSSH PRIVATE KEY-----\n",
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n",
            "QyNTUxOQAAACBfakeBodyLineTwoShouldNotAppear1234567890\n",
            "-----END OPENSSH PRIVATE KEY-----\n",
            "after\n"
        );
        let bare_clean = redact_text(bare, 0);
        assert_eq!(bare_clean, "before\n[REDACTED]\nafter\n");
        assert!(!bare_clean.contains("b3BlbnNzaC"));
        assert!(!bare_clean.contains("fakeBodyLineTwo"));

        // 2. 同行 JSON 转义 PEM（\n 为字面量）后接普通字段行
        let inline_json = concat!(
            "\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEv_INLINE_SECRET_BODY\\n-----END PRIVATE KEY-----\\n\",\n",
            "\"client_email\": \"a@b.c\"\n"
        );
        let inline_clean = redact_text(inline_json, 0);
        assert!(!inline_clean.contains("MIIEv_INLINE_SECRET_BODY"));
        assert!(inline_clean.contains("\"private_key\": \"[REDACTED]\""));
        assert!(inline_clean.contains("\"client_email\": \"a@b.c\""));

        // 2b. 无键前缀的同行裸转义 PEM 同样脱敏
        let bare_inline = "note -----BEGIN RSA PRIVATE KEY-----\\nBARE_INLINE_BODY\\n-----END RSA PRIVATE KEY----- tail";
        assert_eq!(redact_text(bare_inline, 0), "note [REDACTED] tail");

        // 3. 三种前缀变体：file_read 行号、YAML 缩进、git diff +/-
        let line_numbered = concat!(
            "1| header\n",
            "2| -----BEGIN RSA PRIVATE KEY-----\n",
            "3| MIIE_LINE_NUMBERED_BODY_SECRET\n",
            "4| -----END RSA PRIVATE KEY-----\n",
            "5| footer\n"
        );
        let ln_clean = redact_text(line_numbered, 0);
        assert!(!ln_clean.contains("MIIE_LINE_NUMBERED_BODY_SECRET"));
        assert!(ln_clean.contains("1| header\n2| [REDACTED]\n5| footer\n"));

        let yaml_indented = concat!(
            "tls_key: |\n",
            "  -----BEGIN PRIVATE KEY-----\n",
            "  MIIE_YAML_INDENTED_SECRET\n",
            "  -----END PRIVATE KEY-----\n",
            "next: ok\n"
        );
        let yaml_clean = redact_text(yaml_indented, 0);
        assert!(!yaml_clean.contains("MIIE_YAML_INDENTED_SECRET"));
        assert_eq!(yaml_clean, "tls_key: |\n  [REDACTED]\nnext: ok\n");

        let diff_prefixed = concat!(
            " context-before\n",
            "+-----BEGIN EC PRIVATE KEY-----\n",
            "+MHcCAQEE_DIFF_SECRET_LINE\n",
            "+-----END EC PRIVATE KEY-----\n",
            "-keep-deleted\n"
        );
        let diff_clean = redact_text(diff_prefixed, 0);
        assert!(!diff_clean.contains("MHcCAQEE_DIFF_SECRET_LINE"));
        assert_eq!(diff_clean, " context-before\n+[REDACTED]\n-keep-deleted\n");

        // 4. 约 110 行 PGP PRIVATE KEY BLOCK 整块替换（低于 400 行 / 32 KiB 上限）
        let mut pgp = String::from("export:\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n");
        for i in 0..108 {
            pgp.push_str(&format!(
                "lQOYBFPGPSECRETBODY{i:03}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"
            ));
        }
        pgp.push_str("-----END PGP PRIVATE KEY BLOCK-----\nafter_pgp\n");
        let pgp_clean = redact_text(&pgp, 0);
        assert_eq!(pgp_clean, "export:\n[REDACTED]\nafter_pgp\n");
        assert!(!pgp_clean.contains("PGPSECRETBODY"));
        assert!(!pgp_clean.contains("END PGP"));
    }

    #[test]
    fn bare_pem_respects_line_and_byte_caps_and_ignores_distant_end() {
        // 1. BEGIN 无 END 后接 420 行普通文本：BEGIN 后 400 行被抑制，第 401..=420 行（含 done）照常保留。
        let mut no_end = String::from("head\n-----BEGIN PRIVATE KEY-----\n");
        for i in 1..=419 {
            no_end.push_str(&format!("normal-line-{i}\n"));
        }
        no_end.push_str("done\n");
        let clean = redact_text(&no_end, 0);
        assert!(clean.starts_with("head\n[REDACTED]\nnormal-line-401\n"));
        assert!(!clean.contains("normal-line-1\n"));
        assert!(!clean.contains(&format!("normal-line-{PEM_MAX_SUPPRESS_LINES}\n")));
        assert!(clean.ends_with("normal-line-419\ndone\n"));

        // 2. 残缺 BEGIN 之后 1000 行才出现无关 END：不预读上限外 END，只替换前 400 行。
        let mut distant_end = String::from("-----BEGIN PRIVATE KEY-----\n");
        for i in 1..=1000 {
            distant_end.push_str(&format!("row-{i}\n"));
        }
        distant_end.push_str("-----END PRIVATE KEY-----\ntail\n");
        let distant_clean = redact_text(&distant_end, 0);
        assert!(!distant_clean.contains("row-400\n"));
        assert!(distant_clean.contains("row-401\n"));
        assert!(distant_clean.contains("row-1000\n"));
        assert!(distant_clean.contains("-----END PRIVATE KEY-----\ntail\n"));

        // 3. 32 KiB 字节上限：每行 4096 字节（含换行），8 行正好满 32 KiB，第 9、10 行照常保留。
        let mut byte_capped = String::from("-----BEGIN PRIVATE KEY-----\n");
        let chunk = format!("{}\n", "B".repeat(4095));
        assert_eq!(chunk.len(), 4096);
        assert_eq!(chunk.len() * 8, PEM_MAX_SUPPRESS_BYTES);
        for _ in 0..8 {
            byte_capped.push_str(&chunk);
        }
        byte_capped.push_str("line-after-32k-cap-1\nline-after-32k-cap-2\n");
        let byte_clean = redact_text(&byte_capped, 0);
        assert_eq!(
            byte_clean,
            "[REDACTED]\nline-after-32k-cap-1\nline-after-32k-cap-2\n"
        );

        // 4. 非私钥 PEM（如公钥证书）不触发裸 PEM 脱敏。
        let cert = "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END CERTIFICATE-----\n";
        assert_eq!(redact_text(cert, 0), cert);

        // 5. 两把 PEM 共享 `-----END ...----------BEGIN ...-----` 行，以及同行内联 PEM 后紧跟跨行 BEGIN：第二把私钥正文均不得泄露。
        let chained = concat!(
            "-----BEGIN PRIVATE KEY-----\n",
            "MIIE_FIRST_CHAINED_SECRET\n",
            "-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----\n",
            "MIIE_SECOND_CHAINED_SECRET\n",
            "-----END PRIVATE KEY-----\n",
            "after_chained\n"
        );
        let chained_clean = redact_text(chained, 0);
        assert!(!chained_clean.contains("MIIE_FIRST_CHAINED_SECRET"));
        assert!(!chained_clean.contains("MIIE_SECOND_CHAINED_SECRET"));
        assert!(chained_clean.contains("[REDACTED]"));
        assert!(chained_clean.ends_with("after_chained\n"));

        let inline_then_multiline = concat!(
            "note -----BEGIN PRIVATE KEY-----\\nMIIE_INLINE_ONE\\n-----END PRIVATE KEY----- -----BEGIN PRIVATE KEY-----\n",
            "MIIE_MULTILINE_TWO_SECRET\n",
            "-----END PRIVATE KEY-----\n",
            "after_inline_multi\n"
        );
        let inline_multi_clean = redact_text(inline_then_multiline, 0);
        assert!(!inline_multi_clean.contains("MIIE_INLINE_ONE"));
        assert!(!inline_multi_clean.contains("MIIE_MULTILINE_TWO_SECRET"));
        assert!(inline_multi_clean.starts_with("note [REDACTED] "));
        assert!(inline_multi_clean.ends_with("after_inline_multi\n"));
    }

    #[test]
    fn unclosed_secret_quote_matches_only_open_quoted_values_after_sensitive_keys() {
        // 正例：敏感键与 Bearer 后未闭合单/双引号与转义双引号。
        assert_eq!(
            unclosed_secret_quote("password=\"abc\n"),
            Some(SecretQuote::Plain('"'))
        );
        assert_eq!(
            unclosed_secret_quote("password='abc"),
            Some(SecretQuote::Plain('\''))
        );
        assert_eq!(
            unclosed_secret_quote("export API_KEY=\"part1\r\n"),
            Some(SecretQuote::Plain('"'))
        );
        assert_eq!(
            unclosed_secret_quote("\"client_secret\": \"line1"),
            Some(SecretQuote::Plain('"'))
        );
        assert_eq!(
            unclosed_secret_quote("Authorization: Bearer \"eyJabc"),
            Some(SecretQuote::Plain('"'))
        );
        assert_eq!(
            unclosed_secret_quote("password=\"escaped \\\" still_open"),
            Some(SecretQuote::Plain('"'))
        );
        assert_eq!(
            unclosed_secret_quote("api_key=\"ok\" secret='open"),
            Some(SecretQuote::Plain('\''))
        );
        assert_eq!(
            unclosed_secret_quote("raw: \\\"password\\\": \\\"open"),
            Some(SecretQuote::EscapedDouble)
        );
        assert_eq!(
            unclosed_secret_quote("Authorization: Bearer \\\"escaped_open"),
            Some(SecretQuote::EscapedDouble)
        );

        // 反例：已闭合引号、未加引号、同行 JSON 转义 PEM、非敏感键与复合词。
        assert_eq!(unclosed_secret_quote("password=\"closed\"\n"), None);
        assert_eq!(
            unclosed_secret_quote("password=\"escaped \\\" closed\""),
            None
        );
        assert_eq!(
            unclosed_secret_quote("raw: \\\"password\\\": \\\"closed\\\""),
            None
        );
        assert_eq!(unclosed_secret_quote("password=unquoted_value"), None);
        assert_eq!(unclosed_secret_quote("note=\"unclosed non secret"), None);
        assert_eq!(unclosed_secret_quote("max_tokens=\"unclosed"), None);
        assert_eq!(unclosed_secret_quote("my-token=\"unclosed"), None);
        assert_eq!(
            unclosed_secret_quote(
                "\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIE\\n-----END PRIVATE KEY-----\\n\","
            ),
            None
        );
    }
}
