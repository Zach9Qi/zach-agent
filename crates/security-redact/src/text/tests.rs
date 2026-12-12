#![cfg(test)]

use serde_json::{Value, json};

use super::{
    PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, REDACTED, SecretQuote, redact_json_value,
    redact_text_with_depth as redact_text, redact_url, unclosed_secret_quote,
};

#[test]
fn redacts_all_adr_sensitive_json_keys_case_and_separator_insensitively() {
    let mut val = json!({
        "api_key": "k1",
        "apikey": "k2",
        "API-KEY": "k3",
        "x-api-key": "k4",
        "X_API_KEY": "k5",
        "Authorization": "Bearer k6",
        "auth_token": "k7",
        "access-token": "k8",
        "refreshToken": "k9",
        "id_token": "k10",
        "secret": "k11",
        "client_secret": "k12",
        "password": "k13",
        "passwd": "k14",
        "private_key": "k15",
        "credential": {"nested": "k16"},
        "session_token": "k17",
        "bearer_token": "k18",
        "null_secret": null,
        "api_key_null_check": {"password": null, "count": 3},
        "arr": [{"secret": 12345}, {"safe": "ok"}],
        "token_count": 99
    });

    let changed = redact_json_value(&mut val, 0);
    assert!(changed);
    for key in [
        "api_key",
        "apikey",
        "API-KEY",
        "x-api-key",
        "X_API_KEY",
        "Authorization",
        "auth_token",
        "access-token",
        "refreshToken",
        "id_token",
        "secret",
        "client_secret",
        "password",
        "passwd",
        "private_key",
        "credential",
        "session_token",
        "bearer_token",
    ] {
        assert_eq!(
            val[key],
            Value::String(REDACTED.into()),
            "键 `{key}` 未脱敏"
        );
    }
    assert!(val["api_key_null_check"]["password"].is_null());
    assert_eq!(val["api_key_null_check"]["count"], 3);
    assert_eq!(val["arr"][0]["secret"], REDACTED);
    assert_eq!(val["arr"][1]["safe"], "ok");
    assert_eq!(val["token_count"], 99);
}

#[test]
fn redacts_inline_tokens_headers_params_and_preserves_utf8_and_non_secrets() {
    let raw = concat!(
        "sk-ant-api03-aaaa1111 ",
        "sk-proj-bbbb2222 ",
        "ghp_cccc3333 ",
        "gho_dddd4444 ",
        "AIzaSyeeee5555 ",
        "AKIAFFFF66667777 ",
        "Bearer gggg8888 ",
        "Authorization: Basic hhhh9999 ",
        "x-api-key: iiii0000 ",
        "authorization=jjjj1111 ",
        "--api-key=kkkk2222 ",
        "token=llll3333&secret=mmmm4444&password=nnnn5555&max_tokens=4096 ",
        "Bearer oooo6666中文尾巴 ",
        "task-12345678 dev@example.com"
    );
    let cleaned = redact_text(raw, 0);
    for secret in [
        "aaaa1111",
        "bbbb2222",
        "cccc3333",
        "dddd4444",
        "eeee5555",
        "AKIAFFFF66667777",
        "gggg8888",
        "hhhh9999",
        "iiii0000",
        "jjjj1111",
        "kkkk2222",
        "llll3333",
        "mmmm4444",
        "nnnn5555",
        "oooo6666",
    ] {
        assert!(!cleaned.contains(secret), "残留密钥 `{secret}`: {cleaned}");
    }
    assert!(
        cleaned.contains("max_tokens=4096"),
        "误伤 max_tokens: {cleaned}"
    );
    assert!(cleaned.contains("中文尾巴"), "吞掉紧邻中文: {cleaned}");
    assert!(
        cleaned.contains("task-12345678"),
        "误伤普通 task- 词: {cleaned}"
    );
    assert!(
        cleaned.contains("dev@example.com"),
        "误伤邮箱地址: {cleaned}"
    );

    // 幂等性：重复脱敏不改变结果。
    assert_eq!(redact_text(&cleaned, 0), cleaned);

    // 大量未闭合 `{` 仍线性结束并脱敏尾部凭据。
    let many_braces = format!("{} password=tail_pwd", "{".repeat(500));
    let braces_cleaned = redact_text(&many_braces, 0);
    assert!(!braces_cleaned.contains("tail_pwd"));
    assert!(braces_cleaned.ends_with("password=[REDACTED]"));
}

#[test]
fn redacts_custom_and_multi_part_authorization_schemes_consistently() {
    assert_eq!(
        redact_text(
            "curl -H 'Authorization: ApiKey prod_elastic_secret_99' https://es.internal",
            0
        ),
        "curl -H 'Authorization: [REDACTED]' https://es.internal"
    );
    assert_eq!(
        redact_text("Authorization: Bot MTk4NjIy.secret", 0),
        "Authorization: [REDACTED]"
    );
    assert_eq!(
        redact_text("Authorization: SSWS 00okta_secret_token -X GET", 0),
        "Authorization: [REDACTED] -X GET"
    );
    assert_eq!(
        redact_text(
            "Authorization: Digest username=\"alice\", realm=\"api\", response=\"secret_hash\"",
            0
        ),
        "Authorization: [REDACTED]"
    );
    assert_eq!(
        redact_text(
            "Authorization: AWS4-HMAC-SHA256 Credential=EXAMPLE/20261202/us-east-1/s3/aws4_request, SignedHeaders=host, Signature=deadbeef0123",
            0
        ),
        "Authorization: [REDACTED]"
    );
    assert_eq!(
        redact_text("Authorization: Bearer tok_keep_scheme", 0),
        "Authorization: Bearer [REDACTED]"
    );
    assert_eq!(
        redact_text("Authorization: \"ApiKey quoted_elastic_99\"", 0),
        "Authorization: \"[REDACTED]\""
    );
}

#[test]
fn redacts_multiline_pem_and_truncated_unclosed_quoted_values() {
    let pem = "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG\n-----END PRIVATE KEY-----\" ok=1";
    assert_eq!(redact_text(pem, 0), "private_key=\"[REDACTED]\" ok=1");

    let truncated_pem = "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG";
    assert_eq!(redact_text(truncated_pem, 0), "private_key=\"[REDACTED]");

    assert_eq!(
        redact_text("Bearer \"eyJ_truncated_secret", 0),
        "Bearer \"[REDACTED]"
    );
    assert_eq!(
        redact_text("api_key=\"truncated_key", 0),
        "api_key=\"[REDACTED]"
    );
    assert_eq!(
        redact_text("api_key=\"truncated_key\nnext=ok", 0),
        "api_key=\"[REDACTED]\nnext=ok"
    );
    assert_eq!(
        redact_text("api_key=\"truncated_key\nnext=\"keep_me\"", 0),
        "api_key=\"[REDACTED]\nnext=\"keep_me\""
    );
    assert_eq!(
        redact_text("secret=\"multi\nline_secret\" tail=1", 0),
        "secret=\"[REDACTED]\" tail=1"
    );
    // 首行未闭合引号紧接下一行带引号敏感键时，绝不窃取下一行起引号导致第二行密钥明文泄漏。
    assert_eq!(
        redact_text("Bearer \"trunc_1\n\"password\": \"secret_2\"", 0),
        "Bearer \"[REDACTED]\n\"password\": \"[REDACTED]\""
    );
    assert_eq!(
        redact_text("api_key=\"trunc_1\n{\"password\": \"secret_2", 0),
        "api_key=\"[REDACTED]\n{\"password\": \"[REDACTED]"
    );
    assert_eq!(
        redact_text(
            "raw1: \\\"api_key\\\": \\\"trunc_1\nraw2: \\\"password\\\": \\\"secret_2\\\"",
            0
        ),
        "raw1: \\\"api_key\\\": \\\"[REDACTED]\nraw2: \\\"password\\\": \\\"[REDACTED]\\\""
    );
    assert_eq!(
        redact_text(
            "private_key=\"-----BEGIN PRIVATE KEY-----\nMIIEv_PEM\n-----END PRIVATE KEY-----\n\"password\": \"after_pem_secret\"",
            0
        ),
        "private_key=\"[REDACTED]\n\"password\": \"[REDACTED]\""
    );
}

#[test]
fn redacts_escaped_json_logs_and_escaped_bearer_preserving_structure() {
    let escaped_log = r#"raw: \"api_key\": \"esc_secret_1\", \"authorization\": \"Bearer esc_secret_2\", \"url\": \"https://u:p@host/p?token=sec\" Bearer \"leaked_tok_123\" Bearer "quoted space tok""#;
    assert_eq!(
        redact_text(escaped_log, 0),
        r#"raw: \"api_key\": \"[REDACTED]\", \"authorization\": \"Bearer [REDACTED]\", \"url\": \"https://[REDACTED]@host/p?token=[REDACTED]\" Bearer \"[REDACTED]\" Bearer "[REDACTED]""#
    );

    let escaped_truncated = r#"Bearer \"trunc_esc_tok"#;
    assert_eq!(redact_text(escaped_truncated, 0), r#"Bearer \"[REDACTED]"#);
}

#[test]
fn redacts_url_userinfo_ipv6_and_sensitive_query_params_only() {
    let u1 = "https://alice:s3cr3t@api.example.com:8443/v1/img?token=tok1&api_key=ak2&width=800#access_token=frag3";
    assert_eq!(
        redact_url(u1),
        "https://[REDACTED]@api.example.com:8443/v1/img?token=[REDACTED]&api_key=[REDACTED]&width=800#access_token=[REDACTED]"
    );

    let clean = "https://cdn.example.com/photos/cat.png?width=640&format=webp#top";
    assert_eq!(redact_url(clean), clean);

    let ipv6_text = "fetched https://[::1]:8080/callback?accesstoken=secret_99&keep=1 and [https://u:p@[2001:db8::1]/img?token=t2]";
    assert_eq!(
        redact_text(ipv6_text, 0),
        "fetched https://[::1]:8080/callback?accesstoken=[REDACTED]&keep=1 and [https://[REDACTED]@[2001:db8::1]/img?token=[REDACTED]]"
    );
}

#[test]
fn redacts_sk_tokens_with_embedded_dots_and_preserves_trailing_period() {
    assert_eq!(
        redact_text("token sk-proj.secret123 failed.", 0),
        "token [REDACTED] failed."
    );
    assert_eq!(
        redact_text("bad key sk-ant-api03.v2.secret99.", 0),
        "bad key [REDACTED]."
    );
    assert_eq!(
        redact_text("see sk-123456. next sentence", 0),
        "see [REDACTED]. next sentence"
    );
    // 含内嵌点号但不含字母数字的片段不误伤。
    assert_eq!(redact_text("prefix sk-.... tail", 0), "prefix sk-.... tail");
}

#[test]
fn redacts_quoted_authorization_scheme_credentials_and_detects_unclosed() {
    assert_eq!(
        redact_text("Authorization: Bearer \"quoted_auth_bearer_89\"", 0),
        "Authorization: Bearer \"[REDACTED]\""
    );
    assert_eq!(
        redact_text("Authorization: Basic 'quoted_basic_90'", 0),
        "Authorization: Basic '[REDACTED]'"
    );
    assert_eq!(
        redact_text(r#"Authorization: Basic \"escaped_basic_91\""#, 0),
        r#"Authorization: Basic \"[REDACTED]\""#
    );
    assert_eq!(
        redact_text("Authorization: Token 'quoted_token_92'", 0),
        "Authorization: Token '[REDACTED]'"
    );
    // 未闭合单引号、双引号与转义双引号兜底分支（截断到行尾，不吞下一行正常键值）
    assert_eq!(
        redact_text("Authorization: Basic 'open_basic\nnext=ok", 0),
        "Authorization: Basic '[REDACTED]\nnext=ok"
    );
    assert_eq!(
        redact_text("Authorization: Token \"open_token\nnext=ok", 0),
        "Authorization: Token \"[REDACTED]\nnext=ok"
    );
    assert_eq!(
        redact_text(r#"Authorization: Basic \"open_escaped"#, 0),
        r#"Authorization: Basic \"[REDACTED]"#
    );
    assert_eq!(
        redact_text("Authorization: Basic \\\"open_escaped\nnext=ok", 0),
        "Authorization: Basic \\\"[REDACTED]\nnext=ok"
    );
    assert_eq!(
        unclosed_secret_quote("Authorization: Basic 'open_basic"),
        Some(SecretQuote::Plain('\''))
    );
    assert_eq!(
        unclosed_secret_quote(r#"Authorization: Basic \"open_escaped"#),
        Some(SecretQuote::EscapedDouble)
    );
    assert_eq!(
        unclosed_secret_quote("Authorization: Token \"open_token"),
        Some(SecretQuote::Plain('"'))
    );
}

#[test]
fn redacts_bare_inline_prefixed_and_pgp_pem_private_key_blocks() {
    // 1. 裸 PEM 私钥块（无敏感键前缀，如 cat ~/.ssh/id_rsa）
    let bare = concat!(
        "before\n",
        "-----BEGIN OPENSSH PRIVATE KEY-----\n",
        "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n",
        "QyNTUxOQAAACBfakeBodyLineTwoShouldNotAppear1234567890\n",
        "-----END OPENSSH PRIVATE KEY-----\n",
        "after\n"
    );
    let bare_clean = redact_text(bare, 0);
    assert_eq!(bare_clean, "before\n[REDACTED]\nafter\n");
    assert!(!bare_clean.contains("b3BlbnNzaC"));
    assert!(!bare_clean.contains("fakeBodyLineTwo"));

    // 2. 同行 JSON 转义 PEM（\n 为字面量）后接普通字段行
    let inline_json = concat!(
        "\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEv_INLINE_SECRET_BODY\\n-----END PRIVATE KEY-----\\n\",\n",
        "\"client_email\": \"a@b.c\"\n"
    );
    let inline_clean = redact_text(inline_json, 0);
    assert!(!inline_clean.contains("MIIEv_INLINE_SECRET_BODY"));
    assert!(inline_clean.contains("\"private_key\": \"[REDACTED]\""));
    assert!(inline_clean.contains("\"client_email\": \"a@b.c\""));

    // 2b. 无键前缀的同行裸转义 PEM 同样脱敏
    let bare_inline = "note -----BEGIN RSA PRIVATE KEY-----\\nBARE_INLINE_BODY\\n-----END RSA PRIVATE KEY----- tail";
    assert_eq!(redact_text(bare_inline, 0), "note [REDACTED] tail");

    // 3. 三种前缀变体：read 行号、YAML 缩进、git diff +/-
    let line_numbered = concat!(
        "1| header\n",
        "2| -----BEGIN RSA PRIVATE KEY-----\n",
        "3| MIIE_LINE_NUMBERED_BODY_SECRET\n",
        "4| -----END RSA PRIVATE KEY-----\n",
        "5| footer\n"
    );
    let ln_clean = redact_text(line_numbered, 0);
    assert!(!ln_clean.contains("MIIE_LINE_NUMBERED_BODY_SECRET"));
    assert!(ln_clean.contains("1| header\n2| [REDACTED]\n5| footer\n"));

    let yaml_indented = concat!(
        "tls_key: |\n",
        "  -----BEGIN PRIVATE KEY-----\n",
        "  MIIE_YAML_INDENTED_SECRET\n",
        "  -----END PRIVATE KEY-----\n",
        "next: ok\n"
    );
    let yaml_clean = redact_text(yaml_indented, 0);
    assert!(!yaml_clean.contains("MIIE_YAML_INDENTED_SECRET"));
    assert_eq!(yaml_clean, "tls_key: |\n  [REDACTED]\nnext: ok\n");

    let diff_prefixed = concat!(
        " context-before\n",
        "+-----BEGIN EC PRIVATE KEY-----\n",
        "+MHcCAQEE_DIFF_SECRET_LINE\n",
        "+-----END EC PRIVATE KEY-----\n",
        "-keep-deleted\n"
    );
    let diff_clean = redact_text(diff_prefixed, 0);
    assert!(!diff_clean.contains("MHcCAQEE_DIFF_SECRET_LINE"));
    assert_eq!(diff_clean, " context-before\n+[REDACTED]\n-keep-deleted\n");

    // 4. 约 110 行 PGP PRIVATE KEY BLOCK 整块替换（低于 400 行 / 32 KiB 上限）
    let mut pgp = String::from("export:\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n");
    for i in 0..108 {
        pgp.push_str(&format!(
            "lQOYBFPGPSECRETBODY{i:03}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n"
        ));
    }
    pgp.push_str("-----END PGP PRIVATE KEY BLOCK-----\nafter_pgp\n");
    let pgp_clean = redact_text(&pgp, 0);
    assert_eq!(pgp_clean, "export:\n[REDACTED]\nafter_pgp\n");
    assert!(!pgp_clean.contains("PGPSECRETBODY"));
    assert!(!pgp_clean.contains("END PGP"));
}

#[test]
fn bare_pem_respects_line_and_byte_caps_and_ignores_distant_end() {
    // 1. BEGIN 无 END 后接 420 行普通文本：BEGIN 后 400 行被抑制，第 401..=420 行（含 done）照常保留。
    let mut no_end = String::from("head\n-----BEGIN PRIVATE KEY-----\n");
    for i in 1..=419 {
        no_end.push_str(&format!("normal-line-{i}\n"));
    }
    no_end.push_str("done\n");
    let clean = redact_text(&no_end, 0);
    assert!(clean.starts_with("head\n[REDACTED]\nnormal-line-401\n"));
    assert!(!clean.contains("normal-line-1\n"));
    assert!(!clean.contains(&format!("normal-line-{PEM_MAX_SUPPRESS_LINES}\n")));
    assert!(clean.ends_with("normal-line-419\ndone\n"));

    // 2. 残缺 BEGIN 之后 1000 行才出现无关 END：不预读上限外 END，只替换前 400 行。
    let mut distant_end = String::from("-----BEGIN PRIVATE KEY-----\n");
    for i in 1..=1000 {
        distant_end.push_str(&format!("row-{i}\n"));
    }
    distant_end.push_str("-----END PRIVATE KEY-----\ntail\n");
    let distant_clean = redact_text(&distant_end, 0);
    assert!(!distant_clean.contains("row-400\n"));
    assert!(distant_clean.contains("row-401\n"));
    assert!(distant_clean.contains("row-1000\n"));
    assert!(distant_clean.contains("-----END PRIVATE KEY-----\ntail\n"));

    // 3. 32 KiB 字节上限：每行 4096 字节（含换行），8 行正好满 32 KiB，第 9、10 行照常保留。
    let mut byte_capped = String::from("-----BEGIN PRIVATE KEY-----\n");
    let chunk = format!("{}\n", "B".repeat(4095));
    assert_eq!(chunk.len(), 4096);
    assert_eq!(chunk.len() * 8, PEM_MAX_SUPPRESS_BYTES);
    for _ in 0..8 {
        byte_capped.push_str(&chunk);
    }
    byte_capped.push_str("line-after-32k-cap-1\nline-after-32k-cap-2\n");
    let byte_clean = redact_text(&byte_capped, 0);
    assert_eq!(
        byte_clean,
        "[REDACTED]\nline-after-32k-cap-1\nline-after-32k-cap-2\n"
    );

    // 4. 非私钥 PEM（如公钥证书）不触发裸 PEM 脱敏。
    let cert = "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END CERTIFICATE-----\n";
    assert_eq!(redact_text(cert, 0), cert);

    // 5. 两把 PEM 共享 `-----END ...----------BEGIN ...-----` 行，以及同行内联 PEM 后紧跟跨行 BEGIN：第二把私钥正文均不得泄露。
    let chained = concat!(
        "-----BEGIN PRIVATE KEY-----\n",
        "MIIE_FIRST_CHAINED_SECRET\n",
        "-----END PRIVATE KEY----------BEGIN PRIVATE KEY-----\n",
        "MIIE_SECOND_CHAINED_SECRET\n",
        "-----END PRIVATE KEY-----\n",
        "after_chained\n"
    );
    let chained_clean = redact_text(chained, 0);
    assert!(!chained_clean.contains("MIIE_FIRST_CHAINED_SECRET"));
    assert!(!chained_clean.contains("MIIE_SECOND_CHAINED_SECRET"));
    assert!(chained_clean.contains("[REDACTED]"));
    assert!(chained_clean.ends_with("after_chained\n"));

    let inline_then_multiline = concat!(
        "note -----BEGIN PRIVATE KEY-----\\nMIIE_INLINE_ONE\\n-----END PRIVATE KEY----- -----BEGIN PRIVATE KEY-----\n",
        "MIIE_MULTILINE_TWO_SECRET\n",
        "-----END PRIVATE KEY-----\n",
        "after_inline_multi\n"
    );
    let inline_multi_clean = redact_text(inline_then_multiline, 0);
    assert!(!inline_multi_clean.contains("MIIE_INLINE_ONE"));
    assert!(!inline_multi_clean.contains("MIIE_MULTILINE_TWO_SECRET"));
    assert!(inline_multi_clean.starts_with("note [REDACTED] "));
    assert!(inline_multi_clean.ends_with("after_inline_multi\n"));
}

#[test]
fn unclosed_secret_quote_matches_only_open_quoted_values_after_sensitive_keys() {
    // 正例：敏感键与 Bearer 后未闭合单/双引号与转义双引号。
    assert_eq!(
        unclosed_secret_quote("password=\"abc\n"),
        Some(SecretQuote::Plain('"'))
    );
    assert_eq!(
        unclosed_secret_quote("password='abc"),
        Some(SecretQuote::Plain('\''))
    );
    assert_eq!(
        unclosed_secret_quote("export API_KEY=\"part1\r\n"),
        Some(SecretQuote::Plain('"'))
    );
    assert_eq!(
        unclosed_secret_quote("\"client_secret\": \"line1"),
        Some(SecretQuote::Plain('"'))
    );
    assert_eq!(
        unclosed_secret_quote("Authorization: Bearer \"eyJabc"),
        Some(SecretQuote::Plain('"'))
    );
    assert_eq!(
        unclosed_secret_quote("password=\"escaped \\\" still_open"),
        Some(SecretQuote::Plain('"'))
    );
    assert_eq!(
        unclosed_secret_quote("api_key=\"ok\" secret='open"),
        Some(SecretQuote::Plain('\''))
    );
    assert_eq!(
        unclosed_secret_quote("raw: \\\"password\\\": \\\"open"),
        Some(SecretQuote::EscapedDouble)
    );
    assert_eq!(
        unclosed_secret_quote("Authorization: Bearer \\\"escaped_open"),
        Some(SecretQuote::EscapedDouble)
    );

    // 反例：已闭合引号、未加引号、同行 JSON 转义 PEM、非敏感键与复合词。
    assert_eq!(unclosed_secret_quote("password=\"closed\"\n"), None);
    assert_eq!(
        unclosed_secret_quote("password=\"escaped \\\" closed\""),
        None
    );
    assert_eq!(
        unclosed_secret_quote("raw: \\\"password\\\": \\\"closed\\\""),
        None
    );
    assert_eq!(unclosed_secret_quote("password=unquoted_value"), None);
    assert_eq!(unclosed_secret_quote("note=\"unclosed non secret"), None);
    assert_eq!(unclosed_secret_quote("max_tokens=\"unclosed"), None);
    assert_eq!(unclosed_secret_quote("my-token=\"unclosed"), None);
    assert_eq!(
        unclosed_secret_quote(
            "\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIE\\n-----END PRIVATE KEY-----\\n\","
        ),
        None
    );
}

#[test]
fn unclosed_bearer_quoted_header_does_not_steal_next_line_opening_quote() {
    let plain =
        "Authorization: Bearer \"secret_first_999\nAuthorization: Bearer \"secret_second_888\n";
    let clean = redact_text(plain, 0);
    assert!(
        !clean.contains("secret_first_999") && !clean.contains("secret_second_888"),
        "跨行未闭合 Bearer 双引号不得吞并下一行起引号泄露第二凭据: {clean:?}"
    );

    let single = "Authorization: Basic 'basic_one_111\nAuthorization: Token 'token_two_222\n";
    let clean_single = redact_text(single, 0);
    assert!(
        !clean_single.contains("basic_one_111") && !clean_single.contains("token_two_222"),
        "跨行未闭合 Basic/Token 单引号不得泄露第二凭据: {clean_single:?}"
    );

    let escaped = "Authorization: Bearer \\\"esc_one_333\nAuthorization: Bearer \\\"esc_two_444\n";
    let clean_escaped = redact_text(escaped, 0);
    assert!(
        !clean_escaped.contains("esc_one_333") && !clean_escaped.contains("esc_two_444"),
        "跨行未闭合转义引号 Bearer 不得泄露第二凭据: {clean_escaped:?}"
    );

    // 行尾反斜杠紧接换行不得屏蔽 crossed_newline，防窃取第二行起引号泄露明文。
    let trailing_bs_bearer =
        "Authorization: Bearer \"bs_secret_1\\\nAuthorization: Bearer \"bs_secret_2\n";
    let clean_bs_bearer = redact_text(trailing_bs_bearer, 0);
    assert!(
        !clean_bs_bearer.contains("bs_secret_1") && !clean_bs_bearer.contains("bs_secret_2"),
        "行尾反斜杠接换行的 Bearer 未闭合引号不得泄露第二凭据: {clean_bs_bearer:?}"
    );

    let trailing_bs_kv = "token=\"kv_secret_1\\\napi_key=\"kv_secret_2\n";
    let clean_bs_kv = redact_text(trailing_bs_kv, 0);
    assert!(
        !clean_bs_kv.contains("kv_secret_1") && !clean_bs_kv.contains("kv_secret_2"),
        "行尾反斜杠接换行的 KV 未闭合引号不得泄露第二凭据: {clean_bs_kv:?}"
    );
}

#[test]
fn unclosed_quoted_scan_is_bounded_and_linear_on_adversarial_logs() {
    use std::fmt::Write as _;

    // 构造大量未闭合单引号敏感键 + 尾部超大纯文本（无闭合单引号）：
    // 若未设扫描预算，每次命中都会扫描到 EOF，导致 O(k * n) 退化。
    let mut payload = String::with_capacity(260_000);
    for idx in 0..400 {
        let _ = writeln!(payload, "token='unclosed_secret_{idx}");
        payload.push_str("plain_log_line_without_single_quote_0123456789abcdef\n");
    }
    for _ in 0..3_000 {
        payload.push_str("tail_filler_line_without_any_quotes_0123456789abcdef0123456789\n");
    }

    let started = std::time::Instant::now();
    let clean = redact_text(&payload, 0);
    let elapsed = started.elapsed();

    assert!(
        !clean.contains("unclosed_secret_0") && !clean.contains("unclosed_secret_399"),
        "所有未闭合引号敏感值都必须脱敏"
    );
    assert!(
        clean.contains("tail_filler_line_without_any_quotes"),
        "普通尾行日志不应被误删"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "有界线性扫描应在 500ms 内完成，实际耗时: {elapsed:?}"
    );

    // 远距离误配保护：未闭合单引号后隔超上限行出现普通缩写 `don't`，不得跨界吞掉中间全部正常日志。
    let mut distant = String::from("token='unclosed_top_secret\n");
    for i in 0..450 {
        let _ = writeln!(distant, "normal_log_line_{i}");
    }
    distant.push_str("don't drop normal logs\n");
    let clean_distant = redact_text(&distant, 0);
    assert!(!clean_distant.contains("unclosed_top_secret"));
    assert!(
        clean_distant.contains("normal_log_line_0")
            && clean_distant.contains("normal_log_line_449"),
        "未闭合引号前向扫描必须受有界上限约束，不得吞噬后续 450 行普通日志"
    );

    // 跨行预算耗尽后，尾部正常单行闭合键值仍须精确脱敏且不得误抹同行后续正常字段。
    let mut exhausted = String::new();
    for i in 0..8 {
        let _ = writeln!(exhausted, "token='unclosed_burn_{i}");
        for _ in 0..60 {
            exhausted.push_str("filler_without_single_quote_0123456789abcdef0123456789abcdef\n");
        }
    }
    exhausted.push_str("token=\"tail_secret_val\" request_id=req_42 path=/health\n");
    let clean_exhausted = redact_text(&exhausted, 0);
    assert!(!clean_exhausted.contains("tail_secret_val"));
    assert!(
        clean_exhausted.contains("token=\"[REDACTED]\" request_id=req_42 path=/health"),
        "跨行扫描预算耗尽不得破坏单行闭合键值的精确边界: {:?}",
        clean_exhausted.lines().last()
    );
}

#[test]
fn redacts_cloud_signature_json_keys_and_keeps_sensitive_key_sets_in_sync() {
    use std::collections::BTreeSet;

    let mut val = json!({
        "x_amz_security_token": "aws_tok_1",
        "X-Amz-Security-Token": "aws_tok_2",
        "x_amz_credential": "aws_cred_1",
        "x-amz-credential": "aws_cred_2",
        "x_amz_signature": "aws_sig_1",
        "X-Amz-Signature": "aws_sig_2",
        "x_goog_credential": "gcp_cred_1",
        "X-Goog-Credential": "gcp_cred_2",
        "x_goog_signature": "gcp_sig_1",
        "x-goog-signature": "gcp_sig_2",
        "nested": {
            "headers": [
                {"X-Amz-Security-Token": "nested_tok"},
                {"x_goog_signature": "nested_sig"}
            ]
        },
        "safe_key": "keep_me"
    });

    assert!(redact_json_value(&mut val, 0));
    for key in [
        "x_amz_security_token",
        "X-Amz-Security-Token",
        "x_amz_credential",
        "x-amz-credential",
        "x_amz_signature",
        "X-Amz-Signature",
        "x_goog_credential",
        "X-Goog-Credential",
        "x_goog_signature",
        "x-goog-signature",
    ] {
        assert_eq!(
            val[key],
            Value::String(REDACTED.into()),
            "云签名 JSON 键 `{key}` 必须脱敏"
        );
    }
    assert_eq!(
        val["nested"]["headers"][0]["X-Amz-Security-Token"],
        REDACTED
    );
    assert_eq!(val["nested"]["headers"][1]["x_goog_signature"], REDACTED);
    assert_eq!(val["safe_key"], "keep_me");

    let embedded = redact_text(
        r#"payload={"X-Amz-Security-Token":"emb_tok","x_goog_credential":"emb_cred","ok":1}"#,
        0,
    );
    assert!(!embedded.contains("emb_tok") && !embedded.contains("emb_cred"));
    assert!(embedded.contains(REDACTED));

    // 键集同步断言：防 JSON / URL / 内联 KV 三处敏感键表再次漂移。
    for &key in super::json::SENSITIVE_JSON_KEYS {
        assert_eq!(
            super::normalize_key(key),
            key,
            "SENSITIVE_JSON_KEYS 项 `{key}` 须为已归一化小写无分隔符形态"
        );
    }
    for &key in super::url::SENSITIVE_URL_PARAM_KEYS {
        assert_eq!(
            super::normalize_key(key),
            key,
            "SENSITIVE_URL_PARAM_KEYS 项 `{key}` 须为已归一化小写无分隔符形态"
        );
    }

    let json_keys: BTreeSet<String> = super::json::SENSITIVE_JSON_KEYS
        .iter()
        .map(|k| super::normalize_key(k))
        .collect();
    let url_keys: BTreeSet<String> = super::url::SENSITIVE_URL_PARAM_KEYS
        .iter()
        .map(|k| super::normalize_key(k))
        .collect();
    let kv_keys: BTreeSet<String> = super::inline_kv::INLINE_KV_KEYS_LOWER
        .iter()
        .map(|k| super::normalize_key(k))
        .collect();

    assert_eq!(
        url_keys, kv_keys,
        "URL 敏感键集与内联 KV 敏感键集必须保持一致"
    );
    let mut expected_url_from_json = json_keys.clone();
    expected_url_from_json.insert("token".to_owned());
    assert_eq!(
        expected_url_from_json, url_keys,
        "JSON 敏感键集（除泛化 `token` 外）必须与 URL/KV 敏感键集保持同步"
    );
}
