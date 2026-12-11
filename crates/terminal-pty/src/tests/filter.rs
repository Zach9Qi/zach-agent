use crate::filter::{
    ALLOWED_OSC8_SCHEMES, MAX_SEQUENCE_BYTES, OutputSanitizer, SanitizedAction, SanitizerConfig,
    format_dsr_cursor_reply, sanitize_replay_ansi,
};
use crate::osc633::Osc633Event;

fn feed_collect(bytes: &[u8], config: SanitizerConfig) -> (String, Vec<Osc633Event>, usize) {
    let mut sanitizer = OutputSanitizer::new(config);
    let mut out = Vec::new();
    let mut events = Vec::new();
    let mut dsr = 0usize;
    for action in sanitizer.feed(bytes) {
        match action {
            SanitizedAction::Display(chunk) => out.extend_from_slice(&chunk),
            SanitizedAction::Osc633(ev) => events.push(ev),
            SanitizedAction::DsrCursorQuery => dsr += 1,
        }
    }
    (String::from_utf8(out).expect("合法 UTF-8"), events, dsr)
}

fn feed_byte_by_byte(bytes: &[u8], config: SanitizerConfig) -> (String, Vec<Osc633Event>, usize) {
    let mut sanitizer = OutputSanitizer::new(config);
    let mut out = Vec::new();
    let mut events = Vec::new();
    let mut dsr = 0usize;
    for &b in bytes {
        for action in sanitizer.feed(&[b]) {
            match action {
                SanitizedAction::Display(chunk) => out.extend_from_slice(&chunk),
                SanitizedAction::Osc633(ev) => events.push(ev),
                SanitizedAction::DsrCursorQuery => dsr += 1,
            }
        }
    }
    (String::from_utf8(out).expect("合法 UTF-8"), events, dsr)
}

#[test]
fn sanitizer_allows_c0_whitelist_sgr_standard_csi_dec_private_modes_and_basic_esc() {
    let input = concat!(
        "hello\r\n\t\x08\x07中文",
        "\x1b[38;2;10;20;30mRGB\x1b[0m",
        "\x1b[2J\x1b[H\x1b[1;24r\x1b[5A\x1b[K",
        "\x1b[?25l\x1b[?25h\x1b[?1049h\x1b[?1049l\x1b[?47h\x1b[?47l",
        "\x1b[?2004h\x1b[?2004l\x1b[?1h\x1b[?1l\x1b[?7h\x1b[?7l",
        "\x1b7\x1b8\x1bM\x1b=\x1b>"
    );

    let (whole, events, dsr) = feed_collect(input.as_bytes(), SanitizerConfig::default());
    assert_eq!(whole, input);
    assert!(events.is_empty());
    assert_eq!(dsr, 0);

    let (chunked, events2, dsr2) = feed_byte_by_byte(input.as_bytes(), SanitizerConfig::default());
    assert_eq!(chunked, input);
    assert!(events2.is_empty());
    assert_eq!(dsr2, 0);
}

#[test]
fn sanitizer_strips_dangerous_c0_utf8_c1_osc52_titles_dcs_apc_pm_and_unknown_csi() {
    let payload = concat!(
        "A",
        "\x00\x01\x0b\x0c\x7f",
        "\u{0085}\u{009b}31m\u{009d}52;c;ZGF0YQ==\x07",
        "\x1b]52;c;c2VjcmV0\x07",
        "\x1b]52;c;c2VjcmV0\x1b\\",
        "\x1b]0;Evil Title\x07",
        "\x1b]1;Icon\x07",
        "\x1b]2;Window\x1b\\",
        "\x1bP+q544e\x1b\\",
        "\x1b_G=1\x1b\\",
        "\x1b^private\x1b\\",
        "\x1bXsos\x1b\\",
        "\x1b[8;40;120t",
        "\x1b[c\x1b[>0c\x1b[5n",
        "\x1bc\x1b(0",
        "\x1b[?1000h\x1b[?25;1000;1049h",
        "B"
    );

    let (whole, _, dsr) = feed_collect(payload.as_bytes(), SanitizerConfig::default());
    assert_eq!(dsr, 0);
    // 混合 DEC 私有模式仅保留白名单子集 ?25;1049h，其余所有攻击序列全部剥离。
    // 注意 \u{009b} 被剥离后后续明文 "31m" 仍是普通文本而非转义，但 \x1b]52 等全部不可见。
    assert!(whole.starts_with('A'));
    assert!(whole.ends_with("\x1b[?25;1049hB"), "实际输出：{whole:?}");
    assert!(!whole.contains("c2VjcmV0"), "OSC 52 内容必须被剥离");
    assert!(!whole.contains("Evil Title"), "OSC 0 标题必须被剥离");
    assert!(!whole.contains("Window"), "OSC 2 标题必须被剥离");
    assert!(!whole.contains("+q544e"), "DCS 必须被剥离");
    assert!(!whole.contains("G=1"), "APC 必须被剥离");
    assert!(!whole.contains("private"), "PM 必须被剥离");
    assert!(!whole.contains("sos"), "SOS 必须被剥离");
    assert!(!whole.contains("?1000"), "非白名单 DEC 私有模式必须剥离");
    assert!(!whole.contains('\0'));
    assert!(!whole.contains('\u{009b}'));

    let (chunked, _, _) = feed_byte_by_byte(payload.as_bytes(), SanitizerConfig::default());
    assert_eq!(chunked, whole, "逐字节分片过滤结果必须与整块完全一致");
}

#[test]
fn sanitizer_blocks_osc8_by_default_and_forbids_file_scheme_even_when_enabled() {
    assert_eq!(ALLOWED_OSC8_SCHEMES, &["http://", "https://"]);

    let link_stream = concat!(
        "\x1b]8;;https://example.com/docs\x07Docs\x1b]8;;\x07|",
        "\x1b]8;;http://localhost:8080\x07Local\x1b]8;;\x07|",
        "\x1b]8;;file:///etc/passwd\x07Secret\x1b]8;;\x07|",
        "\x1b]8;;FILE://C:/Windows/win.ini\x07Win\x1b]8;;\x07|",
        "\x1b]8;;javascript:alert(1)\x07Js\x1b]8;;\x07"
    );

    // 默认关闭 OSC 8：连 https:// 链接序列也剥离，只留可见文字。
    let (default_out, _, _) = feed_collect(link_stream.as_bytes(), SanitizerConfig::default());
    assert_eq!(default_out, "Docs|Local|Secret|Win|Js");

    // 开启 OSC 8：仅放行 http:// 与 https://（及闭合空 URI），file:// 与 javascript: 必须剥离。
    let enabled = SanitizerConfig {
        allow_osc8_hyperlinks: true,
    };
    let (enabled_out, _, _) = feed_collect(link_stream.as_bytes(), enabled);
    assert!(enabled_out.contains("https://example.com/docs"));
    assert!(enabled_out.contains("http://localhost:8080"));
    assert!(!enabled_out.contains("file://"));
    assert!(!enabled_out.contains("FILE://"));
    assert!(!enabled_out.contains("javascript:"));
    assert!(enabled_out.contains("Secret"));

    let (chunked, _, _) = feed_byte_by_byte(link_stream.as_bytes(), enabled);
    assert_eq!(chunked, enabled_out);
}

#[test]
fn sanitizer_intercepts_csi_6n_and_extracts_osc633_with_bel_or_st() {
    let stream = concat!(
        "pre",
        "\x1b[6n",
        "\x1b]633;A\x07",
        "\x1b]633;C;deadbeef\x1b\\",
        "mid",
        "\x1b[?6n",
        "\x1b]633;P;Nonce=deadbeef;Cwd=C:\\work\\dir\x07",
        "\x1b]633;D;0;deadbeef\x07",
        "post"
    );

    let mut sanitizer = OutputSanitizer::new(SanitizerConfig::default());
    let actions = sanitizer.feed(stream.as_bytes());
    let mut display_chunks = Vec::new();
    let mut events = Vec::new();
    let mut dsr_positions = Vec::new();

    for (idx, act) in actions.into_iter().enumerate() {
        match act {
            SanitizedAction::Display(b) => display_chunks.push(String::from_utf8(b).expect("utf8")),
            SanitizedAction::Osc633(ev) => events.push(ev),
            SanitizedAction::DsrCursorQuery => dsr_positions.push(idx),
        }
    }

    assert_eq!(display_chunks, vec!["pre", "mid", "post"]);
    assert_eq!(dsr_positions.len(), 2);
    assert_eq!(
        events,
        vec![
            Osc633Event::PromptStart,
            Osc633Event::CommandStart {
                nonce: Some("deadbeef".to_owned()),
            },
            Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: r"C:\work\dir".to_owned(),
                nonce: Some("deadbeef".to_owned()),
            },
            Osc633Event::CommandFinished {
                exit_code: Some(0),
                nonce: Some("deadbeef".to_owned()),
            },
        ]
    );
    assert_eq!(format_dsr_cursor_reply(3, 12), b"\x1b[3;12R");
}

#[test]
fn sanitizer_bounds_unterminated_sequences_and_sanitizes_replay_ansi() {
    let mut oversized = b"\x1b]52;c;".to_vec();
    oversized.resize(MAX_SEQUENCE_BYTES + 128, b'A');
    oversized.extend_from_slice(b"TAIL_OK");

    let (out, _, _) = feed_collect(&oversized, SanitizerConfig::default());
    assert!(out.ends_with("TAIL_OK"), "超长未闭合序列丢弃后须恢复常态");
    assert!(out.len() < MAX_SEQUENCE_BYTES);

    let replay = sanitize_replay_ansi(
        "\x1b[?25h\x1b[32mOK\x1b[0m\x1b]52;c;hack\x07\x1b[?1000h",
        SanitizerConfig::default(),
    );
    assert_eq!(replay, "\x1b[?25h\x1b[32mOK\x1b[0m");

    let echoed = crate::filter::sanitize_echo_command(
        "echo ok\x1b]52;c;c2VjcmV0\x07\x1b[?1049h\x1b[31mred\x1b[0m\nline2\u{009b}2J",
    );
    assert_eq!(echoed, "echo okred line22J");
    assert!(!echoed.contains("c2VjcmV0"));
    assert!(!echoed.contains('\x1b'));
    assert!(!echoed.contains("1049"));
}
