//! `vt100` 虚拟屏封装：4,000 行回滚、白名单重放快照、纯文本抽取、64 KiB UTF-8 截断与统一脱敏（ADR-0026 第 2～3 节）。

use std::fmt;
use std::num::NonZeroU16;

use crate::filter::{SanitizerConfig, sanitize_replay_ansi};

/// 虚拟屏历史回滚上限行数。
pub const DEFAULT_SCROLLBACK_ROWS: usize = 4_000;

/// 发给模型与审计轨的纯文本最大字节数（64 KiB，UTF-8 安全截断）。
pub const MAX_MODEL_OUTPUT_BYTES: usize = 64 * 1024;

/// 终端只读读取工具默认返回行数。
pub const DEFAULT_READ_LINES: usize = 80;

/// 终端只读读取工具最大允许行数。
pub const MAX_READ_LINES: usize = 400;

const TRUNCATED_PREFIX: &str = "[已截断较早输出]\n";

/// 内嵌 `vt100::Parser` 的虚拟终端状态封装。
pub struct VirtualScreen {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
}

impl fmt::Debug for VirtualScreen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VirtualScreen")
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("alternate_screen", &self.alternate_screen())
            .field("scrollback_len", &self.parser.screen().scrollback_len())
            .finish()
    }
}

fn non_zero_dim(v: u16, fallback: u16) -> NonZeroU16 {
    NonZeroU16::new(v)
        .or_else(|| NonZeroU16::new(fallback))
        .unwrap_or(vt100::Parser::DEFAULT_ROWS)
}

impl VirtualScreen {
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Self {
        let cols_nz = non_zero_dim(cols, 80);
        let rows_nz = non_zero_dim(rows, 24);
        Self {
            parser: vt100::Parser::new(rows_nz, cols_nz, DEFAULT_SCROLLBACK_ROWS),
            cols: cols_nz.get(),
            rows: rows_nz.get(),
        }
    }

    pub fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols_nz = non_zero_dim(cols, self.cols);
        let rows_nz = non_zero_dim(rows, self.rows);
        self.cols = cols_nz.get();
        self.rows = rows_nz.get();
        self.parser.set_size(rows_nz, cols_nz);
    }

    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// 返回当前光标 1-based `(row, col)` 坐标（供 Rust 侧代答 `CSI 6 n`）。
    #[must_use]
    pub fn cursor_position_1based(&self) -> (u16, u16) {
        let (row, col) = self.parser.screen().cursor_position();
        (row.saturating_add(1), col.saturating_add(1))
    }

    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    #[must_use]
    pub fn scrollback_capacity(&self) -> usize {
        self.parser.screen().scrollback_capacity()
    }

    /// 生成经过统一转义白名单过滤的屏幕重放 ANSI 字符串。
    #[must_use]
    pub fn replay_ansi(&self, config: SanitizerConfig) -> String {
        let formatted = self.parser.screen().contents_formatted();
        sanitize_replay_ansi(&formatted, config)
    }

    /// 读取纯文本屏幕内容（含历史回滚；全屏备用缓冲区时自动降级可见帧），并完成 `nonce` 擦除、`security_redact` 脱敏与 64 KiB UTF-8 安全截断。
    pub fn read_sanitized_plain_text(
        &mut self,
        max_lines: Option<usize>,
        scrub_nonce: impl Fn(&str) -> String,
    ) -> String {
        let limit = max_lines
            .unwrap_or(DEFAULT_READ_LINES)
            .clamp(1, MAX_READ_LINES);
        let raw_lines = self.collect_plain_lines(limit);
        let joined = raw_lines.join("\n");
        let scrubbed = scrub_nonce(&joined);
        redact_and_truncate_utf8(&scrubbed, MAX_MODEL_OUTPUT_BYTES)
    }

    fn collect_plain_lines(&mut self, limit: usize) -> Vec<String> {
        let cols = self.cols;
        let screen_rows = usize::from(self.rows);
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);

        let mut lines = Vec::new();
        if screen.alternate_screen() {
            for row in screen.rows(0, cols) {
                lines.push(row.trim_end().to_owned());
            }
        } else {
            let sb_len = screen.scrollback_len();
            let mut remaining = sb_len.min(limit.saturating_add(screen_rows));
            while remaining > 0 {
                screen.set_scrollback(remaining);
                let take = remaining.min(screen_rows);
                for row in screen.rows(0, cols).take(take) {
                    lines.push(row.trim_end().to_owned());
                }
                remaining -= take;
            }
            screen.set_scrollback(0);
            for row in screen.rows(0, cols) {
                lines.push(row.trim_end().to_owned());
            }
        }

        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        if lines.len() > limit {
            let drop_count = lines.len() - limit;
            lines.drain(..drop_count);
        }
        lines
    }
}

/// 将自由文本先经 `security_redact::redact_text` 全量脱敏，再按 `max_bytes` 保留尾部最新内容并做 UTF-8 字符边界安全截断。
#[must_use]
pub fn redact_and_truncate_utf8(raw: &str, max_bytes: usize) -> String {
    let redacted = security_redact::redact_text(raw);
    if redacted.len() <= max_bytes {
        return redacted;
    }
    if max_bytes == 0 {
        return String::new();
    }

    let prefix_len = TRUNCATED_PREFIX.len();
    if max_bytes <= prefix_len {
        let mut start = redacted.len() - max_bytes;
        while start < redacted.len() && !redacted.is_char_boundary(start) {
            start += 1;
        }
        return redacted[start..].to_owned();
    }

    let tail_budget = max_bytes - prefix_len;
    let mut start = redacted.len() - tail_budget;
    while start < redacted.len() && !redacted.is_char_boundary(start) {
        start += 1;
    }
    let mut out = String::with_capacity(prefix_len + (redacted.len() - start));
    out.push_str(TRUNCATED_PREFIX);
    out.push_str(&redacted[start..]);
    out
}
