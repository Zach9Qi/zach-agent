//! Trace 工具调用记录落盘前的密钥脱敏（ADR-0008 第 5 节）。
//!
//! 三层规则：JSON 敏感键整值替换、字符串内联凭据清洗、多模态边界保留。
//! 扫描全部按 ASCII 字节进行：分隔符与键名均为 ASCII，UTF-8 多字节序列的每个字节都 ≥ 0x80，
//! 因此在 ASCII 位置切片总是落在字符边界上，非 ASCII 文本原样保留。

use agent_core::{ImageSource, ToolOutput, ToolResultContent, TraceToolRecord};
use serde_json::Value;

/// 敏感值统一替换文本。
pub(crate) const REDACTED: &str = "[REDACTED]";

/// 归一化（小写、去掉 `-`/`_`）后的敏感键后缀。
///
/// ADR-0008 列出的 16 个键名归一化后全部以其中之一结尾；按后缀匹配额外覆盖
/// `db_password`、`github_token`、`aws_secret` 这类带前缀的变体，宁可多擦不漏擦。
const SENSITIVE_KEY_SUFFIXES: [&str; 10] = [
    "apikey",
    "authorization",
    "token",
    "secret",
    "password",
    "passwd",
    "privatekey",
    "credential",
    "credentials",
    "accesskey",
];

/// 高置信度的凭据前缀（区分大小写），其后至少跟 `MIN_TOKEN_BODY` 个令牌字符才视为密钥。
const TOKEN_PREFIXES: [&str; 11] = [
    "sk-ant-",
    "sk-",
    "github_pat_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "AIza",
    "AKIA",
    "ASIA",
];

/// 前缀后的最短令牌长度，避免把 `sk-learn` 这类普通词当成密钥。
const MIN_TOKEN_BODY: usize = 8;

/// `Authorization` 值里常见的认证方案词，真正的凭据在它之后。
const AUTH_SCHEMES: [&str; 6] = ["bearer", "basic", "digest", "token", "negotiate", "apikey"];

/// 返回脱敏后的副本；调用方传入的记录保持不变。
pub(crate) fn redact_tool_record(record: &TraceToolRecord) -> TraceToolRecord {
    let mut arguments = record.arguments.clone();
    redact_value(&mut arguments);
    TraceToolRecord {
        tool_use_id: record.tool_use_id.clone(),
        tool_name: record.tool_name.clone(),
        arguments,
        output: redact_output(&record.output),
        duration_ms: record.duration_ms,
    }
}

fn redact_output(output: &ToolOutput) -> ToolOutput {
    let content = output
        .content
        .iter()
        .map(|item| match item {
            ToolResultContent::Text(text) => ToolResultContent::Text(redact_tool_text(text)),
            ToolResultContent::Image(ImageSource::Url { url }) => {
                ToolResultContent::Image(ImageSource::Url {
                    url: redact_text(url),
                })
            }
            // Base64 图片数据原样保留：内联规则可能误命中 Base64 字母表里的 `AKIA` 等片段。
            ToolResultContent::Image(image @ ImageSource::Base64 { .. }) => {
                ToolResultContent::Image(image.clone())
            }
        })
        .collect();
    ToolOutput {
        content,
        is_error: output.is_error,
    }
}

/// 工具文本若本身是 JSON 对象/数组，先在解析后的结构上脱敏再序列化回去，
/// 这样内联规则作用于反转义后的字符串值，不会破坏 JSON 转义导致结果无法再解析。
fn redact_tool_text(text: &str) -> String {
    let trimmed = text.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(mut value) = serde_json::from_str::<Value>(text)
    {
        redact_value(&mut value);
        let rendered = if text.contains('\n') {
            serde_json::to_string_pretty(&value)
        } else {
            serde_json::to_string(&value)
        };
        if let Ok(rendered) = rendered {
            return rendered;
        }
    }
    redact_text(text)
}

/// 递归脱敏 JSON：敏感键的非 `null` 值整体替换，其余字符串做内联清洗。
pub(crate) fn redact_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            // HAR / 请求头列表 `{"name": "Authorization", "value": "..."}`：敏感名落在兄弟字段里。
            let sensitive_pair = ["name", "key", "header"].iter().any(|field| {
                map.get(*field)
                    .and_then(Value::as_str)
                    .is_some_and(is_sensitive_key)
            });
            for (key, child) in map.iter_mut() {
                let sensitive = is_sensitive_key(key) || (sensitive_pair && key == "value");
                if sensitive && !child.is_null() {
                    *child = Value::String(REDACTED.to_owned());
                } else {
                    redact_value(child);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        Value::String(text) => *text = redact_text(text),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub(crate) fn is_sensitive_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    SENSITIVE_KEY_SUFFIXES
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
}

/// 对任意字符串执行全部内联凭据清洗规则；对已脱敏文本幂等。
pub(crate) fn redact_text(text: &str) -> String {
    let text = redact_url_userinfo(text);
    let text = redact_key_values(&text);
    let text = redact_bearer(&text);
    redact_prefixed_tokens(&text)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// 无引号值的结束字节：空白、URL 参数分隔符、引号与成对括号。
fn is_value_end(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'&' | b','
                | b';'
                | b'"'
                | b'\''
                | b'`'
                | b'\\'
                | b'<'
                | b'>'
                | b'('
                | b')'
                | b'['
                | b']'
                | b'{'
                | b'}'
        )
}

fn skip_spaces(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    i
}

fn scan_value_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && !is_value_end(bytes[i]) {
        i += 1;
    }
    i
}

/// 把 `[start, end)` 替换成占位符写入 `out`；空值或已脱敏的值跳过，返回是否发生替换。
fn push_redacted(out: &mut String, text: &str, last: &mut usize, start: usize, end: usize) -> bool {
    if end <= start || &text[start..end] == REDACTED {
        return false;
    }
    out.push_str(&text[*last..start]);
    out.push_str(REDACTED);
    *last = end;
    true
}

/// `scheme://user:pass@host` → `scheme://[REDACTED]@host`。
fn redact_url_userinfo(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] != b"://" {
            i += 1;
            continue;
        }
        let authority_start = i + 3;
        let mut end = authority_start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'/' | b'?' | b'#' | b'"' | b'\'' | b'`' | b'<' | b'>' | b'\\'
            )
        {
            end += 1;
        }
        if let Some(at) = bytes[authority_start..end].iter().rposition(|b| *b == b'@') {
            push_redacted(
                &mut out,
                text,
                &mut last,
                authority_start,
                authority_start + at,
            );
        }
        i = end.max(i + 3);
    }
    out.push_str(&text[last..]);
    out
}

/// `api_key=...`、`password: ...`、`"secret": "..."`、`\"token\":\"...\"`、`--password ...`、
/// `Authorization: Bearer ...` 等键值对。
fn redact_key_values(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !is_ident_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let key_start = i;
        while i < bytes.len() && is_ident_byte(bytes[i]) {
            i += 1;
        }
        let key = &text[key_start..i];
        if !is_sensitive_key(key) {
            continue;
        }
        let Some(value_start) = assignment_value_start(bytes, key, i) else {
            continue;
        };
        let (start, end) = value_span(text, key, value_start);
        push_redacted(&mut out, text, &mut last, start, end);
        i = end.max(i);
    }
    out.push_str(&text[last..]);
    out
}

fn is_quote(b: Option<&u8>) -> bool {
    matches!(b, Some(b'"' | b'\''))
}

/// 返回敏感键名之后值的起点；键名后不是赋值形式时返回 `None`。
fn assignment_value_start(bytes: &[u8], key: &str, key_end: usize) -> Option<usize> {
    let mut j = key_end;
    // 键名的闭合引号，日志里常见 JSON 被再次转义：`"api_key":`、`\"api_key\":`。
    if bytes.get(j) == Some(&b'\\') && is_quote(bytes.get(j + 1)) {
        j += 2;
    } else if is_quote(bytes.get(j)) {
        j += 1;
    }
    let after_quote = j;
    j = skip_spaces(bytes, j);
    match bytes.get(j) {
        Some(b':' | b'=') => {
            j += 1;
            // Ruby / Perl 风格 `api_key => 'x'`。
            if bytes.get(j) == Some(&b'>') {
                j += 1;
            }
            Some(skip_spaces(bytes, j))
        }
        // 空白分隔的命令行选项 `--password hunter2`；下一个参数仍是选项时不视为值。
        Some(&next)
            if key.starts_with("--") && after_quote == key_end && j > key_end && next != b'-' =>
        {
            Some(j)
        }
        _ => None,
    }
}

/// 从值起点解析出需要替换的 `[start, end)`：处理普通引号、转义引号与认证方案词。
fn value_span(text: &str, key: &str, start: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let mut j = start;
    let quote = if bytes.get(j) == Some(&b'\\') && is_quote(bytes.get(j + 1)) {
        j += 2;
        Some((bytes[j - 1], true))
    } else if is_quote(bytes.get(j)) {
        j += 1;
        Some((bytes[j - 1], false))
    } else {
        None
    };
    if key.to_ascii_lowercase().ends_with("authorization") {
        j = skip_auth_scheme(text, j);
    }
    let end = match quote {
        Some((q, true)) => bytes[j..]
            .windows(2)
            .position(|w| w[0] == b'\\' && w[1] == q)
            .map_or(bytes.len(), |p| j + p),
        Some((q, false)) => find_closing_quote(bytes, j, q),
        None => scan_value_end(bytes, j),
    };
    (j, end)
}

/// 跳过反斜杠转义找闭合引号，避免 `"a\"b"` 在转义引号处截断而残留后半段明文。
fn find_closing_quote(bytes: &[u8], mut j: usize, quote: u8) -> usize {
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b if b == quote => return j,
            _ => j += 1,
        }
    }
    bytes.len()
}

/// 跳过 `Bearer `、`Basic ` 等认证方案词，返回凭据起点；无方案词时原样返回。
fn skip_auth_scheme(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    let word = &text[start..end];
    let followed_by_space = matches!(bytes.get(end), Some(b' ' | b'\t'));
    if followed_by_space && AUTH_SCHEMES.iter().any(|s| word.eq_ignore_ascii_case(s)) {
        skip_spaces(bytes, end)
    } else {
        start
    }
}

/// `Bearer <token>` → `Bearer [REDACTED]`（大小写不敏感）。
fn redact_bearer(text: &str) -> String {
    const WORD: &[u8] = b"bearer";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i + WORD.len() <= bytes.len() {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if !at_boundary || !bytes[i..i + WORD.len()].eq_ignore_ascii_case(WORD) {
            i += 1;
            continue;
        }
        let after = i + WORD.len();
        if !matches!(bytes.get(after), Some(b' ' | b'\t')) {
            i = after;
            continue;
        }
        let token_start = skip_spaces(bytes, after);
        let token_end = scan_value_end(bytes, token_start);
        push_redacted(&mut out, text, &mut last, token_start, token_end);
        i = token_end.max(after);
    }
    out.push_str(&text[last..]);
    out
}

/// `sk-...`、`ghp_...`、`AIza...`、`AKIA...` 等带厂商前缀的令牌整体替换。
fn redact_prefixed_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let matched = TOKEN_PREFIXES.iter().find_map(|prefix| {
            let prefix = prefix.as_bytes();
            if !bytes[i..].starts_with(prefix) {
                return None;
            }
            let body_start = i + prefix.len();
            let mut end = body_start;
            while end < bytes.len() && is_ident_byte(bytes[end]) {
                end += 1;
            }
            (end - body_start >= MIN_TOKEN_BODY).then_some(end)
        });
        match matched {
            Some(end) => {
                push_redacted(&mut out, text, &mut last, i, end);
                i = end;
            }
            None => i += 1,
        }
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sensitive_keys_match_adr_list_case_and_separator_insensitively() {
        for key in [
            "api_key",
            "apikey",
            "x-api-key",
            "X-Api-Key",
            "Authorization",
            "auth_token",
            "access-token",
            "refresh_token",
            "id_token",
            "secret",
            "client_secret",
            "PASSWORD",
            "passwd",
            "private_key",
            "credential",
            "session_token",
            "bearer_token",
            "db_password",
            "GITHUB_TOKEN",
            "aws_secret_access_key",
            "Proxy-Authorization",
        ] {
            assert!(is_sensitive_key(key), "{key} 应视为敏感键");
        }
        for key in [
            "path",
            "command",
            "max_tokens",
            "input_tokens",
            "token_budget",
            "tokenizer",
            "author",
            "keyword",
            "secretary_name",
        ] {
            assert!(!is_sensitive_key(key), "{key} 不应视为敏感键");
        }
    }

    #[test]
    fn json_keys_are_replaced_recursively_but_null_is_kept() {
        let mut value = json!({
            "api_key": "k1",
            "nested": { "Password": 1234, "list": [{ "client-secret": { "a": "b" } }] },
            "refresh_token": null,
            "path": "/tmp/a",
            "count": 3,
        });
        redact_value(&mut value);
        assert_eq!(
            value,
            json!({
                "api_key": "[REDACTED]",
                "nested": { "Password": "[REDACTED]", "list": [{ "client-secret": "[REDACTED]" }] },
                "refresh_token": null,
                "path": "/tmp/a",
                "count": 3,
            })
        );
    }

    #[test]
    fn inline_vendor_tokens_are_scrubbed_with_word_boundaries() {
        assert_eq!(
            redact_text("key sk-ant-api03-abcdefgh123 and sk-proj-ABCDEFGH99"),
            "key [REDACTED] and [REDACTED]"
        );
        assert_eq!(
            redact_text("GH=ghp_aaaaBBBB1111 G=AIzaSyD-xxxx1234 A=AKIAIOSFODNN7EXAMPLE"),
            "GH=[REDACTED] G=[REDACTED] A=[REDACTED]"
        );
        assert_eq!(redact_text("github_pat_11ABCDEFG0123"), "[REDACTED]");
        // 前缀出现在单词内部或令牌过短时不擦除。
        assert_eq!(
            redact_text("risk-assessment task-runner"),
            "risk-assessment task-runner"
        );
        assert_eq!(redact_text("use sk-learn now"), "use sk-learn now");
    }

    #[test]
    fn bearer_and_authorization_headers_keep_scheme_word() {
        assert_eq!(
            redact_text("curl -H 'Authorization: Bearer eyJhbGc.iOi-J9' x"),
            "curl -H 'Authorization: Bearer [REDACTED]' x"
        );
        assert_eq!(
            redact_text("authorization=Basic dXNlcjpwYXNz"),
            "authorization=Basic [REDACTED]"
        );
        assert_eq!(redact_text("bearer   abc.def"), "bearer   [REDACTED]");
        assert_eq!(redact_text("x-api-key: k-123456"), "x-api-key: [REDACTED]");
        assert_eq!(redact_text("X-API-KEY=abc"), "X-API-KEY=[REDACTED]");
        // `bearer_token` 后无空白不是 Bearer 头，但作为键值对仍被擦除。
        assert_eq!(redact_text("bearer_token=zzz"), "bearer_token=[REDACTED]");
    }

    #[test]
    fn query_params_quoted_values_and_url_userinfo_are_scrubbed() {
        assert_eq!(
            redact_text("https://user:pass@host.example/p?token=abc&api_key=def&page=2#top"),
            "https://[REDACTED]@host.example/p?token=[REDACTED]&api_key=[REDACTED]&page=2#top"
        );
        assert_eq!(
            redact_text(r#"{"password": "p@ss w0rd", "user": "zach"}"#),
            r#"{"password": "[REDACTED]", "user": "zach"}"#
        );
        assert_eq!(
            redact_text("secret='a b c' rest"),
            "secret='[REDACTED]' rest"
        );
        assert_eq!(
            redact_text("git@github.com:org/repo"),
            "git@github.com:org/repo"
        );
        assert_eq!(redact_text("https://host/@me"), "https://host/@me");
    }

    #[test]
    fn redaction_is_idempotent_and_preserves_non_ascii() {
        let once =
            redact_text("密码 password=秘密值 令牌 Bearer 中文令牌 https://张三:口令@主机/路径");
        assert_eq!(
            once,
            "密码 password=[REDACTED] 令牌 Bearer [REDACTED] https://[REDACTED]@主机/路径"
        );
        assert_eq!(redact_text(&once), once);
        assert_eq!(redact_text(""), "");
        assert_eq!(redact_text("password="), "password=");
    }

    #[test]
    fn escaped_json_inside_plain_text_is_scrubbed() {
        assert_eq!(
            redact_text(r#"POST body={\"password\":\"hunter2\",\"user\":\"z\"} ok"#),
            r#"POST body={\"password\":\"[REDACTED]\",\"user\":\"z\"} ok"#
        );
        assert_eq!(
            redact_text(r#"log: {\"api_key\": \"k-1 2\"}"#),
            r#"log: {\"api_key\": \"[REDACTED]\"}"#
        );
    }

    #[test]
    fn space_separated_cli_flags_and_arrow_assignments_are_scrubbed() {
        assert_eq!(
            redact_text("mysql --password hunter2 -h db"),
            "mysql --password [REDACTED] -h db"
        );
        assert_eq!(
            redact_text("tool --api-key 'abc 123' --token\tt0k --verbose"),
            "tool --api-key '[REDACTED]' --token\t[REDACTED] --verbose"
        );
        // 下一个参数仍是选项时不吞掉它；非敏感选项不受影响。
        assert_eq!(redact_text("cmd --no-password -v"), "cmd --no-password -v");
        assert_eq!(redact_text("run --token-budget 5"), "run --token-budget 5");
        assert_eq!(
            redact_text("{ api_key => 'x1', :secret => \"y2\" }"),
            "{ api_key => '[REDACTED]', :secret => \"[REDACTED]\" }"
        );
    }

    #[test]
    fn name_value_header_pairs_are_scrubbed() {
        let mut value = json!({
            "headers": [
                { "name": "Authorization", "value": "abc123" },
                { "key": "X-Api-Key", "value": { "v": "k" } },
                { "name": "Accept", "value": "text/html" },
                { "name": "Cookie", "value": null },
            ]
        });
        redact_value(&mut value);
        assert_eq!(
            value,
            json!({
                "headers": [
                    { "name": "Authorization", "value": "[REDACTED]" },
                    { "key": "X-Api-Key", "value": "[REDACTED]" },
                    { "name": "Accept", "value": "text/html" },
                    { "name": "Cookie", "value": null },
                ]
            })
        );
    }

    #[test]
    fn json_text_output_stays_parseable_after_redaction() {
        let text = r#"{"cmd":"curl -H \"Authorization: Bearer abc123\"","token":"t"}"#;
        let redacted = redact_tool_text(text);
        let parsed: Value = serde_json::from_str(&redacted).expect("仍是合法 JSON");
        assert_eq!(parsed["token"], "[REDACTED]");
        assert_eq!(
            parsed["cmd"],
            "curl -H \"Authorization: Bearer [REDACTED]\""
        );
        // 非 JSON 文本走纯内联规则。
        assert_eq!(
            redact_tool_text("{not json password=x"),
            "{not json password=[REDACTED]"
        );
    }

    #[test]
    fn base64_images_are_untouched_and_url_images_are_scrubbed() {
        let record = TraceToolRecord {
            tool_use_id: "tu".to_owned(),
            tool_name: "shot".to_owned(),
            arguments: json!({ "note": "AKIAIOSFODNN7EXAMPLE" }),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".to_owned(),
                        data: "AKIAIOSFODNN7EXAMPLE+sk-abcdefghijk==".to_owned(),
                    }),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@h/x.png?sig=1&token=abc".to_owned(),
                    }),
                ],
                is_error: true,
            },
            duration_ms: 9,
        };
        let redacted = redact_tool_record(&record);
        assert_eq!(redacted.arguments, json!({ "note": "[REDACTED]" }));
        assert_eq!(redacted.output.content[0], record.output.content[0]);
        assert_eq!(
            redacted.output.content[1],
            ToolResultContent::Image(ImageSource::Url {
                url: "https://[REDACTED]@h/x.png?sig=1&token=[REDACTED]".to_owned()
            })
        );
        assert!(redacted.output.is_error);
        assert_eq!(redacted.duration_ms, 9);
        assert_eq!(redacted.tool_use_id, "tu");
    }
}
