use crate::filter::SanitizerConfig;
use crate::screen::{
    DEFAULT_SCROLLBACK_ROWS, MAX_MODEL_OUTPUT_BYTES, VirtualScreen, redact_and_truncate_utf8,
};

#[test]
fn virtual_screen_collapses_carriage_return_progress_and_redacts_secrets_and_nonces() {
    let mut screen = VirtualScreen::new(80, 10);
    assert_eq!(screen.scrollback_capacity(), DEFAULT_SCROLLBACK_ROWS);

    screen.process(b"\x1b[32m10%\r50%\r100% done\x1b[0m\r\n");
    screen.process(b"token=sk-ant-api03-secretvalue1234567890\r\n");
    screen.process(b"nonce_leak=deadbeefcafebabe\r\n");

    assert_eq!(screen.cursor_position_1based(), (4, 1));

    let plain = screen.read_sanitized_plain_text(Some(80), |s| s.replace("deadbeefcafebabe", ""));
    assert!(
        plain.contains("100% done"),
        "原地刷新应折叠为终态：{plain:?}"
    );
    assert!(
        !plain.contains("10%"),
        "被 \\r 覆写的中间进度不应保留：{plain:?}"
    );
    assert!(
        !plain.contains("\x1b["),
        "纯文本不得含任何 ANSI 转义：{plain:?}"
    );
    assert!(
        !plain.contains("sk-ant-api03-secretvalue1234567890"),
        "敏感凭据必须脱敏：{plain:?}"
    );
    assert!(plain.contains("[REDACTED]"), "脱敏占位符应出现：{plain:?}");
    assert!(
        !plain.contains("deadbeefcafebabe"),
        "nonce 必须被擦除：{plain:?}"
    );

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

    let last_12 = screen.read_sanitized_plain_text(Some(12), str::to_owned);
    assert!(last_12.contains("line-09"), "应包含回滚历史行：{last_12:?}");
    assert!(last_12.contains("line-20"), "应包含最新行：{last_12:?}");
    assert!(
        !last_12.contains("line-01"),
        "超出 max_lines 的更早行不应包含：{last_12:?}"
    );

    // 切入全屏 TUI 备用缓冲区：自动降级为仅读当前可见帧
    screen.process(b"\x1b[?1049h\x1b[H\x1b[2JTUI_HEADER\r\nTUI_BODY");
    assert!(screen.alternate_screen());
    let alt_text = screen.read_sanitized_plain_text(Some(80), str::to_owned);
    assert!(alt_text.contains("TUI_HEADER") && alt_text.contains("TUI_BODY"));
    assert!(
        !alt_text.contains("line-20"),
        "备用缓冲区期间不得混入主屏回滚"
    );

    screen.process(b"\x1b[?1049l");
    assert!(!screen.alternate_screen());
}

#[test]
fn redact_and_truncate_utf8_respects_64kib_cap_and_multibyte_char_boundaries() {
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
}
