//! 安全 ANSI SGR 色彩序列过滤与防绕过脱敏辅助。
//!
//! 安全不变量：
//! - 仅放行标准 CSI SGR（`\x1b[[0-9;:]*m`），剥离其余一切 ESC/CSI/OSC/DCS/APC/PM 与控制字符；
//! - 脱敏判定一律在剥离全部转义序列后的纯文本上执行；若整行命中敏感凭据（含被 ANSI 码拆分的密钥），
//!   整行强制回落为无 SGR 的纯文本脱敏结果，彻底封堵借助转义码绕过脱敏的攻击面。

use std::borrow::Cow;

use crate::text::redact_text_with_depth;

/// 判断 `bytes[start..]` 是否为合法 CSI SGR 序列（`\x1b[[0-9;:]*m`）；命中时返回序列结束下标（不含）。
fn match_sgr_sequence(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&0x1B) || bytes.get(start + 1) != Some(&b'[') {
        return None;
    }
    let mut i = start + 2;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'm' {
            return Some(i + 1);
        }
        if b.is_ascii_digit() || b == b';' || b == b':' {
            i += 1;
            continue;
        }
        return None;
    }
    None
}

/// 跳过 `bytes[start..]` 处从 `0x1B` 起始的任意非 SGR 转义序列，返回跳过后的下标。
fn skip_escape_sequence(bytes: &[u8], start: usize) -> usize {
    let Some(&next) = bytes.get(start + 1) else {
        return start + 1;
    };
    match next {
        b'[' => {
            let mut i = start + 2;
            while i < bytes.len() {
                let b = bytes[i];
                i += 1;
                if (0x40..=0x7E).contains(&b) {
                    break;
                }
            }
            i
        }
        b']' | b'P' | b'_' | b'^' | b'X' => {
            let mut i = start + 2;
            while i < bytes.len() {
                if bytes[i] == 0x07 {
                    return i + 1;
                }
                if bytes[i] == 0x1B && bytes.get(i + 1) == Some(&b'\\') {
                    return i + 2;
                }
                i += 1;
            }
            i
        }
        0x20..=0x2F => {
            let mut i = start + 2;
            while i < bytes.len() && (0x20..=0x2F).contains(&bytes[i]) {
                i += 1;
            }
            (i + 1).min(bytes.len())
        }
        _ => (start + 2).min(bytes.len()),
    }
}

/// 仅保留安全可见字符、`\n`/`\r`/`\t` 与标准 CSI SGR（`\x1b[[0-9;:]*m`），剥离其他转义与控制字符。
#[must_use]
pub fn sanitize_sgr_only(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1B {
            if let Some(end) = match_sgr_sequence(bytes, i) {
                out.push_str(&input[i..end]);
                i = end;
            } else {
                i = skip_escape_sequence(bytes, i);
            }
            continue;
        }
        if b < 0x80 {
            if matches!(b, b'\n' | b'\r' | b'\t') || (0x20..=0x7E).contains(&b) {
                out.push(b as char);
            }
            i += 1;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        let char_len = ch.len_utf8();
        if !ch.is_control() {
            out.push(ch);
        }
        i += char_len;
    }
    out
}

/// 剥离全部 ESC/CSI/OSC 转义序列（含 SGR）与其他非换行/制表控制字符，返回纯文本用于脱敏匹配。
#[must_use]
pub fn strip_ansi_sequences(input: &str) -> Cow<'_, str> {
    if !input.contains('\x1b') {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1B {
            i = skip_escape_sequence(bytes, i);
            continue;
        }
        if b < 0x80 {
            if matches!(b, b'\n' | b'\r' | b'\t') || (0x20..=0x7E).contains(&b) {
                out.push(b as char);
            }
            i += 1;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        let char_len = ch.len_utf8();
        if !ch.is_control() {
            out.push(ch);
        }
        i += char_len;
    }
    Cow::Owned(out)
}

/// 对仅供前端展示的终端文本执行防绕过安全脱敏：
/// - 无 ESC 字符时直接等价于 [`crate::redact_text`]；
/// - 含安全 SGR 时，先剥离全部转义码在纯文本上全量脱敏；未命中敏感词的行保留安全 SGR 色彩，
///   命中敏感词的行（或跨行 PEM 折叠后的文本）整行退回无 SGR 的纯文本脱敏结果。
#[must_use]
pub fn redact_display_text(input: &str) -> String {
    if !input.contains('\x1b') {
        return redact_text_with_depth(input, 0);
    }
    let safe_sgr = sanitize_sgr_only(input);
    let plain = strip_ansi_sequences(&safe_sgr);
    let redacted_plain = redact_text_with_depth(&plain, 0);
    if redacted_plain == plain.as_ref() {
        return safe_sgr;
    }

    let sgr_lines: Vec<&str> = safe_sgr.split('\n').collect();
    let plain_lines: Vec<&str> = plain.split('\n').collect();
    let redacted_lines: Vec<&str> = redacted_plain.split('\n').collect();
    if sgr_lines.len() != plain_lines.len() || plain_lines.len() != redacted_lines.len() {
        return redacted_plain;
    }

    let mut merged = String::with_capacity(safe_sgr.len().max(redacted_plain.len()));
    for idx in 0..plain_lines.len() {
        if idx > 0 {
            merged.push('\n');
        }
        if redacted_lines[idx] == plain_lines[idx] {
            merged.push_str(sgr_lines[idx]);
        } else {
            merged.push_str(redacted_lines[idx]);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::{redact_display_text, sanitize_sgr_only, strip_ansi_sequences};

    #[test]
    fn preserves_safe_sgr_on_clean_lines_and_strips_non_sgr_escapes() {
        let input = "\x1b]52;c;evil\x07\x1b[32mtest ok\x1b[0m\n\x1b[2J\x1b[1;34mnext\x1b[0m";
        assert_eq!(
            sanitize_sgr_only(input),
            "\x1b[32mtest ok\x1b[0m\n\x1b[1;34mnext\x1b[0m"
        );
        assert_eq!(strip_ansi_sequences(input), "test ok\nnext");
        assert_eq!(
            redact_display_text(input),
            "\x1b[32mtest ok\x1b[0m\n\x1b[1;34mnext\x1b[0m"
        );
    }

    #[test]
    fn blocks_sgr_split_secret_bypass_and_keeps_adjacent_clean_colored_lines() {
        let input = concat!(
            "\x1b[32mPASS\x1b[0m safe line\n",
            "\x1b[31msk-\x1b[33mant-api03-splitsecret1234567890\x1b[0m\n",
            "\x1b[36mdone\x1b[0m"
        );
        let out = redact_display_text(input);
        assert!(!out.contains("splitsecret1234567890"), "{out:?}");
        assert_eq!(
            out,
            "\x1b[32mPASS\x1b[0m safe line\n[REDACTED]\n\x1b[36mdone\x1b[0m"
        );
    }

    #[test]
    fn redacts_multiline_colored_pem_block_completely() {
        let input = concat!(
            "\x1b[33m-----BEGIN RSA PRIVATE KEY-----\x1b[0m\n",
            "\x1b[33mMIIEowIBAAKCAQEAsecretbody\x1b[0m\n",
            "\x1b[33m-----END RSA PRIVATE KEY-----\x1b[0m\n",
            "\x1b[32mafter\x1b[0m"
        );
        let out = redact_display_text(input);
        assert!(!out.contains("secretbody"), "{out:?}");
        assert!(out.contains("[REDACTED]"), "{out:?}");
        assert!(out.contains("after"), "{out:?}");
    }
}
