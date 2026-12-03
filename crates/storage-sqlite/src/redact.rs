//! Trace 工具调用入参与出参的强制脱敏规则（见 ADR-0008 第 5 节）。
//!
//! 脱敏仅作用于写入 `traces.tool_calls_json` 前的 `TraceToolRecord`：
//! 1. 深层 JSON 敏感键递归替换（忽略大小写与 `-`/`_` 分隔符，`null` 保持原样）；
//! 2. 混合文本中的内嵌 JSON 对象及内联凭据模式清洗；
//! 3. `ImageSource::Url` 仅清洗 URL 内嵌 `userinfo@` 与敏感查询参数，`ImageSource::Base64` 原样保留。

use agent_core::{ImageSource, ToolOutput, ToolResultContent, TraceToolRecord};
use serde_json::Value;

/// 脱敏后统一替换占位符。
pub(crate) const REDACTED: &str = "[REDACTED]";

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

/// 对整批 `TraceToolRecord` 执行深拷贝脱敏，返回可直接落盘的新副本。
pub(crate) fn redact_tool_records(records: &[TraceToolRecord]) -> Vec<TraceToolRecord> {
    records.iter().map(redact_tool_record).collect()
}

pub(crate) fn redact_tool_record(record: &TraceToolRecord) -> TraceToolRecord {
    let mut arguments = record.arguments.clone();
    redact_json_value(&mut arguments, 0);

    TraceToolRecord {
        tool_use_id: record.tool_use_id.clone(),
        tool_name: record.tool_name.clone(),
        arguments,
        output: redact_tool_output(&record.output),
        duration_ms: record.duration_ms,
        status: record.status,
    }
}

/// 工具输出深拷贝脱敏：文本清洗内联凭据，URL 图片清洗 userinfo 与敏感查询参数，Base64 原样保留。
pub(crate) fn redact_tool_output(output: &ToolOutput) -> ToolOutput {
    let content = output
        .content
        .iter()
        .map(|item| match item {
            ToolResultContent::Text(text) => ToolResultContent::Text(redact_text(text, 0)),
            ToolResultContent::Image(ImageSource::Url { url }) => {
                ToolResultContent::Image(ImageSource::Url {
                    url: redact_url(url),
                })
            }
            ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: media_type.clone(),
                    data: data.clone(),
                })
            }
        })
        .collect();

    ToolOutput {
        content,
        is_error: output.is_error,
    }
}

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
            let redacted = redact_text(text, depth);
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
pub(crate) fn redact_text(input: &str, depth: u8) -> String {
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
pub(crate) fn redact_url(url: &str) -> String {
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
        let end = scan_token_end(bytes, start + 7, is_secret_token_char);
        let body = &bytes[start + 7..end];
        if !body.is_empty() && body.iter().any(u8::is_ascii_alphanumeric) {
            return Some(end);
        }
    }
    if tail.starts_with(b"sk-") {
        let end = scan_token_end(bytes, start + 3, is_secret_token_char);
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

                // HTTP `Authorization:` 头支持简单双段方案（Bearer/Basic/Token）、
                // 任意自定义双段方案（ApiKey/Bot/SSWS 等）以及多段参数方案（Digest/AWS4-HMAC-SHA256）。
                if key_name == "authorization"
                    && bytes[after_sep - 1] == b':'
                    && let Some((replace_start, replace_end)) =
                        match_unquoted_authorization_span(bytes, input, val_start, val_end)
                {
                    out.push_str(&input[i..replace_start]);
                    out.push_str(REDACTED);
                    i = replace_end;
                    continue;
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
    if bytes[start..].starts_with(b"-----BEGIN ") {
        let pem_end = scan_unquoted_pem_end(bytes, start);
        let mut i = pem_end;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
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
    if bytes[start..].starts_with(b"-----BEGIN ") {
        let pem_end = scan_unquoted_pem_end(bytes, start);
        let mut i = pem_end;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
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
    let tail = &bytes[start..];
    if let Some(end_marker) = find_subslice(tail, b"-----END ") {
        let mut i = start + end_marker + 9;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
            i += 1;
            if bytes[start + end_marker..i].ends_with(b"-----") {
                return i;
            }
        }
        return i;
    }
    bytes.len()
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
    use agent_core::{
        ImageSource, ToolOutput, ToolResultContent, TraceToolRecord, TraceToolStatus,
    };
    use serde_json::{Value, json};

    use super::{REDACTED, redact_json_value, redact_text, redact_tool_record, redact_url};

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
    fn redacts_tool_record_while_preserving_base64_image() {
        let b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABsk-ant-fakebase64";
        let record = TraceToolRecord {
            tool_use_id: "tu_1".into(),
            tool_name: "fetch".into(),
            arguments: json!({"url": "https://u:p@host/p?token=t1", "password": "pwd"}),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Text(r#"{"api_key":"k1","ok":true}"#.into()),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@cdn.host/a.png?api_key=k2&w=100".into(),
                    }),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: b64.into(),
                    }),
                ],
                is_error: false,
            },
            duration_ms: 12,
            status: TraceToolStatus::Cancelled,
        };

        let out = redact_tool_record(&record);
        // 脱敏只改入出参，工具状态与耗时原样保留。
        assert_eq!(out.status, TraceToolStatus::Cancelled);
        assert_eq!(out.duration_ms, 12);
        assert_eq!(out.arguments["password"], REDACTED);
        assert_eq!(
            out.arguments["url"],
            "https://[REDACTED]@host/p?token=[REDACTED]"
        );
        match &out.output.content[0] {
            ToolResultContent::Text(s) => {
                let parsed: Value = serde_json::from_str(s).expect("应保持合法 JSON");
                assert_eq!(parsed["api_key"], REDACTED);
                assert_eq!(parsed["ok"], true);
            }
            other => panic!("预期 Text，实际：{other:?}"),
        }
        match &out.output.content[1] {
            ToolResultContent::Image(ImageSource::Url { url }) => {
                assert_eq!(
                    url,
                    "https://[REDACTED]@cdn.host/a.png?api_key=[REDACTED]&w=100"
                );
            }
            other => panic!("预期 Url，实际：{other:?}"),
        }
        match &out.output.content[2] {
            ToolResultContent::Image(ImageSource::Base64 { data, .. }) => {
                assert_eq!(data, b64, "Base64 图片载荷绝不得被脱敏破坏");
            }
            other => panic!("预期 Base64，实际：{other:?}"),
        }
    }
}
