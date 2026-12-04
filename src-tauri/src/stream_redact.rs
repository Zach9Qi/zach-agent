//! 工具实时增量输出的行级缓冲与脱敏（见 ADR-0015 第 5 节）。
//!
//! 仅下发完整行（以 `\n`、`\r\n` 或单独 `\r` 结尾），按 `(tool_use_id, channel)` 独立维护状态，
//! 复用 `storage_sqlite` 的脱敏函数、PEM 边界常量与唯一引号判断来源 `unclosed_secret_quote`，
//! 本模块不复制敏感键表。

use std::collections::HashMap;

use agent_core::ToolOutputChannel;
use storage_sqlite::{
    PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, REDACTED_PLACEHOLDER, SecretQuote,
    pem_end_marker_end_offset, redact_text, scan_pem_line_inline, unclosed_secret_quote,
};

use crate::dto::redact_sensitive_text;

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
    Quoted(SecretQuote),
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

/// 按 `(tool_use_id, channel)` 维护的行缓冲与跨行结构脱敏器（纯同步，不持有 `Channel`）。
#[derive(Debug, Default)]
pub struct ToolOutputLineRedactor {
    buffers: HashMap<(String, ToolOutputChannel), ChannelBuffer>,
}

impl ToolOutputLineRedactor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一段增量文本，返回已脱敏且可立即下发的完整行列表；未结束的残行留在缓冲中。
    pub fn push(
        &mut self,
        tool_use_id: &str,
        channel: ToolOutputChannel,
        chunk: &str,
    ) -> Vec<String> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let key = (tool_use_id.to_owned(), channel);
        let state = self.buffers.entry(key).or_default();
        let mut out = Vec::new();
        let bytes = chunk.as_bytes();
        let mut pos = 0;

        if state.skip_leading_lf {
            state.skip_leading_lf = false;
            if bytes.first() == Some(&b'\n') {
                pos = 1;
                // 若该跨分片 `\r\n` 属于 PEM BEGIN 之后的正文行（lines_after_begin > 0），补记这 1 字节以与 redact_text 边界完全一致。
                if let SuppressState::Pem {
                    lines_after_begin,
                    bytes_after_begin,
                } = &mut state.suppress
                    && *lines_after_begin > 0
                {
                    *bytes_after_begin = bytes_after_begin.saturating_add(1);
                    if *bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES {
                        state.suppress = SuppressState::None;
                        out.push(format!("{REDACTED_PLACEHOLDER}\n"));
                    }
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

    /// 单个工具调用结束：清空其 `stdout`/`stderr` 缓冲与抑制态，不补发残行。
    pub fn finish_tool(&mut self, tool_use_id: &str) {
        self.buffers
            .remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stdout));
        self.buffers
            .remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stderr));
    }

    /// 运行结束、取消或失败：清空本次运行的全部缓冲与抑制态。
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
    redact_sensitive_text(&redact_text(content))
}

fn account_suppressed_overlong(
    state: &mut ChannelBuffer,
    total_line_bytes: usize,
    out: &mut Vec<String>,
) {
    if let SuppressState::Pem {
        lines_after_begin,
        bytes_after_begin,
    } = &mut state.suppress
    {
        *lines_after_begin += 1;
        *bytes_after_begin = bytes_after_begin.saturating_add(total_line_bytes);
        if *lines_after_begin >= PEM_MAX_SUPPRESS_LINES
            || *bytes_after_begin >= PEM_MAX_SUPPRESS_BYTES
        {
            state.suppress = SuppressState::None;
            out.push(format!("{REDACTED_PLACEHOLDER}\n"));
        }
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
        return SuppressState::Quoted(next_quote);
    }
    SuppressState::None
}

fn process_complete_line(
    state: &mut ChannelBuffer,
    content: &str,
    ending_len: usize,
    out: &mut Vec<String>,
) {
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
        SuppressState::Quoted(quote) => {
            let expected = *quote;
            let Some(after_close) = find_closing_secret_quote_end(content, expected) else {
                return;
            };
            out.push(format!("{REDACTED_PLACEHOLDER}\n"));
            state.suppress = transition_from_tail(&content[after_close..]);
            return;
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

    // 2. 敏感键后未闭合的多行引号值：由 storage-sqlite 唯一函数判定（区分普通引号与日志转义 `\"`）。
    if let Some(quote) = unclosed_secret_quote(&prefix_redacted) {
        state.suppress = SuppressState::Quoted(quote);
        return;
    }

    // 3. 常规完整行：与 Trace 一致的脱敏再叠加传输边界二次擦除。
    let clean = redact_line_inline(&prefix_redacted);
    out.push(format!("{clean}\n"));
}

fn find_closing_secret_quote_end(line: &str, quote: SecretQuote) -> Option<usize> {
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
                    return Some(idx + ch.len_utf8());
                }
            }
            None
        }
        SecretQuote::EscapedDouble => {
            let bytes = line.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'"' {
                        return Some(i + 2);
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            None
        }
    }
}
