//! 固定前缀密钥（`sk-`/`sk-ant-`/`ghp_`/`AIza`/`AKIA` 等）与 `Bearer` 令牌脱敏扫描。

use super::quotes::{
    find_closing_escaped_dquote, find_closing_quote, quote_scan_budget, scan_unclosed_quoted_end,
};
use super::{REDACTED, is_word_boundary_before, scan_unquoted_value_end};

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
pub(super) fn redact_prefixed_tokens(input: &str) -> String {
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
pub(super) fn redact_bearer_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut scan_budget = quote_scan_budget(bytes.len());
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
                    if let Some(close_pos) =
                        find_closing_escaped_dquote(bytes, pos + 2, &mut scan_budget)
                    {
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
                    if let Some(close_quote) =
                        find_closing_quote(bytes, pos + 1, quote, &mut scan_budget)
                    {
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
