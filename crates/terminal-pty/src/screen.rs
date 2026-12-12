//! `vt100` 虚拟屏封装：4,000 行回滚、白名单重放快照、纯文本与防绕过安全 SGR 双轨抽取与 64 KiB UTF-8 截断（ADR-0026 第 2～3 节）。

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

/// 从虚拟屏抽取的同源双轨脱敏结果：纯文本发给模型，安全 SGR 仅用于前端终端样式展示。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CapturedScreenOutput {
    pub plain: String,
    pub display_ansi: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CellStyle {
    fg: vt100::Color,
    bg: vt100::Color,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl CellStyle {
    fn from_cell(cell: &vt100::Cell) -> Self {
        Self {
            fg: cell.fgcolor(),
            bg: cell.bgcolor(),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        }
    }

    fn is_default(self) -> bool {
        self == Self::default()
    }

    fn is_visible_empty_space(self) -> bool {
        self.bg != vt100::Color::Default || self.underline || self.inverse
    }

    fn write_sgr(self, out: &mut String) {
        if self.is_default() {
            out.push_str("\x1b[0m");
            return;
        }
        out.push_str("\x1b[0");
        if self.bold {
            out.push_str(";1");
        }
        if self.dim {
            out.push_str(";2");
        }
        if self.italic {
            out.push_str(";3");
        }
        if self.underline {
            out.push_str(";4");
        }
        if self.inverse {
            out.push_str(";7");
        }
        write_sgr_color(out, self.fg, false);
        write_sgr_color(out, self.bg, true);
        out.push('m');
    }
}

fn push_u8_param(out: &mut String, value: u8) {
    out.push(';');
    out.push_str(&value.to_string());
}

fn write_sgr_color(out: &mut String, color: vt100::Color, is_bg: bool) {
    match color {
        vt100::Color::Default => {}
        vt100::Color::Idx(idx) => {
            if idx < 8 {
                let code = if is_bg { 40 + idx } else { 30 + idx };
                push_u8_param(out, code);
            } else if idx < 16 {
                let code = if is_bg {
                    100 + (idx - 8)
                } else {
                    90 + (idx - 8)
                };
                push_u8_param(out, code);
            } else {
                let prefix = if is_bg { 48 } else { 38 };
                push_u8_param(out, prefix);
                out.push_str(";5");
                push_u8_param(out, idx);
            }
        }
        vt100::Color::Rgb(r, g, b) => {
            let prefix = if is_bg { 48 } else { 38 };
            push_u8_param(out, prefix);
            out.push_str(";2");
            push_u8_param(out, r);
            push_u8_param(out, g);
            push_u8_param(out, b);
        }
    }
}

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

    /// 读取纯文本屏幕内容（含历史回滚；全屏备用缓冲区时自动降级可见帧），并完成 `security_redact` 脱敏与 64 KiB 截断。
    pub fn read_sanitized_plain_text(&mut self, max_lines: Option<usize>) -> String {
        let limit = max_lines
            .unwrap_or(DEFAULT_READ_LINES)
            .clamp(1, MAX_READ_LINES);
        let rows = self.collect_rows_dual(limit);
        let plain_joined: String = rows
            .iter()
            .map(|(plain, _)| plain.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        redact_and_truncate_utf8(&plain_joined, MAX_MODEL_OUTPUT_BYTES)
    }

    /// 一次性提取同源双轨脱敏内容（纯文本发给模型，安全 SGR 仅用于前端展示）；
    /// 行数上限可到 `DEFAULT_SCROLLBACK_ROWS`（4,000 行），最终均受 `MAX_MODEL_OUTPUT_BYTES` 字节上限约束。
    pub fn read_sanitized_dual(&mut self, max_lines: Option<usize>) -> CapturedScreenOutput {
        let (plain_joined, sgr_joined) = self.collect_joined_dual(max_lines);

        let plain = redact_and_truncate_utf8(&plain_joined, MAX_MODEL_OUTPUT_BYTES);
        let display_ansi = redact_display_and_truncate_utf8(&sgr_joined, MAX_MODEL_OUTPUT_BYTES);
        CapturedScreenOutput {
            plain,
            display_ansi,
        }
    }

    /// 一次性提取同源双轨脱敏内容，保留全量脱敏纯文本与安全 SGR 展示文本（均不执行预截断），
    /// 供 `tool-terminal` 执行统一单级截断（纯文本 32 KiB / 10k tokens + 完整日志溢写，`display_ansi` 64 KiB 尾部保留）。
    pub fn read_sanitized_dual_full_plain(
        &mut self,
        max_lines: Option<usize>,
    ) -> CapturedScreenOutput {
        let (plain_joined, sgr_joined) = self.collect_joined_dual(max_lines);

        let plain = security_redact::redact_text(&plain_joined);
        let display_ansi = security_redact::redact_display_text(&sgr_joined);
        CapturedScreenOutput {
            plain,
            display_ansi,
        }
    }

    fn collect_joined_dual(&mut self, max_lines: Option<usize>) -> (String, String) {
        let limit = max_lines
            .unwrap_or(DEFAULT_SCROLLBACK_ROWS)
            .clamp(1, DEFAULT_SCROLLBACK_ROWS);
        let rows = self.collect_rows_dual(limit);
        let mut plain_lines = Vec::with_capacity(rows.len());
        let mut sgr_lines = Vec::with_capacity(rows.len());
        for (plain, sgr) in rows {
            plain_lines.push(plain);
            sgr_lines.push(sgr);
        }
        (plain_lines.join("\n"), sgr_lines.join("\n"))
    }

    fn collect_rows_dual(&mut self, limit: usize) -> Vec<(String, String)> {
        let cols = self.cols;
        let screen_rows = usize::from(self.rows);
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);

        let mut rows = Vec::new();
        if screen.alternate_screen() {
            for r in 0..self.rows {
                rows.push(render_visible_row(screen, r, cols));
            }
        } else {
            let sb_len = screen.scrollback_len();
            let mut remaining = sb_len.min(limit.saturating_add(screen_rows));
            while remaining > 0 {
                screen.set_scrollback(remaining);
                let take = remaining.min(screen_rows);
                for r in 0..take {
                    let row_idx = u16::try_from(r).unwrap_or(u16::MAX);
                    rows.push(render_visible_row(screen, row_idx, cols));
                }
                remaining -= take;
            }
            screen.set_scrollback(0);
            for r in 0..self.rows {
                rows.push(render_visible_row(screen, r, cols));
            }
        }

        while rows
            .last()
            .is_some_and(|(plain, sgr)| plain.is_empty() && sgr.is_empty())
        {
            rows.pop();
        }
        if rows.len() > limit {
            let drop_count = rows.len() - limit;
            rows.drain(..drop_count);
        }
        rows
    }
}

fn render_visible_row(screen: &vt100::Screen, row: u16, cols: u16) -> (String, String) {
    let mut last_plain_col = 0u16;
    let mut last_sgr_col = 0u16;

    for c in 0..cols {
        let Some(cell) = screen.cell(row, c) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        let has_non_space = !text.is_empty() && !text.chars().all(|ch| ch == ' ');
        let style = CellStyle::from_cell(cell);
        let end_col = if cell.is_wide() {
            c.saturating_add(2).min(cols)
        } else {
            c.saturating_add(1)
        };
        if has_non_space {
            last_plain_col = end_col;
            last_sgr_col = end_col;
        } else if style.is_visible_empty_space() {
            last_sgr_col = end_col;
        }
    }

    let mut plain = String::new();
    let mut sgr = String::new();
    let mut active_style = CellStyle::default();
    let render_cols = last_plain_col.max(last_sgr_col);

    for c in 0..render_cols {
        let Some(cell) = screen.cell(row, c) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        let ch_str = if text.is_empty() { " " } else { text };
        if c < last_plain_col {
            plain.push_str(ch_str);
        }
        if c < last_sgr_col {
            let style = CellStyle::from_cell(cell);
            if style != active_style {
                style.write_sgr(&mut sgr);
                active_style = style;
            }
            sgr.push_str(ch_str);
        }
    }
    if !active_style.is_default() {
        sgr.push_str("\x1b[0m");
    }
    let plain_trimmed = plain.trim_end().to_owned();
    (plain_trimmed, sgr)
}

/// 沿 UTF-8 字符边界截取不超过 `max_bytes` 的最大前缀，并保证末尾不残留半截 ANSI SGR（`ESC [ ... m`）序列。
#[must_use]
pub fn truncate_utf8_prefix_preserving_sgr(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let end = text.floor_char_boundary(max_bytes);
    let prefix = &text[..end];
    let bytes = prefix.as_bytes();
    if let Some(esc_pos) = bytes.iter().rposition(|&b| b == 0x1b)
        && !is_complete_leading_sgr(&bytes[esc_pos..])
    {
        return &prefix[..esc_pos];
    }
    prefix
}

/// 沿 UTF-8 字符边界截取不超过 `max_bytes` 的最新尾部切片，并保证不切裂 ANSI SGR（`ESC [ ... m`）序列。
/// 若截断后存在后续非空行，优先对齐到下一完整行首，保证每行样式自闭合且无半截转义序列残留。
#[must_use]
pub fn truncate_utf8_suffix_preserving_sgr(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    if max_bytes == 0 {
        return "";
    }
    let mut start = text.ceil_char_boundary(text.len() - max_bytes);
    // 若截断后仍包含后续非空行，优先对齐到下一完整行首，确保 SGR 样式从行首干净开启；
    // 仅当 `\n` 之后仍有非换行内容时才对齐，避免超长末行以 `\n` 结尾时被误裁为空串。
    if let Some(nl) = text[start..].find('\n')
        && text[start + nl + 1..].bytes().any(|b| b != b'\n')
    {
        start += nl + 1;
    } else {
        start = advance_past_split_sgr(text.as_bytes(), start);
    }
    &text[start..]
}

/// 将含安全 SGR 的展示文本按 `max_bytes` 保留尾部最新内容（单级截断真相源）：
/// 未超限时原样返回；超限时在保留尾部最新完整行且不切裂 UTF-8/SGR 的前提下附加 `[已截断较早输出]\n`。
#[must_use]
pub fn truncate_display_tail_utf8(text: &str, max_bytes: usize) -> String {
    truncate_tail_utf8(text, max_bytes, true)
}

/// 将自由文本先经 `security_redact::redact_text` 全量脱敏，再按 `max_bytes` 保留尾部最新内容并做 UTF-8 字符边界安全截断。
#[must_use]
pub fn redact_and_truncate_utf8(raw: &str, max_bytes: usize) -> String {
    let redacted = security_redact::redact_text(raw);
    truncate_tail_utf8(&redacted, max_bytes, false)
}

/// 将含安全 SGR 的展示文本先经防绕过 `security_redact::redact_display_text` 脱敏，
/// 再按 `max_bytes` 保留尾部最新完整行（不切裂 SGR 转义序列）。
#[must_use]
pub fn redact_display_and_truncate_utf8(raw: &str, max_bytes: usize) -> String {
    let redacted = security_redact::redact_display_text(raw);
    truncate_display_tail_utf8(&redacted, max_bytes)
}

fn slice_tail_utf8(text: &str, max_bytes: usize, preserve_sgr: bool) -> &str {
    if preserve_sgr {
        truncate_utf8_suffix_preserving_sgr(text, max_bytes)
    } else {
        &text[text.ceil_char_boundary(text.len().saturating_sub(max_bytes))..]
    }
}

fn truncate_tail_utf8(text: &str, max_bytes: usize, preserve_sgr: bool) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    if max_bytes == 0 {
        return String::new();
    }

    let prefix_len = TRUNCATED_PREFIX.len();
    if max_bytes <= prefix_len {
        return slice_tail_utf8(text, max_bytes, preserve_sgr).to_owned();
    }

    let tail = slice_tail_utf8(text, max_bytes - prefix_len, preserve_sgr);
    let mut out = String::with_capacity(prefix_len + tail.len());
    out.push_str(TRUNCATED_PREFIX);
    out.push_str(tail);
    out
}

const fn is_sgr_param_byte(b: u8) -> bool {
    b.is_ascii_digit() || b == b';' || b == b':'
}

fn is_complete_leading_sgr(bytes: &[u8]) -> bool {
    if bytes.len() < 3 || bytes[0] != 0x1b || bytes[1] != b'[' {
        return false;
    }
    for &b in &bytes[2..] {
        if b == b'm' {
            return true;
        }
        if !is_sgr_param_byte(b) {
            return false;
        }
    }
    false
}

/// 若 `offset` 落在 `bytes` 中某条 ANSI SGR（`ESC [ <0-9;:>* m`）序列内部，
/// 返回紧随该序列终结符 `m` 之后的新偏移；否则原样返回 `offset`，绝不误伤普通正文。
fn advance_past_split_sgr(bytes: &[u8], offset: usize) -> usize {
    if offset >= bytes.len() {
        return bytes.len();
    }
    let Some(esc_pos) = bytes[..offset].iter().rposition(|&b| b == 0x1b) else {
        return offset;
    };
    let mut i = if esc_pos + 1 == offset {
        if bytes.get(offset) != Some(&b'[') {
            return offset;
        }
        offset + 1
    } else if bytes[esc_pos + 1] == b'['
        && bytes[esc_pos + 2..offset]
            .iter()
            .copied()
            .all(is_sgr_param_byte)
    {
        offset
    } else {
        return offset;
    };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'm' {
            return i + 1;
        }
        if !is_sgr_param_byte(b) {
            break;
        }
        i += 1;
    }
    offset
}
