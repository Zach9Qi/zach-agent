//! 文本、JSON、URL、PEM 私钥块与内联键值对的强制脱敏规则（见 ADR-0008 第 5 节、ADR-0020 第 1 节）。
//!
//! 覆盖：
//! 1. 深层 JSON 敏感键递归替换（忽略大小写与 `-`/`_` 分隔符，`null` 保持原样）；
//! 2. 混合文本中的内嵌 JSON 对象、裸/缩进 PEM 私钥块与内联凭据模式清洗；
//! 3. URL 内嵌 `userinfo@` 与敏感查询/片段参数清洗。

mod inline_kv;
mod json;
mod pem;
mod quotes;
mod tokens;
mod url;

#[cfg(test)]
mod tests;

use serde_json::Value;

pub(crate) use json::redact_json_value;
pub use pem::{
    PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, pem_end_marker_end_offset, scan_pem_line_inline,
};
pub use quotes::{SecretQuote, unclosed_secret_quote};
pub(crate) use quotes::{is_next_line_opening_escaped_dquote, is_next_line_opening_quote};
pub use url::redact_url;

/// 脱敏后统一替换占位符。
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// 内部简写，保持与既有逻辑一致。
pub(super) const REDACTED: &str = REDACTED_PLACEHOLDER;

/// 防止深度转义嵌套 JSON 字符串导致无限递归的最大展开层数。
const MAX_EMBEDDED_JSON_DEPTH: u8 = 4;

pub(super) fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|&ch| ch != '-' && ch != '_')
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// 识别日志/转义 JSON 中的反斜杠转义边界（如 `\"`、`\'`、`\\`、`\n`、`\r`、`\t`），
/// 防止未加引号扫描吞掉闭合转义引号的反斜杠。
pub(super) fn is_escape_boundary(bytes: &[u8], idx: usize) -> bool {
    bytes[idx] == b'\\'
        && matches!(
            bytes.get(idx + 1),
            Some(b'"' | b'\'' | b'\\' | b'n' | b'r' | b't')
        )
}

pub(super) fn is_word_boundary_before(bytes: &[u8], idx: usize) -> bool {
    idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_')
}

/// 仅吞掉 ASCII token 字符，遇空白、常见定界符、转义反斜杠边界或非 ASCII 多字节字符（如中文）立即停止。
pub(super) fn scan_unquoted_value_end(bytes: &[u8], mut idx: usize) -> usize {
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
        json::redact_embedded_json_objects(input, depth + 1)
    } else {
        input.to_owned()
    };

    // 2.5 裸 PEM 私钥块（含行号/缩进/diff 前缀及同行转义 PEM）按统一上限替换为 `[REDACTED]`（ADR-0008 / ADR-0015 第 5 节）。
    if result.contains(pem::PEM_BEGIN_MARKER) {
        result = pem::redact_pem_private_key_blocks(&result);
    }

    // 3. URL 内嵌 userinfo@ 与敏感查询参数清洗。
    if result.contains("://") {
        result = url::redact_urls_in_text(&result);
    }

    // 4. 固定前缀密钥模式（sk- / sk-ant- / ghp_ / gho_ / AIza / AKIA）。
    result = tokens::redact_prefixed_tokens(&result);

    // 5. Bearer 与 header/query/env 风格敏感键值对。
    result = tokens::redact_bearer_tokens(&result);
    result = inline_kv::redact_inline_key_values(&result);

    result
}
