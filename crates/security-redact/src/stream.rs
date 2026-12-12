//! 工具实时增量输出的行级缓冲与跨行结构脱敏（见 ADR-0015 第 5 节、ADR-0020 第 1 节）。
//!
//! 仅下发完整行（以 `\n`、`\r\n` 或单独 `\r` 结尾），按调用方泛型键 `K` 独立维护状态，
//! 直接复用同 crate 的 `text` 脱敏原语、PEM 边界常量与唯一引号判断来源 `unclosed_secret_quote`。

use std::collections::HashMap;
use std::hash::Hash;

use crate::sgr::{sanitize_sgr_only, strip_ansi_sequences};
use crate::text::{
    PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, REDACTED_PLACEHOLDER, SecretQuote,
    is_next_line_opening_escaped_dquote, is_next_line_opening_quote, pem_end_marker_end_offset,
    redact_text_with_depth, scan_pem_line_inline, unclosed_secret_quote,
};

/// 单行未结束时的最大缓冲字节数（8 KiB）；超过即丢弃并输出占位行。
pub const MAX_STREAM_LINE_BYTES: usize = 8 * 1024;

/// 过长未结束行的替换占位行。
pub const OVERLONG_LINE_PLACEHOLDER: &str = "[实时输出已省略过长行]\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuppressState {
    None,
    Pem {
        lines_after_begin: usize,
        bytes_after_begin: usize,
    },
    Quoted {
        quote: SecretQuote,
        lines_after_open: usize,
        bytes_after_open: usize,
    },
}

#[derive(Debug)]
struct ChannelBuffer {
    pending: String,
    skip_leading_lf: bool,
    dropping_overlong: bool,
    overlong_bytes: usize,
    suppress: SuppressState,
}

impl Default for ChannelBuffer {
    fn default() -> Self {
        Self {
            pending: String::new(),
            skip_leading_lf: false,
            dropping_overlong: false,
            overlong_bytes: 0,
            suppress: SuppressState::None,
        }
    }
}

/// 按泛型流键 `K` 维护的行缓冲与跨行结构脱敏器（纯同步，零外部通道依赖）。
#[derive(Debug)]
pub struct LineRedactor<K> {
    buffers: HashMap<K, ChannelBuffer>,
}

impl<K> Default for LineRedactor<K> {
    fn default() -> Self {
        Self {
            buffers: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash> LineRedactor<K> {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一段增量文本，返回已脱敏且可立即下发的完整行列表；未结束的残行留在缓冲中。
    pub fn push(&mut self, key: K, chunk: &str) -> Vec<String> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let state = self.buffers.entry(key).or_default();
        let mut out = Vec::new();
        let bytes = chunk.as_bytes();
        let mut pos = 0;

        if state.skip_leading_lf {
            state.skip_leading_lf = false;
            if bytes.first() == Some(&b'\n') {
                pos = 1;
                // 若该跨分片 `\r\n` 属于 PEM BEGIN 或未闭合敏感引号之后的正文行，补记这 1 字节以与 redact_text 边界一致。
                match &mut state.suppress {
                    SuppressState::Pem {
                        lines_after_begin: lines,
                        bytes_after_begin: suppressed_bytes,
                    }
                    | SuppressState::Quoted {
                        lines_after_open: lines,
                        bytes_after_open: suppressed_bytes,
                        ..
                    } if *lines > 0 => {
                        *suppressed_bytes = suppressed_bytes.saturating_add(1);
                        if *suppressed_bytes >= PEM_MAX_SUPPRESS_BYTES {
                            state.suppress = SuppressState::None;
                            out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                        }
                    }
                    _ => {}
                }
            }
        }

        while pos < bytes.len() {
            if state.dropping_overlong {
                if let Some(rel) = find_line_break(&bytes[pos..]) {
                    let break_pos = pos + rel;
                    let ending_len =
                        consume_line_ending(bytes, break_pos, &mut state.skip_leading_lf);
                    let total_line_bytes = state.overlong_bytes.saturating_add(rel + ending_len);
                    state.dropping_overlong = false;
                    state.overlong_bytes = 0;
                    account_suppressed_overlong(state, total_line_bytes, &mut out);
                    pos = break_pos + ending_len;
                    continue;
                }
                state.overlong_bytes = state.overlong_bytes.saturating_add(bytes.len() - pos);
                break;
            }

            let Some(rel) = find_line_break(&bytes[pos..]) else {
                let tail = &chunk[pos..];
                if state.pending.len().saturating_add(tail.len()) > MAX_STREAM_LINE_BYTES {
                    state.overlong_bytes = state.pending.len().saturating_add(tail.len());
                    state.pending.clear();
                    state.dropping_overlong = true;
                    if matches!(state.suppress, SuppressState::None) {
                        out.push(OVERLONG_LINE_PLACEHOLDER.to_owned());
                    }
                } else {
                    state.pending.push_str(tail);
                }
                break;
            };

            let break_pos = pos + rel;
            let segment = &chunk[pos..break_pos];
            let ending_len = consume_line_ending(bytes, break_pos, &mut state.skip_leading_lf);
            pos = break_pos + ending_len;

            if state.pending.len().saturating_add(segment.len()) > MAX_STREAM_LINE_BYTES {
                let total_line_bytes = state
                    .pending
                    .len()
                    .saturating_add(segment.len())
                    .saturating_add(ending_len);
                state.pending.clear();
                if matches!(state.suppress, SuppressState::None) {
                    out.push(OVERLONG_LINE_PLACEHOLDER.to_owned());
                } else {
                    account_suppressed_overlong(state, total_line_bytes, &mut out);
                }
                continue;
            }

            let line = if state.pending.is_empty() {
                segment.to_owned()
            } else {
                let mut combined = std::mem::take(&mut state.pending);
                combined.push_str(segment);
                combined
            };
            process_complete_line(state, &line, ending_len, &mut out);
        }

        out
    }

    /// 移除指定键对应的缓冲与抑制态，不补发残行。
    pub fn remove(&mut self, key: &K) {
        self.buffers.remove(key);
    }

    /// 清空全部缓冲与抑制态。
    pub fn clear_all(&mut self) {
        self.buffers.clear();
    }
}

fn find_line_break(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|&b| b == b'\n' || b == b'\r')
}

/// 返回在 `break_pos` 处消费的行尾字节数（1 或 2）；若 `\r` 位于分片末尾则置 `skip_leading_lf`。
fn consume_line_ending(bytes: &[u8], break_pos: usize, skip_leading_lf: &mut bool) -> usize {
    if bytes[break_pos] == b'\r' {
        if break_pos + 1 < bytes.len() {
            if bytes[break_pos + 1] == b'\n' { 2 } else { 1 }
        } else {
            *skip_leading_lf = true;
            1
        }
    } else {
        1
    }
}

fn redact_line_inline(content: &str) -> String {
    redact_text_with_depth(content, 0)
}

fn account_suppressed_overlong(
    state: &mut ChannelBuffer,
    total_line_bytes: usize,
    out: &mut Vec<String>,
) {
    match &mut state.suppress {
        SuppressState::Pem {
            lines_after_begin: lines,
            bytes_after_begin: suppressed_bytes,
        }
        | SuppressState::Quoted {
            lines_after_open: lines,
            bytes_after_open: suppressed_bytes,
            ..
        } => {
            *lines += 1;
            *suppressed_bytes = suppressed_bytes.saturating_add(total_line_bytes);
            if *lines >= PEM_MAX_SUPPRESS_LINES || *suppressed_bytes >= PEM_MAX_SUPPRESS_BYTES {
                state.suppress = SuppressState::None;
                out.push(format!("{REDACTED_PLACEHOLDER}\n"));
            }
        }
        SuppressState::None => {}
    }
}

fn transition_from_tail(tail: &str) -> SuppressState {
    let (tail_redacted, next_unclosed) = scan_pem_line_inline(tail);
    if next_unclosed.is_some() {
        return SuppressState::Pem {
            lines_after_begin: 0,
            bytes_after_begin: 0,
        };
    }
    if let Some(next_quote) = unclosed_secret_quote(&tail_redacted) {
        return SuppressState::Quoted {
            quote: next_quote,
            lines_after_open: 0,
            bytes_after_open: 0,
        };
    }
    SuppressState::None
}

fn process_complete_line(
    state: &mut ChannelBuffer,
    raw_content: &str,
    ending_len: usize,
    out: &mut Vec<String>,
) {
    let has_ansi = raw_content.contains('\x1b');
    let safe_sgr = has_ansi.then(|| sanitize_sgr_only(raw_content));
    let plain_cow = match &safe_sgr {
        Some(s) => strip_ansi_sequences(s),
        None => std::borrow::Cow::Borrowed(raw_content),
    };
    let content = plain_cow.as_ref();

    match &mut state.suppress {
        SuppressState::Pem {
            lines_after_begin,
            bytes_after_begin,
        } => {
            if let Some(end_pos) = pem_end_marker_end_offset(content) {
                out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                // END 行尾可能紧跟新的跨行 BEGIN（如 `-----END ...----------BEGIN ...-----`）或未闭合敏感引号，必须重扫行尾。
                state.suppress = transition_from_tail(&content[end_pos..]);
                return;
            }
            *lines_after_begin += 1;
            *bytes_after_begin = bytes_after_begin.saturating_add(content.len() + ending_len);
            if *lines_after_begin >= PEM_MAX_SUPPRESS_LINES
                || *bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
            {
                state.suppress = SuppressState::None;
                out.push(format!("{REDACTED_PLACEHOLDER}\n"));
            }
            return;
        }
        SuppressState::Quoted {
            quote,
            lines_after_open,
            bytes_after_open,
        } => {
            let expected = *quote;
            match find_closing_secret_quote_end(content, expected) {
                QuoteLineMatch::Closing(after_close) => {
                    out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                    state.suppress = transition_from_tail(&content[after_close..]);
                    return;
                }
                QuoteLineMatch::NewOpeningOnLine => {
                    // 命中下一行新字段/认证方案起引号（如连续两条 Bearer " 或 api_key="）：
                    // 不窃取新起引号，先收口旧值并交回常规路径完整处理当前行，保持与 redact_text 同强度。
                    out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                    state.suppress = SuppressState::None;
                }
                QuoteLineMatch::None => {
                    *lines_after_open += 1;
                    *bytes_after_open = bytes_after_open.saturating_add(content.len() + ending_len);
                    if *lines_after_open >= PEM_MAX_SUPPRESS_LINES
                        || *bytes_after_open >= PEM_MAX_SUPPRESS_BYTES
                    {
                        state.suppress = SuppressState::None;
                        out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                    }
                    return;
                }
            }
        }
        SuppressState::None => {}
    }

    // 1. 跨行 PEM 私钥块：先消费同行内完整的内联 PEM 片段；若行尾仍有未闭合 BEGIN（含头含 PRIVATE KEY）即进入抑制态，
    //    此前缀照常脱敏下发，避免丢失所在行上下文（ADR-0015 第 5 节）。
    let (prefix_redacted, unclosed_begin) = scan_pem_line_inline(content);
    if unclosed_begin.is_some() {
        if !prefix_redacted.trim().is_empty() {
            let clean_prefix = redact_line_inline(&prefix_redacted);
            out.push(format!("{clean_prefix}\n"));
        }
        state.suppress = SuppressState::Pem {
            lines_after_begin: 0,
            bytes_after_begin: 0,
        };
        return;
    }

    // 2. 敏感键后未闭合的多行引号值：由统一 `unclosed_secret_quote` 判定（区分普通引号与日志转义 `\"`）。
    if let Some(quote) = unclosed_secret_quote(&prefix_redacted) {
        state.suppress = SuppressState::Quoted {
            quote,
            lines_after_open: 0,
            bytes_after_open: 0,
        };
        return;
    }

    // 3. 常规完整行：单遍统一脱敏；若原行含安全 SGR 且纯文本未命中任何凭据，保留安全 SGR 色彩。
    let clean = redact_line_inline(&prefix_redacted);
    if let Some(ref sgr_line) = safe_sgr
        && clean == content
    {
        out.push(format!("{sgr_line}\n"));
        return;
    }
    out.push(format!("{clean}\n"));
}

enum QuoteLineMatch {
    None,
    Closing(usize),
    NewOpeningOnLine,
}

fn find_closing_secret_quote_end(line: &str, quote: SecretQuote) -> QuoteLineMatch {
    let bytes = line.as_bytes();
    match quote {
        SecretQuote::Plain(expected) => {
            let mut escaped = false;
            for (idx, ch) in line.char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch == expected {
                    if is_next_line_opening_quote(bytes, idx, expected as u8) {
                        return QuoteLineMatch::NewOpeningOnLine;
                    }
                    return QuoteLineMatch::Closing(idx + ch.len_utf8());
                }
            }
            QuoteLineMatch::None
        }
        SecretQuote::EscapedDouble => {
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'"' {
                        if is_next_line_opening_escaped_dquote(bytes, i) {
                            return QuoteLineMatch::NewOpeningOnLine;
                        }
                        return QuoteLineMatch::Closing(i + 2);
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            QuoteLineMatch::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LineRedactor, MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER};

    #[test]
    fn isolates_generic_keys_handles_crlf_remove_clear_and_overlong() {
        let mut redactor: LineRedactor<u8> = LineRedactor::new();

        // 两个独立泛型键互不干扰，且跨分片 CRLF 仅产出单行。
        assert!(redactor.push(1, "Authorization: Bas").is_empty());
        assert_eq!(
            redactor.push(2, "sk-proj.secret123\r\n"),
            vec!["[REDACTED]\n"]
        );
        assert_eq!(
            redactor.push(1, "ic 'cross_line_open\r"),
            Vec::<String>::new()
        );
        assert_eq!(
            redactor.push(1, "\nsecret_body_line\nclosing_quote'\n"),
            vec!["[REDACTED]\n"]
        );

        // 跨分片 CRLF 仅产出单行（`\r` 立即吐出，后续 `\n` 跳过）；孤立 `\r` 亦视为行结束。
        assert_eq!(redactor.push(4, "a\r"), vec!["a\n"]);
        assert_eq!(redactor.push(4, "\nb\r\n"), vec!["b\n"]);
        assert_eq!(
            redactor.push(4, "progress 10%\rprogress 20%\r"),
            vec!["progress 10%\n", "progress 20%\n"]
        );
        assert_eq!(redactor.push(4, "step1\r"), vec!["step1\n"]);
        assert_eq!(redactor.push(4, "step2\n"), vec!["step2\n"]);

        // 恰好达到 MAX_STREAM_LINE_BYTES 正文上限正常输出，超 1 字节触发占位符并丢弃直至换行。
        let exact_line = format!("{}\n", "a".repeat(MAX_STREAM_LINE_BYTES));
        assert_eq!(redactor.push(3, &exact_line), vec![exact_line]);
        let over_one = "b".repeat(MAX_STREAM_LINE_BYTES + 1);
        assert_eq!(
            redactor.push(3, &over_one),
            vec![OVERLONG_LINE_PLACEHOLDER.to_owned()]
        );
        assert!(redactor.push(3, "tail_still_dropped").is_empty());
        assert_eq!(redactor.push(3, "\nrecovered\n"), vec!["recovered\n"]);

        // remove / clear_all 丢弃未结束残行，不影响后续写入。
        assert!(redactor.push(1, "dangling_secret").is_empty());
        redactor.remove(&1);
        assert_eq!(redactor.push(1, "fresh\n"), vec!["fresh\n"]);

        assert!(redactor.push(2, "dangling_two").is_empty());
        redactor.clear_all();
        assert_eq!(redactor.push(2, "after_clear\n"), vec!["after_clear\n"]);
    }

    #[test]
    fn preserves_clean_sgr_lines_and_blocks_sgr_split_secrets_and_colored_pem() {
        let mut redactor: LineRedactor<u8> = LineRedactor::new();

        assert_eq!(
            redactor.push(1, "\x1b[32mPASS\x1b[0m all ok\n"),
            vec!["\x1b[32mPASS\x1b[0m all ok\n"]
        );
        assert_eq!(
            redactor.push(
                1,
                "\x1b[31msk-\x1b[33mant-api03-streamsecret123456\x1b[0m\n"
            ),
            vec!["[REDACTED]\n"]
        );
        assert!(
            redactor
                .push(1, "\x1b[33m-----BEGIN RSA PRIVATE KEY-----\x1b[0m\n")
                .is_empty()
        );
        assert!(
            redactor
                .push(1, "\x1b[33mMIIEowIBAAKCAQEAsecret\x1b[0m\n")
                .is_empty()
        );
        assert_eq!(
            redactor.push(1, "\x1b[33m-----END RSA PRIVATE KEY-----\x1b[0m\n"),
            vec!["[REDACTED]\n"]
        );
    }

    #[test]
    fn quoted_suppression_recovers_after_line_or_byte_cap() {
        use crate::text::{PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES};

        // 1. 按行数上限收敛：单条未闭合敏感引号后连续输出普通日志，达上限后吐出 [REDACTED] 并恢复透传。
        let mut by_lines: LineRedactor<u8> = LineRedactor::new();
        assert!(
            by_lines
                .push(1, "token=\"unclosed_multiline_secret\n")
                .is_empty()
        );
        let mut emitted = Vec::new();
        for i in 0..PEM_MAX_SUPPRESS_LINES {
            emitted.extend(by_lines.push(1, &format!("body_{i}\n")));
        }
        assert_eq!(emitted, vec!["[REDACTED]\n"]);
        assert_eq!(
            by_lines.push(1, "recovered_after_line_cap\n"),
            vec!["recovered_after_line_cap\n"]
        );

        // 2. 按字节上限收敛：单行较长但总行数远低于上限时同样在达字节上限后退出抑制。
        let mut by_bytes: LineRedactor<u8> = LineRedactor::new();
        assert!(
            by_bytes
                .push(2, "password='unclosed_byte_secret\n")
                .is_empty()
        );
        let chunk_line = format!("{}\n", "x".repeat(4096));
        let iterations = (PEM_MAX_SUPPRESS_BYTES / chunk_line.len()) + 1;
        let mut byte_emitted = Vec::new();
        for _ in 0..iterations {
            byte_emitted.extend(by_bytes.push(2, &chunk_line));
        }
        assert!(
            byte_emitted.contains(&"[REDACTED]\n".to_owned()),
            "超过字节上限后必须收敛输出 [REDACTED]，实际: {byte_emitted:?}"
        );
        assert_eq!(
            by_bytes.push(2, "recovered_after_byte_cap\n"),
            vec!["recovered_after_byte_cap\n"]
        );

        // 3. 连续多行 Bearer / KV 未闭合引号不得窃取第二行起引号导致后续跨行正文明文泄露。
        let mut chained: LineRedactor<u8> = LineRedactor::new();
        assert!(
            chained
                .push(3, "Authorization: Bearer \"s1_open\n")
                .is_empty()
        );
        assert_eq!(
            chained.push(3, "Authorization: Bearer \"s2_part1\n"),
            vec!["[REDACTED]\n"]
        );
        assert_eq!(chained.push(3, "s2_part2\"\n"), vec!["[REDACTED]\n"]);
        assert_eq!(
            chained.push(3, "after_bearer=ok\n"),
            vec!["after_bearer=ok\n"]
        );

        assert!(chained.push(4, "token=\"kv1_open\n").is_empty());
        assert_eq!(
            chained.push(4, "api_key=\"kv2_part1\n"),
            vec!["[REDACTED]\n"]
        );
        assert_eq!(chained.push(4, "kv2_part2\"\n"), vec!["[REDACTED]\n"]);
        assert_eq!(chained.push(4, "after_kv=ok\n"), vec!["after_kv=ok\n"]);
    }
}
