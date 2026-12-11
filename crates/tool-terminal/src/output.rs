use agent_core::estimate_text_tokens;

/// `exec` 与 `terminals` 发往模型的纯文本单次最大字节上限（32 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 32 * 1024;
/// `exec` 与 `terminals` 发往模型的最大估算 Token 上限（与 `read` 及 `micro_prune` 对齐）。
pub const MAX_OUTPUT_TOKENS: u64 = 10_000;
/// `exec` 输出被截断时优先保留的头部命令上下文上限（2 KiB）。
pub const HEAD_KEEP_BYTES: usize = 2 * 1024;
/// 头部上下文保留的 Token 上限，避免高密度多字节头部挤占尾部报错堆栈。
const HEAD_KEEP_TOKENS: u64 = 2_000;

/// 终端 `display_text`（安全 SGR 色彩输出）的展示上限（64 KiB）。
pub const MAX_DISPLAY_BYTES: usize = 64 * 1024;
/// 单次命令流式增量事件累计最大字节上限（128 KiB）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;

/// 判定给定文本是否同时满足 32 KiB 字节上限与 10k 估算 Token 上限。
#[must_use]
pub(crate) fn budget_fits(text: &str) -> bool {
    text.len() <= MAX_OUTPUT_BYTES && estimate_text_tokens(text) <= MAX_OUTPUT_TOKENS
}

/// 沿 UTF-8 字符边界截取不超过 `max_bytes` 的最大前缀。
pub(crate) fn truncate_utf8_prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 沿 UTF-8 字符边界截取同时不超过 `max_bytes` 与 `max_tokens` 的最大前缀。
pub(crate) fn take_prefix_within_budget(text: &str, max_bytes: usize, max_tokens: u64) -> &str {
    let byte_capped = truncate_utf8_prefix(text, max_bytes);
    if estimate_text_tokens(byte_capped) <= max_tokens {
        return byte_capped;
    }
    let mut low = 0usize;
    let mut high = byte_capped.len();
    while low < high {
        let mid = byte_capped.floor_char_boundary(low + (high - low).div_ceil(2));
        if mid == low {
            break;
        }
        if estimate_text_tokens(&byte_capped[..mid]) <= max_tokens {
            low = mid;
        } else {
            high = byte_capped.floor_char_boundary(mid.saturating_sub(1));
        }
    }
    &byte_capped[..low]
}

/// 沿 UTF-8 字符边界截取同时不超过 `max_bytes` 与 `max_tokens` 的最大后缀。
pub(crate) fn take_suffix_within_budget(text: &str, max_bytes: usize, max_tokens: u64) -> &str {
    if max_bytes == 0 || max_tokens == 0 || text.is_empty() {
        return "";
    }
    let raw_start = text.len().saturating_sub(max_bytes);
    let byte_start = text.ceil_char_boundary(raw_start);
    let byte_capped = &text[byte_start..];
    if estimate_text_tokens(byte_capped) <= max_tokens {
        return byte_capped;
    }
    let mut low = byte_start;
    let mut high = text.len();
    while low < high {
        let mid = text.ceil_char_boundary(low + (high - low) / 2);
        if estimate_text_tokens(&text[mid..]) <= max_tokens {
            high = mid;
        } else if mid == high {
            break;
        } else {
            low = text.ceil_char_boundary(mid.saturating_add(1)).min(high);
        }
    }
    &text[high..]
}

/// 在仅保留合法完整 ANSI SGR (`ESC [ ... m`) 序列的前提下，沿 UTF-8 字符边界截取前缀。
pub(crate) fn truncate_utf8_preserving_sgr(text: &str, max_bytes: usize) -> &str {
    let prefix = truncate_utf8_prefix(text, max_bytes);
    let bytes = prefix.as_bytes();
    if let Some(esc_pos) = bytes.iter().rposition(|&b| b == 0x1b) {
        let tail = &bytes[esc_pos..];
        if !tail.contains(&b'm') {
            return &prefix[..esc_pos];
        }
    }
    prefix
}

/// 判断给定状态头与完整纯文本是否需要单级溢写截断。
#[must_use]
pub(crate) fn output_exceeds_budget(header: &str, plain: &str) -> bool {
    if plain.is_empty() {
        return false;
    }
    let full = format!("{header}\n{plain}");
    !budget_fits(&full)
}

fn build_truncation_marker(dropped_bytes: usize, spill_path: Option<&str>) -> String {
    match spill_path {
        Some(path) => format!(
            "[truncated: {dropped_bytes}B omitted; full log saved to {path} (use read with offset/limit)]"
        ),
        None => format!("[truncated: {dropped_bytes}B omitted]"),
    }
}

/// 统一单级头尾合并裁剪（保留前 2 KiB 命令上下文 + 尾部报错堆栈 + 可选全量只读日志路径）。
pub(crate) fn format_with_header_and_spill(
    header: &str,
    plain: &str,
    spill_path: Option<&str>,
) -> String {
    if plain.is_empty() {
        return header.to_owned();
    }
    let full = format!("{header}\n{plain}");
    if budget_fits(&full) {
        return full;
    }

    let head = take_prefix_within_budget(plain, HEAD_KEEP_BYTES, HEAD_KEEP_TOKENS);
    let remainder = &plain[head.len()..];
    let worst_marker = build_truncation_marker(plain.len(), spill_path);
    let prefix_stub = if head.is_empty() {
        format!("{header}\n{worst_marker}\n")
    } else {
        format!("{header}\n{head}\n{worst_marker}\n")
    };
    let tail_max_bytes = MAX_OUTPUT_BYTES.saturating_sub(prefix_stub.len());
    let tail_max_tokens = MAX_OUTPUT_TOKENS.saturating_sub(estimate_text_tokens(&prefix_stub));

    let mut tail = take_suffix_within_budget(remainder, tail_max_bytes, tail_max_tokens);
    loop {
        let dropped = plain.len().saturating_sub(head.len() + tail.len());
        let marker = build_truncation_marker(dropped, spill_path);
        let candidate = match (head.is_empty(), tail.is_empty()) {
            (true, true) => format!("{header}\n{marker}"),
            (false, true) => format!("{header}\n{head}\n{marker}"),
            (true, false) => format!("{header}\n{marker}\n{tail}"),
            (false, false) => format!("{header}\n{head}\n{marker}\n{tail}"),
        };
        if budget_fits(&candidate) || tail.is_empty() {
            return candidate;
        }
        let next_start = tail.ceil_char_boundary(1).min(tail.len());
        tail = &tail[next_start..];
    }
}

/// 为已退出命令构造紧凑结果文本，并在超限时携带溢写全量日志路径。
#[must_use]
pub(crate) fn format_pty_completed_output_with_spill(
    exit_code: i32,
    plain: &str,
    spill_path: Option<&str>,
) -> String {
    let header = format!("exit {exit_code}");
    format_with_header_and_spill(&header, plain, spill_path)
}

/// 为超时命令构造紧凑结果文本，并在超限时携带溢写全量日志路径。
#[must_use]
pub(crate) fn format_pty_timeout_output_with_spill(
    timeout_ms: u64,
    plain: &str,
    spill_path: Option<&str>,
) -> String {
    let header = format!("timeout {timeout_ms}ms");
    format_with_header_and_spill(&header, plain, spill_path)
}

/// 为 `terminals` 读取态构造保留最近末尾输出的结果文本（严格不超过 32 KiB / 10k tokens）。
#[must_use]
pub(crate) fn format_terminals_read_output(header: &str, plain: &str) -> String {
    if plain.is_empty() {
        return header.to_owned();
    }
    let full = format!("{header}\n---\n{plain}");
    if budget_fits(&full) {
        return full;
    }
    let worst_marker = format!("[truncated: {}B omitted]\n", plain.len());
    let prefix = format!("{header}\n---\n{worst_marker}");
    let tail_bytes = MAX_OUTPUT_BYTES.saturating_sub(prefix.len());
    let tail_tokens = MAX_OUTPUT_TOKENS.saturating_sub(estimate_text_tokens(&prefix));
    let mut tail = take_suffix_within_budget(plain, tail_bytes, tail_tokens);
    loop {
        let dropped = plain.len().saturating_sub(tail.len());
        let candidate = if tail.is_empty() {
            format!("{header}\n---\n[truncated: {dropped}B omitted]")
        } else {
            format!("{header}\n---\n[truncated: {dropped}B omitted]\n{tail}")
        };
        if budget_fits(&candidate) || tail.is_empty() {
            return candidate;
        }
        let next_start = tail.ceil_char_boundary(1).min(tail.len());
        tail = &tail[next_start..];
    }
}

/// 为 UI 展示生成独立 `display_text`（保留安全 SGR 色彩并在 64 KiB 内截断）。
#[must_use]
pub(crate) fn format_pty_display_text(display_ansi: &str) -> Option<String> {
    if display_ansi.is_empty() {
        return None;
    }
    Some(truncate_utf8_preserving_sgr(display_ansi, MAX_DISPLAY_BYTES).to_owned())
}
