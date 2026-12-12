//! URL 内嵌 `userinfo@` 与敏感查询/片段参数清洗（支持 IPv6 authority 与转义边界）。

use super::{REDACTED, is_escape_boundary, normalize_key};

/// URL 查询参数与片段参数的敏感键集合（归一化后匹配，不含泛化的 `key` 以免误伤对象路径）。
pub(super) const SENSITIVE_URL_PARAM_KEYS: &[&str] = &[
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

fn is_sensitive_url_param_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    SENSITIVE_URL_PARAM_KEYS.contains(&normalized.as_str())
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
pub(super) fn redact_urls_in_text(input: &str) -> String {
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
