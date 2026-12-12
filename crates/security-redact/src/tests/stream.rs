#![cfg(test)]

use super::{LineRedactor, MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER};

#[test]
fn isolates_generic_keys_handles_crlf_remove_clear_and_overlong() {
    let mut redactor: LineRedactor<u8> = LineRedactor::new();

    // 两个独立泛型键互不干扰，且跨分片 CRLF 仅产出单行。
    assert!(redactor.push(1, "Authorization: Bas").is_empty());
    assert_eq!(
        redactor.push(2, "sk-proj.secret123\r\n"),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(
        redactor.push(1, "ic 'cross_line_open\r"),
        Vec::<String>::new()
    );
    assert_eq!(
        redactor.push(1, "\nsecret_body_line\nclosing_quote'\n"),
        vec!["[REDACTED]\n"]
    );

    // 跨分片 CRLF 仅产出单行（`\r` 立即吐出，后续 `\n` 跳过）；孤立 `\r` 亦视为行结束。
    assert_eq!(redactor.push(4, "a\r"), vec!["a\n"]);
    assert_eq!(redactor.push(4, "\nb\r\n"), vec!["b\n"]);
    assert_eq!(
        redactor.push(4, "progress 10%\rprogress 20%\r"),
        vec!["progress 10%\n", "progress 20%\n"]
    );
    assert_eq!(redactor.push(4, "step1\r"), vec!["step1\n"]);
    assert_eq!(redactor.push(4, "step2\n"), vec!["step2\n"]);

    // 恰好达到 MAX_STREAM_LINE_BYTES 正文上限正常输出，超 1 字节触发占位符并丢弃直至换行。
    let exact_line = format!("{}\n", "a".repeat(MAX_STREAM_LINE_BYTES));
    assert_eq!(redactor.push(3, &exact_line), vec![exact_line]);
    let over_one = "b".repeat(MAX_STREAM_LINE_BYTES + 1);
    assert_eq!(
        redactor.push(3, &over_one),
        vec![OVERLONG_LINE_PLACEHOLDER.to_owned()]
    );
    assert!(redactor.push(3, "tail_still_dropped").is_empty());
    assert_eq!(redactor.push(3, "\nrecovered\n"), vec!["recovered\n"]);

    // remove / clear_all 丢弃未结束残行，不影响后续写入。
    assert!(redactor.push(1, "dangling_secret").is_empty());
    redactor.remove(&1);
    assert_eq!(redactor.push(1, "fresh\n"), vec!["fresh\n"]);

    assert!(redactor.push(2, "dangling_two").is_empty());
    redactor.clear_all();
    assert_eq!(redactor.push(2, "after_clear\n"), vec!["after_clear\n"]);
}

#[test]
fn preserves_clean_sgr_lines_and_blocks_sgr_split_secrets_and_colored_pem() {
    let mut redactor: LineRedactor<u8> = LineRedactor::new();

    assert_eq!(
        redactor.push(1, "\x1b[32mPASS\x1b[0m all ok\n"),
        vec!["\x1b[32mPASS\x1b[0m all ok\n"]
    );
    assert_eq!(
        redactor.push(
            1,
            "\x1b[31msk-\x1b[33mant-api03-streamsecret123456\x1b[0m\n"
        ),
        vec!["[REDACTED]\n"]
    );
    assert!(
        redactor
            .push(1, "\x1b[33m-----BEGIN RSA PRIVATE KEY-----\x1b[0m\n")
            .is_empty()
    );
    assert!(
        redactor
            .push(1, "\x1b[33mMIIEowIBAAKCAQEAsecret\x1b[0m\n")
            .is_empty()
    );
    assert_eq!(
        redactor.push(1, "\x1b[33m-----END RSA PRIVATE KEY-----\x1b[0m\n"),
        vec!["[REDACTED]\n"]
    );
}

#[test]
fn quoted_suppression_recovers_after_line_or_byte_cap() {
    use crate::text::{PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES};

    // 1. 按行数上限收敛：单条未闭合敏感引号后连续输出普通日志，达上限后吐出 [REDACTED] 并恢复透传。
    let mut by_lines: LineRedactor<u8> = LineRedactor::new();
    assert!(
        by_lines
            .push(1, "token=\"unclosed_multiline_secret\n")
            .is_empty()
    );
    let mut emitted = Vec::new();
    for i in 0..PEM_MAX_SUPPRESS_LINES {
        emitted.extend(by_lines.push(1, &format!("body_{i}\n")));
    }
    assert_eq!(emitted, vec!["[REDACTED]\n"]);
    assert_eq!(
        by_lines.push(1, "recovered_after_line_cap\n"),
        vec!["recovered_after_line_cap\n"]
    );

    // 2. 按字节上限收敛：单行较长但总行数远低于上限时同样在达字节上限后退出抑制。
    let mut by_bytes: LineRedactor<u8> = LineRedactor::new();
    assert!(
        by_bytes
            .push(2, "password='unclosed_byte_secret\n")
            .is_empty()
    );
    let chunk_line = format!("{}\n", "x".repeat(4096));
    let iterations = (PEM_MAX_SUPPRESS_BYTES / chunk_line.len()) + 1;
    let mut byte_emitted = Vec::new();
    for _ in 0..iterations {
        byte_emitted.extend(by_bytes.push(2, &chunk_line));
    }
    assert!(
        byte_emitted.contains(&"[REDACTED]\n".to_owned()),
        "超过字节上限后必须收敛输出 [REDACTED]，实际: {byte_emitted:?}"
    );
    assert_eq!(
        by_bytes.push(2, "recovered_after_byte_cap\n"),
        vec!["recovered_after_byte_cap\n"]
    );

    // 3. 连续多行 Bearer / KV 未闭合引号不得窃取第二行起引号导致后续跨行正文明文泄露。
    let mut chained: LineRedactor<u8> = LineRedactor::new();
    assert!(
        chained
            .push(3, "Authorization: Bearer \"s1_open\n")
            .is_empty()
    );
    assert_eq!(
        chained.push(3, "Authorization: Bearer \"s2_part1\n"),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(chained.push(3, "s2_part2\"\n"), vec!["[REDACTED]\n"]);
    assert_eq!(
        chained.push(3, "after_bearer=ok\n"),
        vec!["after_bearer=ok\n"]
    );

    assert!(chained.push(4, "token=\"kv1_open\n").is_empty());
    assert_eq!(
        chained.push(4, "api_key=\"kv2_part1\n"),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(chained.push(4, "kv2_part2\"\n"), vec!["[REDACTED]\n"]);
    assert_eq!(chained.push(4, "after_kv=ok\n"), vec!["after_kv=ok\n"]);
}

#[test]
fn pem_suppression_enforces_line_and_byte_caps_split_crlf_and_overlong() {
    use crate::text::{PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES};

    // 1. SuppressState::Pem 行数上限：满 PEM_MAX_SUPPRESS_LINES 行强制退出抑制。
    let mut pem_lines: LineRedactor<u8> = LineRedactor::new();
    assert!(
        pem_lines
            .push(1, "-----BEGIN PRIVATE KEY-----\n")
            .is_empty()
    );
    let mut emitted = Vec::new();
    for i in 0..PEM_MAX_SUPPRESS_LINES {
        emitted.extend(pem_lines.push(1, &format!("body_{i}\n")));
    }
    assert_eq!(emitted, vec!["[REDACTED]\n"]);
    assert_eq!(
        pem_lines.push(1, "after_pem_line_cap\n"),
        vec!["after_pem_line_cap\n"]
    );

    // 2. SuppressState::Pem 字节上限 + 跨分片 CRLF 尾随 `\n` 补记 1 字节。
    let mut pem_bytes: LineRedactor<u8> = LineRedactor::new();
    assert!(
        pem_bytes
            .push(2, "-----BEGIN RSA PRIVATE KEY-----\n")
            .is_empty()
    );
    let pad_len = PEM_MAX_SUPPRESS_BYTES - 2;
    assert!(
        pem_bytes
            .push(2, &format!("{}\r", "k".repeat(pad_len)))
            .is_empty(),
        "尚差 1 字节换行未达字节上限，此时不得提前退出抑制"
    );
    assert_eq!(
        pem_bytes.push(2, "\nafter_pem_byte_cap\n"),
        vec!["[REDACTED]\n", "after_pem_byte_cap\n"],
        "跨分片 CRLF 的尾随 \\n 必须补记 1 字节并精确触发字节上限收敛"
    );

    // 3. SuppressState::Pem 内超长行静默计入抑制上限（不输出 OVERLONG 占位行），满额后收敛。
    let mut pem_overlong: LineRedactor<u8> = LineRedactor::new();
    assert!(
        pem_overlong
            .push(3, "-----BEGIN OPENSSH PRIVATE KEY-----\n")
            .is_empty()
    );
    let over_chunk = format!("{}\n", "z".repeat(MAX_STREAM_LINE_BYTES + 64));
    let mut over_emitted = Vec::new();
    let rounds = PEM_MAX_SUPPRESS_BYTES.div_ceil(over_chunk.len());
    for _ in 0..rounds {
        over_emitted.extend(pem_overlong.push(3, &over_chunk));
    }
    assert_eq!(over_emitted, vec!["[REDACTED]\n"]);
    assert_eq!(
        pem_overlong.push(3, "recovered_overlong_pem\n"),
        vec!["recovered_overlong_pem\n"]
    );
}

#[test]
fn pem_prefixes_chained_end_begin_and_tail_reopen_never_leak() {
    let mut redactor: LineRedactor<u8> = LineRedactor::new();

    // 1. 行首带非空前缀且同行含内联 PEM + 行尾未闭合 BEGIN，随后 END 行尾紧接新 BEGIN 串联。
    let first_line = concat!(
        "prefix_ctx -----BEGIN PRIVATE KEY-----K0-----END PRIVATE KEY----- ",
        "-----BEGIN PRIVATE KEY-----\n"
    );
    let out_first = redactor.push(1, first_line);
    assert_eq!(out_first.len(), 1);
    assert!(out_first[0].starts_with("prefix_ctx "));
    assert!(!out_first[0].contains("K0"));

    assert!(redactor.push(1, "K1_secret_body\n").is_empty());
    assert_eq!(
        redactor.push(1, "-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----\n"),
        vec!["[REDACTED]\n"]
    );
    assert!(redactor.push(1, "K2_chained_secret\n").is_empty());

    // 2. END 之后行尾再开启未闭合敏感引号（transition_from_tail 二次转换）。
    assert_eq!(
        redactor.push(1, "-----END PRIVATE KEY-----api_key=\"tail_secret_open\n"),
        vec!["[REDACTED]\n"]
    );
    assert!(redactor.push(1, "tail_secret_line2\n").is_empty());
    assert_eq!(
        redactor.push(1, "tail_secret_end\"\n"),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(
        redactor.push(1, "after_chain=ok\n"),
        vec!["after_chain=ok\n"]
    );
}

#[test]
fn escaped_double_quote_and_inline_reopen_suppress_multiline_secrets() {
    let mut redactor: LineRedactor<u8> = LineRedactor::new();

    // 1. SecretQuote::EscapedDouble（日志转义引号 `\"key\": \"...`）跨行闭合、防窃取与后续恢复。
    assert!(
        redactor
            .push(1, concat!(r#"\"password\": \"esc_line1"#, "\n"))
            .is_empty()
    );
    assert!(redactor.push(1, "esc_line2\n").is_empty());
    assert_eq!(
        redactor.push(1, concat!(r#"esc_end\"}"#, "\n")),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(redactor.push(1, "{\"ok\":true}\n"), vec!["{\"ok\":true}\n"]);

    // EscapedDouble 防窃取：第二行开启新 \"api_key\": \" 时先收口前值并重扫新值。
    assert!(
        redactor
            .push(1, concat!(r#"\"token\": \"open1"#, "\n"))
            .is_empty()
    );
    assert_eq!(
        redactor.push(1, concat!(r#"\"api_key\": \"open2"#, "\n")),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(
        redactor.push(1, concat!(r#"close2\"}"#, "\n")),
        vec!["[REDACTED]\n"]
    );
    assert_eq!(redactor.push(1, "esc_recovered\n"), vec!["esc_recovered\n"]);

    // 2. Quoted 闭合后同行末尾再开新未闭合敏感引号（transition_from_tail 覆盖）。
    assert!(redactor.push(2, "token=\"part1\n").is_empty());
    assert_eq!(
        redactor.push(2, "part2\" api_key=\"reopened_open\n"),
        vec!["[REDACTED]\n"]
    );
    assert!(redactor.push(2, "reopened_body\n").is_empty());
    assert_eq!(redactor.push(2, "reopened_close\"\n"), vec!["[REDACTED]\n"]);
    assert_eq!(
        redactor.push(2, "after_reopen=ok\n"),
        vec!["after_reopen=ok\n"]
    );
}
