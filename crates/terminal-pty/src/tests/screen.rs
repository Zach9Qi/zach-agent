use crate::filter::SanitizerConfig;
use crate::screen::{
    DEFAULT_SCROLLBACK_ROWS, MAX_MODEL_OUTPUT_BYTES, VirtualScreen, redact_and_truncate_utf8,
    redact_display_and_truncate_utf8, truncate_utf8_prefix_preserving_sgr,
    truncate_utf8_suffix_preserving_sgr,
};

#[test]
fn virtual_screen_collapses_carriage_return_progress_and_emits_dual_redacted_outputs() {
    let mut screen = VirtualScreen::new(80, 10);
    assert_eq!(screen.scrollback_capacity(), DEFAULT_SCROLLBACK_ROWS);

    screen.process(b"\x1b[32m10%\r50%\r100% done\x1b[0m\r\n");
    screen.process(b"token=\x1b[31msk-\x1b[33mant-api03-secretvalue1234567890\x1b[0m\r\n");
    screen.process(b"\x1b[1;34minfo\x1b[0m ok\r\n");

    assert_eq!(screen.cursor_position_1based(), (4, 1));

    let dual = screen.read_sanitized_dual(Some(80));
    assert!(
        dual.plain.contains("100% done"),
        "原地刷新应折叠为终态：{:?}",
        dual.plain
    );
    assert!(
        !dual.plain.contains("10%"),
        "被 \\r 覆写的中间进度不应保留：{:?}",
        dual.plain
    );
    assert!(
        !dual.plain.contains("\x1b["),
        "纯文本不得含任何 ANSI 转义：{:?}",
        dual.plain
    );
    assert!(
        !dual.plain.contains("secretvalue1234567890"),
        "敏感凭据必须脱敏：{:?}",
        dual.plain
    );
    assert!(dual.plain.contains("[REDACTED]"));

    // 展示轨保留未命中敏感词行的 SGR 色彩，且命中被 ANSI 拆分密钥的行整行回落纯文本脱敏结果
    assert!(
        dual.display_ansi.contains("\x1b[0;32m100% done\x1b[0m"),
        "正常彩色行应保留安全 SGR：{:?}",
        dual.display_ansi
    );
    assert!(
        dual.display_ansi.contains("\x1b[0;1;34minfo\x1b[0m ok"),
        "粗体蓝色行应保留安全 SGR：{:?}",
        dual.display_ansi
    );
    assert!(
        !dual.display_ansi.contains("secretvalue1234567890"),
        "被 SGR 拆分的密钥绝不能绕过脱敏：{:?}",
        dual.display_ansi
    );
    assert!(dual.display_ansi.contains("token=[REDACTED]"));

    let replay = screen.replay_ansi(SanitizerConfig::default());
    assert!(replay.contains("100% done"));
    assert!(replay.contains("\x1b[32m"));
}

#[test]
fn virtual_screen_reads_scrollback_and_falls_back_to_visible_frame_in_alternate_screen() {
    let mut screen = VirtualScreen::new(40, 5);
    for i in 1..=20 {
        screen.process(format!("line-{i:02}\r\n").as_bytes());
    }

    let last_12 = screen.read_sanitized_plain_text(Some(12));
    assert!(last_12.contains("line-09"), "应包含回滚历史行：{last_12:?}");
    assert!(last_12.contains("line-20"), "应包含最新行：{last_12:?}");
    assert!(
        !last_12.contains("line-01"),
        "超出 max_lines 的更早行不应包含：{last_12:?}"
    );

    // 切入全屏 TUI 备用缓冲区：自动降级为仅读当前可见帧
    screen.process(b"\x1b[?1049h\x1b[H\x1b[2JTUI_HEADER\r\nTUI_BODY");
    assert!(screen.alternate_screen());
    let alt_text = screen.read_sanitized_plain_text(Some(80));
    assert!(alt_text.contains("TUI_HEADER") && alt_text.contains("TUI_BODY"));
    assert!(
        !alt_text.contains("line-20"),
        "备用缓冲区期间不得混入主屏回滚"
    );

    screen.process(b"\x1b[?1049l");
    assert!(!screen.alternate_screen());
}

#[test]
fn redact_and_truncate_utf8_respects_64kib_cap_and_clean_sgr_line_boundaries() {
    let mut big = "中".repeat(30_000); // 90,000 bytes
    big.push_str("\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.secretpayload123456\n");

    let out = redact_and_truncate_utf8(&big, MAX_MODEL_OUTPUT_BYTES);
    assert!(
        out.len() <= MAX_MODEL_OUTPUT_BYTES,
        "截断后字节数不得超 64 KiB，实际 {}",
        out.len()
    );
    assert!(
        !out.contains("secretpayload123456"),
        "先脱敏再截断，凭据绝不泄露"
    );
    assert!(out.contains("[REDACTED]"));

    let mut colored = String::new();
    for i in 0..3_000 {
        colored.push_str(&format!("\x1b[0;32mrow-{i:04}-payload-0123456789\x1b[0m\n"));
    }
    let truncated_sgr = redact_display_and_truncate_utf8(&colored, 2_048);
    assert!(truncated_sgr.len() <= 2_048);
    assert!(truncated_sgr.starts_with("[已截断较早输出]\n"));
    let first_kept_line = truncated_sgr.lines().nth(1).unwrap_or_default();
    assert!(
        first_kept_line.starts_with("\x1b[0;32mrow-"),
        "SGR 尾部截断必须对齐到完整行首，不产生半截转义序列：{first_kept_line:?}"
    );
}

#[test]
fn read_sanitized_dual_full_plain_keeps_over_64kib_redacted_plain_and_display_ansi() {
    let mut screen = VirtualScreen::new(120, 40);
    for i in 0..1_000 {
        screen.process(
            format!(
                "\x1b[32mrow-{i:04}-payload-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\x1b[0m\r\n"
            )
            .as_bytes(),
        );
    }
    screen.process(b"secret=sk-ant-api03-FULLPLAINSECRET12345678\r\n");

    let full = screen.read_sanitized_dual_full_plain(Some(DEFAULT_SCROLLBACK_ROWS));
    assert!(
        full.plain.len() > MAX_MODEL_OUTPUT_BYTES,
        "full_plain 应保留超过 64 KiB 的全量纯文本，实际 {}B",
        full.plain.len()
    );
    assert!(full.plain.contains("row-0000-payload"));
    assert!(full.plain.contains("secret=[REDACTED]"));
    assert!(!full.plain.contains("FULLPLAINSECRET12345678"));
    assert!(
        full.display_ansi.len() > MAX_MODEL_OUTPUT_BYTES,
        "read_sanitized_dual_full_plain 应对 display_ansi 仅做同源脱敏而不预截断，实际 {}B",
        full.display_ansi.len()
    );
    assert!(full.display_ansi.contains("secret=[REDACTED]"));
    assert!(!full.display_ansi.contains("FULLPLAINSECRET12345678"));
}

#[test]
fn redact_display_tail_truncation_keeps_trailing_newline_last_line_and_plain_numbers() {
    // 1. 单行超长文本末尾含 `\n` 时，不得把整条最新末行误对齐裁空。
    let single_with_nl = format!("{}TAIL_KEEP_OK\n", "x".repeat(200));
    let out_nl = redact_display_and_truncate_utf8(&single_with_nl, 64);
    assert!(out_nl.len() <= 64);
    assert!(
        out_nl.contains("TAIL_KEEP_OK"),
        "带尾换行的超长末行不得被裁空：{out_nl:?}"
    );

    // 2. 截断点恰好落在普通数字 "123ms" 的 '1' 处（前方无未闭合 ESC [）时，不得误吞 "123m"。
    let plain_digits = format!("{}\x1b[0;32mok\x1b[0m 123ms elapsed_end", "z".repeat(40));
    let target_tail = "123ms elapsed_end";
    assert_eq!(
        truncate_utf8_suffix_preserving_sgr(&plain_digits, target_tail.len()),
        target_tail,
        "普通数字加 m 不得被误判为残破 SGR 吞掉"
    );
    let exact_budget = "[已截断较早输出]\n".len() + target_tail.len();
    let out_digits = redact_display_and_truncate_utf8(&plain_digits, exact_budget);
    assert_eq!(
        out_digits,
        format!("[已截断较早输出]\n{target_tail}"),
        "截断点精准落于 '1' 时必须原样保留 123ms elapsed_end：{out_digits:?}"
    );
}

#[test]
fn sgr_prefix_and_suffix_truncation_primitives_preserve_utf8_and_complete_sgr() {
    let s = "前\x1b[38;5;42m中\x1b[0m尾";
    // 前缀截断：切在 SGR 内部（ESC / [ / 参数）均回退到 ESC 之前，切在 m 后则保留完整 SGR。
    assert_eq!(truncate_utf8_prefix_preserving_sgr(s, 3), "前");
    assert_eq!(truncate_utf8_prefix_preserving_sgr(s, 4), "前");
    assert_eq!(truncate_utf8_prefix_preserving_sgr(s, 10), "前");
    assert_eq!(
        truncate_utf8_prefix_preserving_sgr(s, 13),
        "前\x1b[38;5;42m"
    );
    assert_eq!(
        truncate_utf8_prefix_preserving_sgr(s, 16),
        "前\x1b[38;5;42m中"
    );
    assert_eq!(
        truncate_utf8_prefix_preserving_sgr(s, 19),
        "前\x1b[38;5;42m中"
    );

    // 后缀截断：遍历所有字节预算，结果必须严格 <= max_bytes 且首尾不含半截 SGR 参数碎片。
    for max_bytes in 0..=s.len() {
        let suf = truncate_utf8_suffix_preserving_sgr(s, max_bytes);
        assert!(suf.len() <= max_bytes);
        assert!(
            !suf.starts_with('[')
                && !suf.starts_with(';')
                && !suf.starts_with('m')
                && !suf.as_bytes().first().is_some_and(u8::is_ascii_digit),
            "max_bytes={max_bytes} 不得残留半截 SGR：{suf:?}"
        );
    }
    // 恰好落在 `\x1b[38;5;42m` 的 `\x1b` 起点时应完整保留该 SGR。
    assert_eq!(
        truncate_utf8_suffix_preserving_sgr(s, s.len() - 3),
        "\x1b[38;5;42m中\x1b[0m尾"
    );
    // 落在 `m` 字节上时必须跳过整个已切裂 SGR，而非留下孤立 `m`。
    assert_eq!(
        truncate_utf8_suffix_preserving_sgr(s, s.len() - 12),
        "中\x1b[0m尾"
    );
}
