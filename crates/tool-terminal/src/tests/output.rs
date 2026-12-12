#![cfg(test)]

use agent_core::estimate_text_tokens;
use terminal_pty::truncate_utf8_prefix_preserving_sgr;

use crate::output::{
    MAX_DISPLAY_BYTES, MAX_OUTPUT_BYTES, MAX_OUTPUT_TOKENS, format_pty_completed_output_with_spill,
    format_pty_display_text, format_pty_display_text_with_limit,
    format_pty_timeout_output_with_spill,
};

#[test]
fn formatting_completed_and_timeout_outputs_preserves_headers_and_middle_omission() {
    assert_eq!(
        format_pty_completed_output_with_spill(0, "", None),
        "exit 0"
    );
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
            && capped.contains(
                "full log saved to C:/temp/exec_logs/exec_1.log (use read with offset/limit)]"
            ),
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
    let cut = truncate_utf8_prefix_preserving_sgr(s, 7);
    assert_eq!(cut, "abc");

    assert_eq!(format_pty_display_text(""), None);
    let oversized_ansi = "a".repeat(MAX_DISPLAY_BYTES + 500);
    let display = format_pty_display_text(&oversized_ansi).expect("应产生 display_text");
    assert!(display.len() <= MAX_DISPLAY_BYTES);
}

#[test]
fn format_pty_display_text_preserves_latest_tail_and_clean_sgr_without_partial_escape() {
    let mut colored = String::from("\x1b[0;32mHEAD_OLD_ROW_0000\x1b[0m\n");
    for i in 1..2_000 {
        colored.push_str(&format!(
            "\x1b[0;36mmiddle-row-{i:04}-payload-0123456789abcdefghijklmnopqrstuvwxyz\x1b[0m\n"
        ));
    }
    colored.push_str("\x1b[0;31mTAIL_FATAL_STACK_FRAME\x1b[0m\n");
    assert!(colored.len() > MAX_DISPLAY_BYTES);

    let display = format_pty_display_text(&colored).expect("超长彩色输出应返回 display_text");
    assert!(
        display.len() <= MAX_DISPLAY_BYTES,
        "display_text 不得超 MAX_DISPLAY_BYTES，实际 {}B",
        display.len()
    );
    assert!(
        display.contains("\x1b[0;31mTAIL_FATAL_STACK_FRAME\x1b[0m"),
        "超长 display_text 必须保留尾部最新彩色输出"
    );
    assert!(
        !display.contains("HEAD_OLD_ROW_0000"),
        "超长 display_text 应裁去头部较早输出"
    );
    let first_body_line = display
        .strip_prefix("[已截断较早输出]\n")
        .unwrap_or(&display)
        .lines()
        .next()
        .unwrap_or_default();
    assert!(
        first_body_line.starts_with("\x1b[0;36mmiddle-row-")
            || first_body_line.starts_with("\x1b[0;31mTAIL_FATAL_STACK_FRAME"),
        "截断起点必须对齐完整 SGR 行首，不得残留半截 ESC [：{first_body_line:?}"
    );

    // 参数化小上限：无论切在单行彩色 SGR 序列的 ESC / [ / 参数 / m 哪个字节位，均保留尾部且绝无半截转义残留。
    let single_line = "early-prefix-\x1b[38;5;42m中文错误堆栈_TAIL\x1b[0m";
    for limit in 1..=single_line.len() + 32 {
        let out = format_pty_display_text_with_limit(single_line, limit).expect("非空输出");
        assert!(out.len() <= limit, "limit={limit} 实际 {}", out.len());
        let body = out.strip_prefix("[已截断较早输出]\n").unwrap_or(&out);
        assert!(
            !body.starts_with('[') && !body.starts_with("38;") && !body.starts_with("5;42m"),
            "limit={limit} 残留半截 SGR 碎片：{body:?}"
        );
        if limit >= 64 {
            assert!(
                body.contains("中文错误堆栈_TAIL\x1b[0m"),
                "limit={limit} 应保留尾部最新内容：{body:?}"
            );
        }
    }
}
