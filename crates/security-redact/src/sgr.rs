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
///
/// 安全不变量：
/// - 返回下标恒为合法 UTF-8 字符边界（绝不落入多字节字符内部）；
/// - 严格按 ECMA-48 边界停止，绝不跨越换行符或非法字节吞并下一行内容（防止借畸形转义破坏凭据关键词脱敏）。
fn skip_escape_sequence(bytes: &[u8], start: usize) -> usize {
    let Some(&next) = bytes.get(start + 1) else {
        return start + 1;
    };
    match next {
        b'[' => {
            // ECMA-48 CSI：仅消费合法参数/中间字节 0x20..=0x3F，遇合法终结字节 0x40..=0x7E 消费 1 字节结束；
            // 遇到换行、ESC、非 ASCII（>= 0x80）等非法字节立即在当前边界停止且不消费该字节。
            let mut i = start + 2;
            while i < bytes.len() && (0x20..=0x3F).contains(&bytes[i]) {
                i += 1;
            }
            if let Some(&final_byte) = bytes.get(i)
                && (0x40..=0x7E).contains(&final_byte)
            {
                i += 1;
            }
            i
        }
        b']' | b'P' | b'_' | b'^' | b'X' => {
            // OSC/DCS/APC/PM/SOS：遇 BEL 或 ST（ESC \）正常结束；
            // 若序列未闭合而遇到换行、回车或新的非 ST ESC，立即在当前边界停止，防止吞并后续行或密钥首字母。
            let mut i = start + 2;
            while i < bytes.len() {
                match bytes[i] {
                    0x07 => return i + 1,
                    0x1B if bytes.get(i + 1) == Some(&b'\\') => return i + 2,
                    0x1B | b'\n' | b'\r' => return i,
                    _ => i += 1,
                }
            }
            i
        }
        0x20..=0x2F => {
            // nF 转义序列：消费 0x20..=0x2F 中间字节，仅当下一字节为合法 ASCII 终结字节 0x30..=0x7E 时消费。
            let mut i = start + 2;
            while i < bytes.len() && (0x20..=0x2F).contains(&bytes[i]) {
                i += 1;
            }
            if let Some(&final_byte) = bytes.get(i)
                && (0x30..=0x7E).contains(&final_byte)
            {
                i += 1;
            }
            i
        }
        0x30..=0x7E => start + 2,
        // 控制字节（< 0x20）、DEL（0x7F）或非 ASCII 字节（>= 0x80）：仅丢弃孤立 ESC，保留后续字符与 UTF-8 边界。
        _ => start + 1,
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

    #[test]
    fn handles_non_ascii_after_escape_without_utf8_boundary_panic() {
        for sample in [
            "\x1b中",
            "\x1b 中",
            "\x1b(中",
            "\x1b[31中",
            "\x1b]0;未闭合标题中",
            "前\x1b中\x1b 后",
        ] {
            let safe = sanitize_sgr_only(sample);
            let stripped = strip_ansi_sequences(sample);
            let redacted = redact_display_text(sample);
            assert!(safe.is_char_boundary(safe.len()));
            assert!(stripped.is_char_boundary(stripped.len()));
            assert!(redacted.is_char_boundary(redacted.len()));
        }
        assert_eq!(sanitize_sgr_only("\x1b中"), "中");
        assert_eq!(sanitize_sgr_only("\x1b 中"), "中");
        assert_eq!(strip_ansi_sequences("\x1b中"), "中");
        assert_eq!(strip_ansi_sequences("\x1b 中"), "中");

        let mut redactor = crate::LineRedactor::new();
        let flushed = redactor.push("stdout", "\x1b中\n\x1b 中\n");
        assert_eq!(flushed, vec!["中\n".to_owned(), "中\n".to_owned()]);
    }

    #[test]
    fn malformed_csi_and_osc_never_swallow_newline_or_bypass_secret_redaction() {
        let bearer_sample = "\x1b[31\nBearer mysecret123456";
        let bearer_out = redact_display_text(bearer_sample);
        assert!(!bearer_out.contains("mysecret123456"), "{bearer_out:?}");
        assert!(bearer_out.contains("[REDACTED]"), "{bearer_out:?}");

        let kv_sample = "\x1b[31\npassword=mysecret123456";
        let kv_out = redact_display_text(kv_sample);
        assert!(!kv_out.contains("mysecret123456"), "{kv_out:?}");
        assert!(kv_out.contains("[REDACTED]"), "{kv_out:?}");

        let pem_sample = concat!(
            "\x1b[31\n-----BEGIN RSA PRIVATE KEY-----\n",
            "MIIEowIBAAKCAQEAsecret\n",
            "-----END RSA PRIVATE KEY-----"
        );
        let pem_out = redact_display_text(pem_sample);
        assert!(!pem_out.contains("MIIEowIBAAKCAQEAsecret"), "{pem_out:?}");
        assert!(pem_out.contains("[REDACTED]"), "{pem_out:?}");

        let osc_sample = "\x1b]0;unclosed\nB\x07earer mysecret123456";
        let osc_out = redact_display_text(osc_sample);
        assert!(!osc_out.contains("mysecret123456"), "{osc_out:?}");
        assert!(osc_out.contains("[REDACTED]"), "{osc_out:?}");
    }
}
