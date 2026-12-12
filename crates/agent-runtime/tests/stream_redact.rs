//! T-034（ADR-0015 第 5 节）宿主行级脱敏单测、字节切分性质测试与敏感键表单一来源结构守卫。

use std::path::Path;

use agent_core::ToolOutputChannel;
use agent_runtime::{
    MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER, finish_tool_output_redactor,
    new_tool_output_line_redactor,
};
use security_redact::{PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, redact_text};

fn collect_lines(chunks: &[&str]) -> Vec<String> {
    let mut redactor = new_tool_output_line_redactor();
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend(redactor.push(("tu-1".to_owned(), ToolOutputChannel::Stdout), chunk));
    }
    out
}

fn concat_stream(input: &str, split_at: usize) -> String {
    let mut redactor = new_tool_output_line_redactor();
    let mut out = String::new();
    let (left, right) = input.split_at(split_at);
    for line in redactor.push(("tu-prop".to_owned(), ToolOutputChannel::Stdout), left) {
        out.push_str(&line);
    }
    for line in redactor.push(("tu-prop".to_owned(), ToolOutputChannel::Stdout), right) {
        out.push_str(&line);
    }
    out
}

#[test]
fn buffers_incomplete_lines_and_handles_crlf_and_standalone_cr() {
    assert_eq!(collect_lines(&["a\nb", "c\n"]), vec!["a\n", "bc\n"]);

    // \r\n 完整到达与跨分片拆在 \r / \n 之间产出完全一致，且不产生多余空行。
    assert_eq!(collect_lines(&["a\r\nb\r\n"]), vec!["a\n", "b\n"]);
    assert_eq!(collect_lines(&["a\r", "\nb\r", "\n"]), vec!["a\n", "b\n"]);

    // 单独的 \r 视为行结束。
    assert_eq!(
        collect_lines(&["progress 10%\rprogress 20%\r"]),
        vec!["progress 10%\n", "progress 20%\n"]
    );
    assert_eq!(
        collect_lines(&["step1\r", "step2\n"]),
        vec!["step1\n", "step2\n"]
    );
}

#[test]
fn redacts_secrets_split_across_chunks() {
    let lines = collect_lines(&["export API_", "KEY=sk-ant-api03-SPLITSECRET999\n"]);
    assert_eq!(lines.len(), 1);
    assert!(!lines[0].contains("SPLITSECRET999"), "{lines:?}");
    assert!(!lines[0].contains("sk-ant-"), "{lines:?}");
    assert!(lines[0].contains("[REDACTED]"), "{lines:?}");

    let auth = collect_lines(&["Authorization: Bea", "rer tok_cross_chunk_888\n"]);
    assert_eq!(auth, vec!["Authorization: Bearer [REDACTED]\n"]);
    assert!(!auth[0].contains("tok_cross_chunk_888"), "{auth:?}");
    let bearer = collect_lines(&["Bea", "rer tok_standalone_777\n"]);
    assert_eq!(bearer, vec!["Bearer [REDACTED]\n"]);
}

#[test]
fn bare_pem_collapses_into_single_redacted_line_across_any_split() {
    let pem = concat!(
        "-----BEGIN PRIVATE KEY-----\n",
        "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC1\n",
        "FAKE_PEM_BODY_LINE_2_SECRET_DATA\n",
        "FAKE_PEM_BODY_LINE_3_SECRET_DATA\n",
        "-----END PRIVATE KEY-----\n"
    );
    for (idx, _) in pem.char_indices() {
        let streamed = concat_stream(pem, idx);
        assert_eq!(streamed, "[REDACTED]\n", "切分位置 {idx} 应合并为单行");
        assert!(!streamed.contains("FAKE_PEM_BODY"));
        assert!(!streamed.contains("MIIEvQIBADAN"));
    }
    assert_eq!(redact_text(pem), "[REDACTED]\n");
}

#[test]
fn key_prefixed_pem_and_multiline_quoted_values_never_leak_body() {
    // 1. cat .env 中的 PRIVATE_KEY="-----BEGIN RSA PRIVATE KEY-----"
    let env_pem = concat!(
        "PRIVATE_KEY=\"-----BEGIN RSA PRIVATE KEY-----\n",
        "MIIE_ENV_PEM_BODY_LINE_ONE\n",
        "MIIE_ENV_PEM_BODY_LINE_TWO\n",
        "-----END RSA PRIVATE KEY-----\"\n",
        "APP_ENV=prod\n"
    );
    for (idx, _) in env_pem.char_indices() {
        let streamed = concat_stream(env_pem, idx);
        assert!(
            !streamed.contains("MIIE_ENV_PEM_BODY"),
            "切分 {idx}: {streamed}"
        );
        assert!(streamed.contains("[REDACTED]"), "切分 {idx}: {streamed}");
        assert!(
            streamed.contains("APP_ENV=prod\n"),
            "切分 {idx}: {streamed}"
        );
    }

    // 2. 多行引号值 password="abc\ndef"\n
    let multiline_quote = "password=\"abc_secret_part1\ndef_secret_part2\"\nafter=ok\n";
    for (idx, _) in multiline_quote.char_indices() {
        let streamed = concat_stream(multiline_quote, idx);
        assert!(
            !streamed.contains("abc_secret_part1"),
            "切分 {idx}: {streamed}"
        );
        assert!(
            !streamed.contains("def_secret_part2"),
            "切分 {idx}: {streamed}"
        );
        assert!(streamed.contains("[REDACTED]\n"), "切分 {idx}: {streamed}");
        assert!(streamed.ends_with("after=ok\n"), "切分 {idx}: {streamed}");
    }

    // 3. 单行闭合旧引号后同行再开未闭合新敏感引号，续行同样抑制。
    let chained = "password=\"s1_a\ns1_b\" secret=\"s2_a\ns2_b\"\ndone=1\n";
    let chained_out = concat_stream(chained, 10);
    for secret in ["s1_a", "s1_b", "s2_a", "s2_b"] {
        assert!(!chained_out.contains(secret), "{chained_out}");
    }
    assert!(chained_out.ends_with("done=1\n"), "{chained_out}");
}

#[test]
fn single_line_json_escaped_pem_does_not_suppress_following_line() {
    let text = concat!(
        "\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIE_JSON_INLINE_SECRET\\n-----END PRIVATE KEY-----\\n\",\n",
        "\"client_email\": \"a@b.c\"\n"
    );
    let streamed = concat_stream(text, 25);
    assert!(!streamed.contains("MIIE_JSON_INLINE_SECRET"), "{streamed}");
    assert!(
        streamed.contains("\"private_key\": \"[REDACTED]\""),
        "{streamed}"
    );
    assert!(
        streamed.contains("\"client_email\": \"a@b.c\"\n"),
        "{streamed}"
    );
}

#[test]
fn pem_line_and_byte_caps_and_distant_end_match_whole_text_redact() {
    // 1. BEGIN 无 END + 420 行普通文本（末行 done）：前 400 行被抑制，第 401..=420 行照常下发。
    let mut no_end = String::from("head\n-----BEGIN PRIVATE KEY-----\n");
    for i in 1..=419 {
        no_end.push_str(&format!("plain-{i}\n"));
    }
    no_end.push_str("done\n");
    let streamed = concat_stream(&no_end, 40);
    let whole = redact_text(&no_end);
    assert_eq!(
        streamed, whole,
        "无 END 触达 400 行上限时实时与全文替换行范围必须完全一致"
    );
    assert!(!streamed.contains(&format!("plain-{PEM_MAX_SUPPRESS_LINES}\n")));
    assert!(streamed.contains("plain-401\n"));
    assert!(streamed.ends_with("plain-419\ndone\n"));

    // 2. 约 110 行 PGP PRIVATE KEY BLOCK（低于 400 行与 32 KiB 上限）
    let mut pgp = String::from("start\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n");
    for i in 0..108 {
        pgp.push_str(&format!(
            "lQOYBFPGPSTREAMBODY{i:03}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"
        ));
    }
    pgp.push_str("-----END PGP PRIVATE KEY BLOCK-----\nafter_pgp\n");
    let pgp_streamed = concat_stream(&pgp, pgp.len() / 2);
    let pgp_whole = redact_text(&pgp);
    assert_eq!(pgp_streamed, "start\n[REDACTED]\nafter_pgp\n");
    assert_eq!(pgp_streamed, pgp_whole);
    assert!(!pgp_streamed.contains("PGPSTREAMBODY"));
    assert!(!pgp_streamed.contains("END PGP"));

    // 3. 残缺 BEGIN 后 1000 行才出现无关 END：两边都只替换 BEGIN 后 400 行，之后照常显示。
    let mut distant = String::from("-----BEGIN PRIVATE KEY-----\n");
    for i in 1..=1000 {
        distant.push_str(&format!("gap-{i}\n"));
    }
    distant.push_str("-----END PRIVATE KEY-----\ntail\n");
    let distant_streamed = concat_stream(&distant, 128);
    let distant_whole = redact_text(&distant);
    assert_eq!(distant_streamed, distant_whole);
    assert!(!distant_streamed.contains("gap-400\n"));
    assert!(distant_streamed.contains("gap-401\n"));
    assert!(distant_streamed.contains("-----END PRIVATE KEY-----\ntail\n"));

    // 4. 32 KiB 字节上限：8 行 × 4096 字节 = 32 KiB，第 9、10 行照常下发且与全文一致。
    let mut byte_capped = String::from("-----BEGIN PRIVATE KEY-----\n");
    let chunk = format!("{}\n", "Z".repeat(4095));
    assert_eq!(chunk.len() * 8, PEM_MAX_SUPPRESS_BYTES);
    for _ in 0..8 {
        byte_capped.push_str(&chunk);
    }
    byte_capped.push_str("after-byte-cap-1\nafter-byte-cap-2\n");
    let byte_streamed = concat_stream(&byte_capped, 5000);
    let byte_whole = redact_text(&byte_capped);
    assert_eq!(
        byte_streamed,
        "[REDACTED]\nafter-byte-cap-1\nafter-byte-cap-2\n"
    );
    assert_eq!(byte_streamed, byte_whole);
}

#[test]
fn prefixed_pem_variants_redact_body_and_match_whole_text_line_range() {
    let cases = [
        (
            "line_numbered",
            concat!(
                "1| header\n",
                "2| -----BEGIN RSA PRIVATE KEY-----\n",
                "3| MIIE_LN_SECRET_BODY_001\n",
                "4| -----END RSA PRIVATE KEY-----\n",
                "5| tail_after_ln\n"
            ),
            "MIIE_LN_SECRET_BODY_001",
            "5| tail_after_ln\n",
        ),
        (
            "yaml_indented",
            concat!(
                "tls_key: |\n",
                "  -----BEGIN PRIVATE KEY-----\n",
                "  MIIE_YAML_SECRET_BODY_002\n",
                "  -----END PRIVATE KEY-----\n",
                "service: ok\n"
            ),
            "MIIE_YAML_SECRET_BODY_002",
            "service: ok\n",
        ),
        (
            "git_diff",
            concat!(
                " context_before\n",
                "+-----BEGIN EC PRIVATE KEY-----\n",
                "+MHcCAQEE_DIFF_SECRET_BODY_003\n",
                "+-----END EC PRIVATE KEY-----\n",
                "-kept_line\n"
            ),
            "MHcCAQEE_DIFF_SECRET_BODY_003",
            "-kept_line\n",
        ),
    ];

    for (name, sample, secret_body, after_line) in cases {
        let whole = redact_text(sample);
        assert!(
            !whole.contains(secret_body),
            "{name} 全文脱敏泄露正文：{whole}"
        );
        assert!(
            whole.ends_with(after_line),
            "{name} 全文脱敏破坏后续行：{whole}"
        );

        let streamed = concat_stream(sample, sample.len() / 2);
        assert!(
            !streamed.contains(secret_body),
            "{name} 行缓冲脱敏泄露正文：{streamed}"
        );
        assert!(
            streamed.contains("[REDACTED]"),
            "{name} 缺少脱敏占位：{streamed}"
        );
        assert!(
            streamed.ends_with(after_line),
            "{name} 后续行范围与全文不一致：{streamed}"
        );
    }
}

#[test]
fn overlong_line_over_8kib_emits_placeholder_once_and_resumes_after_newline() {
    let mut redactor = new_tool_output_line_redactor();
    let part1 = "a".repeat(5000);
    let part2 = "b".repeat(5000); // 合计 10000 > 8192
    assert!(
        redactor
            .push(("tu-1".to_owned(), ToolOutputChannel::Stdout), &part1)
            .is_empty()
    );
    let emitted = redactor.push(("tu-1".to_owned(), ToolOutputChannel::Stdout), &part2);
    assert_eq!(emitted, vec![OVERLONG_LINE_PLACEHOLDER]);

    // 仍在丢弃同一过长行：未遇换行不再重复发占位，也不发原文。
    assert!(
        redactor
            .push(
                ("tu-1".to_owned(), ToolOutputChannel::Stdout),
                "still-overlong"
            )
            .is_empty()
    );
    // 遇换行恢复正常。
    let resumed = redactor.push(
        ("tu-1".to_owned(), ToolOutputChannel::Stdout),
        "end-of-long\nrecovered\n",
    );
    assert_eq!(resumed, vec!["recovered\n"]);

    // 单分片内直接超过 8 KiB 且带换行：行为一致。
    let exact_max = format!("{}\n", "x".repeat(MAX_STREAM_LINE_BYTES));
    assert_eq!(
        redactor.push(("tu-2".to_owned(), ToolOutputChannel::Stdout), &exact_max),
        vec![exact_max]
    );
    let over_one = format!("{}\nok\n", "x".repeat(MAX_STREAM_LINE_BYTES + 1));
    assert_eq!(
        redactor.push(("tu-2".to_owned(), ToolOutputChannel::Stdout), &over_one),
        vec![OVERLONG_LINE_PLACEHOLDER, "ok\n"]
    );
}

#[test]
fn interleaves_channels_independently_and_drops_partial_tails_on_finish_and_clear() {
    let mut redactor = new_tool_output_line_redactor();
    assert!(
        redactor
            .push(("tu-1".to_owned(), ToolOutputChannel::Stdout), "out-1 ")
            .is_empty()
    );
    assert!(
        redactor
            .push(("tu-1".to_owned(), ToolOutputChannel::Stderr), "err-1 ")
            .is_empty()
    );
    assert_eq!(
        redactor.push(
            ("tu-1".to_owned(), ToolOutputChannel::Stdout),
            "done\ntail-out"
        ),
        vec!["out-1 done\n"]
    );
    assert_eq!(
        redactor.push(
            ("tu-1".to_owned(), ToolOutputChannel::Stderr),
            "done\ntail-err"
        ),
        vec!["err-1 done\n"]
    );

    // 结束调用时残行 tail-out / tail-err 被丢弃，不会污染后续同 ID 或新调用。
    finish_tool_output_redactor(&mut redactor, "tu-1");
    assert_eq!(
        redactor.push(("tu-1".to_owned(), ToolOutputChannel::Stdout), "fresh\n"),
        vec!["fresh\n"]
    );

    // clear_all 清空运行内全部工具缓冲与抑制态。
    assert!(
        redactor
            .push(
                ("tu-2".to_owned(), ToolOutputChannel::Stdout),
                "-----BEGIN PRIVATE KEY-----\n"
            )
            .is_empty()
    );
    redactor.clear_all();
    assert_eq!(
        redactor.push(
            ("tu-2".to_owned(), ToolOutputChannel::Stdout),
            "plain-after-clear\n"
        ),
        vec!["plain-after-clear\n"]
    );
}

/// 性质测试（ADR-0015 第 5 节 / T-034 A1）：
struct RedactionCorpusCase {
    name: &'static str,
    text: String,
    secrets: Vec<&'static str>,
    absolute_pem_bodies: Vec<&'static str>,
    expected_preserved_tail: Option<&'static str>,
}

fn build_pgp_110_line_corpus() -> String {
    let mut pgp_block = String::from("export_start\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n");
    for i in 0..108 {
        pgp_block.push_str(&format!(
            "lQOYBFPROP_PGP_BODY_{i:03}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"
        ));
    }
    pgp_block.push_str("-----END PGP PRIVATE KEY BLOCK-----\npgp_preserved_tail\n");
    pgp_block
}

fn build_distant_end_pem_corpus() -> String {
    let mut distant_end = String::from("pre_line\n-----BEGIN PRIVATE KEY-----\n");
    for i in 1..=400 {
        distant_end.push_str(&format!("suppressed_body_{i}\n"));
    }
    for i in 401..=450 {
        distant_end.push_str(&format!("kept_after_cap_{i}\n"));
    }
    distant_end.push_str("-----END PRIVATE KEY-----\ndistant_preserved_tail\n");
    distant_end
}

fn assert_redaction_corpus_case(case: &RedactionCorpusCase) {
    let whole = redact_text(&case.text);
    for body in &case.absolute_pem_bodies {
        assert!(
            !whole.contains(body),
            "[{}] 绝对断言失败：redact_text 全文仍泄露私钥正文 `{body}`",
            case.name
        );
    }
    if let Some(tail) = case.expected_preserved_tail {
        assert!(
            whole.contains(tail),
            "[{}] redact_text 未保留预期上限外尾部 `{tail}`",
            case.name
        );
    }

    // 对超长语料（> 1 KiB）抽样全覆盖首尾边界与关键切点，其余语料穷举每个 UTF-8 字符边界。
    let all_boundaries: Vec<usize> = case
        .text
        .char_indices()
        .map(|(idx, _)| idx)
        .chain(std::iter::once(case.text.len()))
        .collect();
    let boundaries: Vec<usize> = if case.text.len() <= 1024 {
        all_boundaries
    } else {
        let step = (all_boundaries.len() / 200).max(1);
        all_boundaries.into_iter().step_by(step).collect()
    };

    for split_at in boundaries {
        let streamed = concat_stream(&case.text, split_at);
        for secret in &case.secrets {
            if !whole.contains(secret) {
                assert!(
                    !streamed.contains(secret),
                    "[{}] split_at={split_at} 泄露了 redact_text 已移除的秘密 `{secret}`：{streamed}",
                    case.name
                );
            }
        }
        for body in &case.absolute_pem_bodies {
            assert!(
                !streamed.contains(body),
                "[{}] split_at={split_at} 绝对断言失败：行缓冲输出泄露私钥正文 `{body}`",
                case.name
            );
        }
        if let Some(tail) = case.expected_preserved_tail {
            assert!(
                streamed.contains(tail),
                "[{}] split_at={split_at} 行缓冲未保留与 redact_text 一致的尾部 `{tail}`",
                case.name
            );
        }
        if case.name == "truncated_begin_with_distant_end" {
            assert_eq!(
                streamed, whole,
                "残缺 BEGIN + 远端无关 END 时，实时与全文替换行范围必须逐行相等（split_at={split_at}）"
            );
        }
    }
}

/// 任一行内密钥或多行引号敏感样本按每个合法 UTF-8 字节边界切分，行缓冲脱敏不弱于 `redact_text(全文)`。
#[test]
fn line_redaction_is_never_weaker_than_whole_text_for_inline_and_quoted_secrets() {
    let corpus = [
        RedactionCorpusCase {
            name: "inline_prefixed_and_kv",
            text: concat!(
                "export ANTHROPIC_API_KEY=sk-ant-api03-PropSecret111\n",
                "ghp_PropGithubToken222 AIzaSyPropGoogle333 AKIA444455556666\n",
                "Authorization: Bearer PropBearer777\n",
                "url=https://alice:PropUrlPass888@api.example.com/v1?token=PropQuery999\n"
            )
            .to_owned(),
            secrets: vec![
                "PropSecret111",
                "PropGithubToken222",
                "PropGoogle333",
                "AKIA444455556666",
                "PropBearer777",
                "PropUrlPass888",
                "PropQuery999",
            ],
            absolute_pem_bodies: vec![],
            expected_preserved_tail: None,
        },
        RedactionCorpusCase {
            name: "multiline_quoted_secret",
            text: "password=\"PropQuoteLine1\nPropQuoteLine2\"\nvisible_tail\n".to_owned(),
            secrets: vec!["PropQuoteLine1", "PropQuoteLine2"],
            absolute_pem_bodies: vec![],
            expected_preserved_tail: Some("visible_tail\n"),
        },
        RedactionCorpusCase {
            name: "escaped_multiline_quoted_secret",
            text: "raw: \\\"password\\\": \\\"PropEscLine1\nPropEscLine2\\\"\nafter_escaped_ok=1\n"
                .to_owned(),
            secrets: vec!["PropEscLine1", "PropEscLine2"],
            absolute_pem_bodies: vec![],
            expected_preserved_tail: Some("after_escaped_ok=1\n"),
        },
    ];
    for case in &corpus {
        assert_redaction_corpus_case(case);
    }
}

/// 私钥块语料（含行号/缩进/diff 前缀、110 行 PGP 块、残缺 BEGIN 与串联 PEM）按任意切分点验证绝对脱敏与尾部对齐。
#[test]
fn line_redaction_is_never_weaker_than_whole_text_for_pem_and_pgp_blocks() {
    let corpus = [
        RedactionCorpusCase {
            name: "bare_pem",
            text: concat!(
                "before_bare\n",
                "-----BEGIN PRIVATE KEY-----\n",
                "MIIEv_PROP_BARE_PEM_BODY_1\n",
                "MIIEv_PROP_BARE_PEM_BODY_2\n",
                "-----END PRIVATE KEY-----\n",
                "after_bare\n"
            )
            .to_owned(),
            secrets: vec!["MIIEv_PROP_BARE_PEM_BODY_1", "MIIEv_PROP_BARE_PEM_BODY_2"],
            absolute_pem_bodies: vec!["MIIEv_PROP_BARE_PEM_BODY_1", "MIIEv_PROP_BARE_PEM_BODY_2"],
            expected_preserved_tail: Some("after_bare\n"),
        },
        RedactionCorpusCase {
            name: "line_numbered_pem",
            text: concat!(
                "1| start\n",
                "2| -----BEGIN RSA PRIVATE KEY-----\n",
                "3| MIIEv_PROP_LN_PEM_BODY\n",
                "4| -----END RSA PRIVATE KEY-----\n",
                "5| end_ln\n"
            )
            .to_owned(),
            secrets: vec!["MIIEv_PROP_LN_PEM_BODY"],
            absolute_pem_bodies: vec!["MIIEv_PROP_LN_PEM_BODY"],
            expected_preserved_tail: Some("5| end_ln\n"),
        },
        RedactionCorpusCase {
            name: "yaml_indented_pem",
            text: concat!(
                "tls_key: |\n",
                "  -----BEGIN PRIVATE KEY-----\n",
                "  MIIEv_PROP_YAML_PEM_BODY\n",
                "  -----END PRIVATE KEY-----\n",
                "yaml_tail: ok\n"
            )
            .to_owned(),
            secrets: vec!["MIIEv_PROP_YAML_PEM_BODY"],
            absolute_pem_bodies: vec!["MIIEv_PROP_YAML_PEM_BODY"],
            expected_preserved_tail: Some("yaml_tail: ok\n"),
        },
        RedactionCorpusCase {
            name: "diff_prefixed_pem",
            text: concat!(
                " ctx\n",
                "+-----BEGIN EC PRIVATE KEY-----\n",
                "+MHcCAQEE_PROP_DIFF_PEM_BODY\n",
                "+-----END EC PRIVATE KEY-----\n",
                "-diff_tail\n"
            )
            .to_owned(),
            secrets: vec!["MHcCAQEE_PROP_DIFF_PEM_BODY"],
            absolute_pem_bodies: vec!["MHcCAQEE_PROP_DIFF_PEM_BODY"],
            expected_preserved_tail: Some("-diff_tail\n"),
        },
        RedactionCorpusCase {
            name: "pgp_110_lines",
            text: build_pgp_110_line_corpus(),
            secrets: vec![
                "PROP_PGP_BODY_000",
                "PROP_PGP_BODY_055",
                "PROP_PGP_BODY_107",
            ],
            absolute_pem_bodies: vec![
                "PROP_PGP_BODY_000",
                "PROP_PGP_BODY_055",
                "PROP_PGP_BODY_107",
            ],
            expected_preserved_tail: Some("pgp_preserved_tail\n"),
        },
        RedactionCorpusCase {
            name: "truncated_begin_with_distant_end",
            text: build_distant_end_pem_corpus(),
            secrets: vec!["suppressed_body_1", "suppressed_body_400"],
            absolute_pem_bodies: vec!["suppressed_body_1", "suppressed_body_400"],
            expected_preserved_tail: Some("kept_after_cap_401\n"),
        },
        RedactionCorpusCase {
            name: "chained_pem_sharing_end_begin_line",
            text: concat!(
                "-----BEGIN PRIVATE KEY-----\n",
                "MIIE_PROP_CHAINED_BODY_ONE\n",
                "-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----\n",
                "MIIE_PROP_CHAINED_BODY_TWO\n",
                "-----END PRIVATE KEY-----\n",
                "chained_tail_visible\n"
            )
            .to_owned(),
            secrets: vec!["MIIE_PROP_CHAINED_BODY_ONE", "MIIE_PROP_CHAINED_BODY_TWO"],
            absolute_pem_bodies: vec!["MIIE_PROP_CHAINED_BODY_ONE", "MIIE_PROP_CHAINED_BODY_TWO"],
            expected_preserved_tail: Some("chained_tail_visible\n"),
        },
        RedactionCorpusCase {
            name: "inline_pem_followed_by_unclosed_multiline_begin",
            text: concat!(
                "note -----BEGIN PRIVATE KEY-----\\nMIIE_PROP_INLINE_ONE\\n-----END PRIVATE KEY----- -----BEGIN PRIVATE KEY-----\n",
                "MIIE_PROP_AFTER_INLINE_BODY_TWO\n",
                "-----END PRIVATE KEY-----\n",
                "after_inline_tail_visible\n"
            )
            .to_owned(),
            secrets: vec!["MIIE_PROP_INLINE_ONE", "MIIE_PROP_AFTER_INLINE_BODY_TWO"],
            absolute_pem_bodies: vec!["MIIE_PROP_INLINE_ONE", "MIIE_PROP_AFTER_INLINE_BODY_TWO"],
            expected_preserved_tail: Some("after_inline_tail_visible\n"),
        },
    ];
    for case in &corpus {
        assert_redaction_corpus_case(case);
    }
}

/// 覆盖审查发现的 3 类高危边界：
/// 1) END 行尾紧跟新 BEGIN 或同行内联 PEM 后接跨行 BEGIN；
/// 2) 日志转义双引号（`\"`）多行敏感值闭合后恢复下发后续正常行；
/// 3) `\r\n` 跨分片切开时 32 KiB 字节上限计数与 `redact_text` 严格对齐。
#[test]
fn handles_chained_pem_escaped_multiline_quote_and_split_crlf_byte_cap() {
    // 1a. 两把私钥共享 `-----END ...----------BEGIN ...-----` 行，任意切分均不泄露第二把私钥正文。
    let chained = concat!(
        "-----BEGIN PRIVATE KEY-----\n",
        "MIIE_FIRST_KEY_SECRET\n",
        "-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----\n",
        "MIIE_SECOND_KEY_SECRET\n",
        "-----END PRIVATE KEY-----\n",
        "after_chained_keys\n"
    );
    let chained_whole = redact_text(chained);
    assert!(!chained_whole.contains("MIIE_FIRST_KEY_SECRET"));
    assert!(!chained_whole.contains("MIIE_SECOND_KEY_SECRET"));
    assert!(chained_whole.contains("after_chained_keys\n"));
    for (idx, _) in chained.char_indices() {
        let streamed = concat_stream(chained, idx);
        assert!(
            !streamed.contains("MIIE_FIRST_KEY_SECRET"),
            "split={idx} 泄露第一把私钥：{streamed}"
        );
        assert!(
            !streamed.contains("MIIE_SECOND_KEY_SECRET"),
            "split={idx} 泄露第二把私钥：{streamed}"
        );
        assert!(
            streamed.ends_with("after_chained_keys\n"),
            "split={idx} 未恢复后续行：{streamed}"
        );
    }

    // 1b. 同行先有完整内联 PEM，行尾又开启无 END 的跨行 PEM。
    let inline_plus_multiline = concat!(
        "note -----BEGIN PRIVATE KEY-----\\nMIIE_INLINE_BODY_1\\n-----END PRIVATE KEY----- -----BEGIN PRIVATE KEY-----\n",
        "MIIE_MULTILINE_BODY_2\n",
        "-----END PRIVATE KEY-----\n",
        "after_inline_plus_multi\n"
    );
    let inline_whole = redact_text(inline_plus_multiline);
    assert!(!inline_whole.contains("MIIE_INLINE_BODY_1"));
    assert!(!inline_whole.contains("MIIE_MULTILINE_BODY_2"));
    assert!(inline_whole.contains("after_inline_plus_multi\n"));
    for (idx, _) in inline_plus_multiline.char_indices() {
        let streamed = concat_stream(inline_plus_multiline, idx);
        assert!(
            !streamed.contains("MIIE_INLINE_BODY_1"),
            "split={idx} 泄露同行内联私钥：{streamed}"
        );
        assert!(
            !streamed.contains("MIIE_MULTILINE_BODY_2"),
            "split={idx} 泄露后续跨行私钥：{streamed}"
        );
        assert!(
            streamed.ends_with("after_inline_plus_multi\n"),
            "split={idx} 未恢复后续行：{streamed}"
        );
    }

    // 2. 转义双引号多行敏感值：第 2 行按 `\"` 正常闭合，不永久吞掉后续正常输出。
    let escaped_multi =
        "raw: \\\"password\\\": \\\"esc_secret_line1\nesc_secret_line2\\\"\nafter=ok\n";
    let escaped_whole = redact_text(escaped_multi);
    assert!(!escaped_whole.contains("esc_secret_line1"));
    assert!(!escaped_whole.contains("esc_secret_line2"));
    assert!(escaped_whole.contains("after=ok\n"));
    for (idx, _) in escaped_multi.char_indices() {
        let streamed = concat_stream(escaped_multi, idx);
        assert!(!streamed.contains("esc_secret_line1"));
        assert!(!streamed.contains("esc_secret_line2"));
        assert!(
            streamed.ends_with("after=ok\n"),
            "split={idx} 转义多行引号未闭合导致后续行丢失：{streamed}"
        );
    }

    // 2b. 连续两条未闭合/跨行引号凭据（含 Authorization: Bearer 与 KV）：任意切分均不得窃取第二行起引号泄露第三行正文。
    for (label, sample, secrets, tail) in [
        (
            "chained_bearer",
            "Authorization: Bearer \"b1_secret\nAuthorization: Bearer \"b2_part1\nb2_part2\"\nafter_b=ok\n",
            &["b1_secret", "b2_part1", "b2_part2"][..],
            "after_b=ok\n",
        ),
        (
            "chained_kv",
            "token=\"k1_secret\napi_key=\"k2_part1\nk2_part2\"\nafter_k=ok\n",
            &["k1_secret", "k2_part1", "k2_part2"][..],
            "after_k=ok\n",
        ),
    ] {
        let whole = redact_text(sample);
        for s in secrets {
            assert!(!whole.contains(s), "{label} redact_text 泄露 {s}: {whole}");
        }
        assert!(whole.ends_with(tail));
        for (idx, _) in sample.char_indices() {
            let streamed = concat_stream(sample, idx);
            for s in secrets {
                assert!(
                    !streamed.contains(s),
                    "{label} split={idx} 流式脱敏泄露 {s}：{streamed}"
                );
            }
            assert!(
                streamed.ends_with(tail),
                "{label} split={idx} 流式脱敏丢失尾行：{streamed}"
            );
        }
    }

    // 3. `\r\n` 换行且恰达 32 KiB 上限（8 * 4096 = 32768），在 BEGIN、中间行及第 8 行 `\r` 与 `\n` 之间切分均与 redact_text 一致。
    let mut crlf_cap = String::from("-----BEGIN PRIVATE KEY-----\r\n");
    let begin_cr_split = crlf_cap.len() - 1;
    let payload_line = format!("{}\r\n", "B".repeat(4094));
    assert_eq!(payload_line.len(), 4096);
    assert_eq!(payload_line.len() * 8, PEM_MAX_SUPPRESS_BYTES);
    let mut mid_cr_split = 0;
    for i in 0..8 {
        crlf_cap.push_str(&payload_line);
        if i == 3 {
            mid_cr_split = crlf_cap.len() - 1;
        }
    }
    let last_cr_split = crlf_cap.len() - 1;
    crlf_cap.push_str("after-cap\r\n");

    let crlf_whole = redact_text(&crlf_cap);
    assert_eq!(crlf_whole, "[REDACTED]\r\nafter-cap\r\n");
    for split_at in [
        0,
        begin_cr_split,
        mid_cr_split,
        last_cr_split,
        crlf_cap.len(),
    ] {
        let streamed = concat_stream(&crlf_cap, split_at);
        assert_eq!(
            streamed, "[REDACTED]\nafter-cap\n",
            "split_at={split_at} 跨分片 CRLF 32 KiB 上限计数必须与 redact_text 放行行完全一致"
        );
    }
}

/// 结构守护（T-034 A1c / T-045 / T-075 A4）：强制 `src-tauri/src/stream_redact.rs` 已删除，
/// `crates/agent-runtime/src/runtime/mod.rs` 以薄类型别名复用 `security_redact::LineRedactor`，
/// 且 `crates/security-redact/src/stream.rs` 复用 `unclosed_secret_quote`，两处均禁止复制敏感键字面量表。
#[test]
fn stream_redact_source_does_not_duplicate_sensitive_key_table() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let legacy_tauri_wrapper = manifest_dir.join("../../src-tauri/src/stream_redact.rs");
    assert!(
        !legacy_tauri_wrapper.exists(),
        "src-tauri/src/stream_redact.rs 应已删除，不得残留旧套壳文件"
    );

    let runtime_mod_path = manifest_dir.join("src/runtime/mod.rs");
    let runtime_source = std::fs::read_to_string(&runtime_mod_path)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", runtime_mod_path.display()));

    assert!(
        runtime_source.contains("security_redact") && runtime_source.contains("LineRedactor"),
        "crates/agent-runtime/src/runtime/mod.rs 必须直接复用 security_redact::LineRedactor"
    );
    assert!(
        !runtime_source.contains("storage_sqlite"),
        "crates/agent-runtime/src/runtime/mod.rs 不得引用 storage_sqlite"
    );

    let core_stream_path = manifest_dir.join("../security-redact/src/stream.rs");
    let core_stream = std::fs::read_to_string(&core_stream_path)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", core_stream_path.display()));
    assert!(
        core_stream.contains("unclosed_secret_quote"),
        "crates/security-redact/src/stream.rs 必须复用 unclosed_secret_quote"
    );

    for (label, source) in [
        ("crates/agent-runtime/src/runtime/mod.rs", runtime_source),
        ("crates/security-redact/src/stream.rs", core_stream),
    ] {
        let lower = source.to_ascii_lowercase();
        for forbidden_literal in [
            "\"password\"",
            "\"passwd\"",
            "\"client_secret\"",
            "\"client-secret\"",
            "\"api_key\"",
            "\"api-key\"",
            "\"apikey\"",
            "\"x-api-key\"",
            "\"auth_token\"",
            "\"access_token\"",
            "\"refresh_token\"",
            "\"session_token\"",
            "\"bearer_token\"",
            "\"private_key\"",
            "\"authorization\"",
        ] {
            assert!(
                !lower.contains(forbidden_literal),
                "{label} 不得复制敏感键字面量 `{forbidden_literal}`，请复用唯一敏感键表"
            );
        }
    }
}
