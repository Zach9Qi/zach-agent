//! 有界输出格式化与 64 KiB UTF-8 安全截断。

/// 单次命令执行期流式增量累计推送上限（128 KiB；ADR-0015 第 4 节）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;
/// 合并格式化后的最终输出上限（64 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// 在 UTF-8 截断基础上避免把末尾的 ANSI CSI SGR 序列（`\x1b[...`）截成半截残留控制字符。
pub(crate) fn truncate_utf8_preserving_sgr(s: &str, max_bytes: usize) -> &str {
    let prefix = truncate_utf8(s, max_bytes);
    if prefix.len() == s.len() {
        return prefix;
    }
    if let Some(last_esc) = prefix.rfind('\x1b') {
        let tail = &prefix[last_esc..];
        let complete_sgr = tail.starts_with("\x1b[")
            && tail.ends_with('m')
            && tail[2..tail.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b';' || b == b':');
        if !complete_sgr {
            return &prefix[..last_esc];
        }
    }
    prefix
}

fn format_truncation_notice(discarded_bytes: usize) -> String {
    format!("\n[输出已截断：丢弃了 {discarded_bytes} 字节]")
}

pub(crate) fn truncate_formatted_text(
    raw_merged: &str,
    stream_discarded: usize,
    max_output_bytes: usize,
) -> String {
    if stream_discarded == 0 && raw_merged.len() <= max_output_bytes {
        return raw_merged.to_owned();
    }

    // 截断提示本身的字节数随 N 位数变化，迭代不动点单调收敛（通常 2~3 次）。
    let mut extra_discarded: usize = 0;
    loop {
        let total_discarded = stream_discarded.saturating_add(extra_discarded);
        let notice = format_truncation_notice(total_discarded);
        if notice.len() >= max_output_bytes {
            return truncate_utf8(&notice, max_output_bytes).to_owned();
        }
        let budget = max_output_bytes - notice.len();
        let prefix = truncate_utf8(raw_merged, budget);
        let new_extra_discarded = raw_merged.len() - prefix.len();
        if new_extra_discarded == extra_discarded {
            let mut out = String::with_capacity(prefix.len() + notice.len());
            out.push_str(prefix);
            out.push_str(&notice);
            return out;
        }
        extra_discarded = new_extra_discarded;
    }
}

/// 格式化一次性 PTY 已退出命令的脱敏纯文本输出（发给模型，不含 ANSI 序列）。
#[must_use]
pub(crate) fn format_pty_completed_output(exit_code: i32, sanitized_output: &str) -> String {
    let header = format!("exit_code: {exit_code}");
    if sanitized_output.is_empty() {
        return header;
    }
    let mut raw = String::with_capacity(header.len() + 9 + sanitized_output.len());
    raw.push_str(&header);
    raw.push_str("\nstdout:\n");
    raw.push_str(sanitized_output);
    truncate_formatted_text(&raw, 0, MAX_OUTPUT_BYTES)
}

/// 格式化一次性 PTY 超时并已终止进程树时的脱敏纯文本输出（发给模型，不含 ANSI 序列）。
#[must_use]
pub(crate) fn format_pty_timeout_output(timeout_ms: u64, sanitized_output: &str) -> String {
    let header = format!("timeout: 命令执行超时（超过 {timeout_ms} ms），已终止进程树");
    if sanitized_output.is_empty() {
        return header;
    }
    let mut raw = String::with_capacity(header.len() + 9 + sanitized_output.len());
    raw.push_str(&header);
    raw.push_str("\nstdout:\n");
    raw.push_str(sanitized_output);
    truncate_formatted_text(&raw, 0, MAX_OUTPUT_BYTES)
}

/// 生成供 UI 内嵌终端展示与 Trace 落盘的可选 `display_text`（空输出返回 `None`）。
#[must_use]
pub(crate) fn format_pty_display_text(display_ansi: &str) -> Option<String> {
    (!display_ansi.is_empty()).then(|| display_ansi.to_owned())
}

#[cfg(test)]
#[path = "tests/output.rs"]
mod tests;
