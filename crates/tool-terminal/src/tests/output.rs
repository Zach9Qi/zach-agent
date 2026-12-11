#![cfg(test)]

use super::{
    MAX_OUTPUT_BYTES, format_pty_completed_output, format_pty_display_text,
    format_pty_timeout_output, truncate_formatted_text, truncate_utf8,
    truncate_utf8_preserving_sgr,
};

#[test]
fn formatting_completed_and_timeout_outputs_preserves_headers() {
    assert_eq!(format_pty_completed_output(0, ""), "exit_code: 0");
    assert_eq!(
        format_pty_completed_output(7, "hello\nerr"),
        "exit_code: 7\nstdout:\nhello\nerr"
    );
    assert_eq!(
        format_pty_timeout_output(5_000, ""),
        "timeout: 命令执行超时（超过 5000 ms），已终止进程树"
    );
    let timed = format_pty_timeout_output(3_000, "partial line");
    assert!(timed.starts_with("timeout: 命令执行超时（超过 3000 ms），已终止进程树\nstdout:\n"));
    assert!(timed.contains("partial line"));
    assert_eq!(format_pty_display_text(""), None);
    assert_eq!(
        format_pty_display_text("\x1b[32mok\x1b[0m"),
        Some("\x1b[32mok\x1b[0m".to_owned())
    );
}

#[test]
fn truncation_respects_utf8_char_boundaries_and_byte_budget() {
    let chunk = "中文测试内容\u{20000}";
    let repeated = chunk.repeat(400);

    for budget in [120usize, 121, 122, 123, 256, 512] {
        let rendered = truncate_formatted_text(&repeated, 0, budget);
        assert!(
            rendered.len() <= budget,
            "输出长度 {} 超过预算 {budget}",
            rendered.len()
        );
        assert!(
            rendered.contains("[输出已截断：丢弃了 "),
            "超限时必须携带截断提示: {rendered}"
        );
        assert!(rendered.ends_with(" 字节]"));
        assert!(!rendered.contains('\u{FFFD}'));
    }

    let huge = "x".repeat(MAX_OUTPUT_BYTES + 2048);
    let capped = format_pty_completed_output(0, &huge);
    assert!(capped.len() <= MAX_OUTPUT_BYTES);
    assert!(capped.contains("[输出已截断：丢弃了 "));
}

#[test]
fn truncate_utf8_preserving_sgr_never_leaves_partial_escape_sequence() {
    let s = "abc\x1b[38;5;42mhello\x1b[0m";
    // 在 ESC 序列中间截断时必须退回到 ESC 之前。
    assert_eq!(truncate_utf8_preserving_sgr(s, 6), "abc");
    assert_eq!(truncate_utf8_preserving_sgr(s, 12), "abc");
    // 刚好包含完整 `\x1b[38;5;42m`（3 + 10 = 13 字节）时允许保留。
    assert_eq!(truncate_utf8_preserving_sgr(s, 13), "abc\x1b[38;5;42m");
    assert_eq!(truncate_utf8_preserving_sgr(s, s.len()), s);
    assert_eq!(truncate_utf8("中文", 4), "中");
}
