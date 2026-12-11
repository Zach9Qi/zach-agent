#![cfg(test)]

use agent_core::estimate_text_tokens;

use crate::output::{
    MAX_DISPLAY_BYTES, MAX_OUTPUT_BYTES, MAX_OUTPUT_TOKENS,
    format_pty_completed_output_with_spill, format_pty_display_text,
    format_pty_timeout_output_with_spill, truncate_utf8_preserving_sgr,
};

#[test]
fn formatting_completed_and_timeout_outputs_preserves_headers_and_middle_omission() {
    assert_eq!(format_pty_completed_output_with_spill(0, "", None), "exit 0");
    assert_eq!(
        format_pty_completed_output_with_spill(0, "ok\n", None),
        "exit 0\nok\n"
    );
    assert_eq!(
        format_pty_completed_output_with_spill(17, "boom", None),
        "exit 17\nboom"
    );
    assert_eq!(
        format_pty_timeout_output_with_spill(30_000, "", None),
        "timeout 30000ms"
    );
    assert_eq!(
        format_pty_timeout_output_with_spill(5_000, "partial", None),
        "timeout 5000ms\npartial"
    );

    let head_tag = "HEAD_CMD_CONTEXT";
    let tail_tag = "FINAL_STACK_FRAME_ERROR";
    let padding = "x".repeat(MAX_OUTPUT_BYTES + 8192);
    let huge = format!("{head_tag}\n{padding}\n{tail_tag}");

    let capped =
        format_pty_completed_output_with_spill(1, &huge, Some("C:/temp/exec_logs/exec_1.log"));
    assert!(capped.starts_with("exit 1\n"));
    assert!(capped.len() <= MAX_OUTPUT_BYTES);
    assert!(estimate_text_tokens(&capped) <= MAX_OUTPUT_TOKENS);
    assert!(capped.contains(head_tag), "应保留头部 2 KiB 命令上下文");
    assert!(capped.contains(tail_tag), "应保留尾部报错堆栈");
    assert!(
        capped.contains("[truncated: ")
            && capped.contains("full log saved to C:/temp/exec_logs/exec_1.log (use read with offset/limit)]"),
        "应包含完整只读溢写日志提示: {capped}"
    );
}

#[test]
fn cjk_heavy_output_enforces_token_cap_strictly() {
    let huge_cjk = format!("前缀{}\n{}", "汉".repeat(12_000), "末尾出错栈");
    let capped = format_pty_completed_output_with_spill(2, &huge_cjk, None);
    assert!(capped.len() <= MAX_OUTPUT_BYTES);
    assert!(estimate_text_tokens(&capped) <= MAX_OUTPUT_TOKENS);
    assert!(capped.contains("前缀"));
    assert!(capped.contains("末尾出错栈"));
}

#[test]
fn truncate_utf8_preserving_sgr_never_leaves_partial_escape_sequence() {
    let s = "abc\x1b[38;5;42mhello\x1b[0m";
    let cut = truncate_utf8_preserving_sgr(s, 7);
    assert_eq!(cut, "abc");

    assert_eq!(format_pty_display_text(""), None);
    let oversized_ansi = "a".repeat(MAX_DISPLAY_BYTES + 500);
    let display = format_pty_display_text(&oversized_ansi).expect("应产生 display_text");
    assert!(display.len() <= MAX_DISPLAY_BYTES);
}
