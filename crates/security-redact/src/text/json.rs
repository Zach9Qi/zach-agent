//! 深层 JSON 敏感键递归替换与混合文本内嵌 JSON 对象线性扫描脱敏。

use serde_json::Value;

use super::{REDACTED, normalize_key, redact_text_with_depth};

/// ADR-0008 第 5.1 节冻结的 JSON 敏感键集合（已去除 `-`/`_` 并转小写）。
pub(super) const SENSITIVE_JSON_KEYS: &[&str] = &[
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
    "xamzcredential",
    "xamzsignature",
    "xgoogcredential",
    "xgoogsignature",
];

fn is_sensitive_json_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    SENSITIVE_JSON_KEYS.contains(&normalized.as_str())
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

/// 扫描混合文本中的闭合 `{ ... }` 片段，对其中合法的 JSON 对象执行递归脱敏。
///
/// 通过扫描步数预算保证对大量未闭合 `{` 的恶意输入仍保持线性时间复杂度。
pub(super) fn redact_embedded_json_objects(input: &str, next_depth: u8) -> String {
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
