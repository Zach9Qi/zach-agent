//! `agent-runtime` 工具输出行级脱敏薄接线测试与敏感键表单一来源结构守卫。
//!
//! 通用 `LineRedactor` 分片切行、PEM 抑制与上限、`EscapedDouble` 引号与行尾重扫已在 `crates/security-redact/src/stream.rs` 底层单测全量覆盖；
//! 真实流式工具事件脱敏接线已在 `chat_bridge/tools.rs`、`terminal_orchestration.rs` 与 `agent_terminal_loop.rs` 覆盖。

use std::path::Path;

use agent_core::ToolOutputChannel;
use agent_runtime::{
    MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER, finish_tool_output_redactor,
    new_tool_output_line_redactor,
};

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

    // 透传自 security-redact 的超长行边界常量接线有效。
    let overlong = format!("{}\n", "x".repeat(MAX_STREAM_LINE_BYTES + 1));
    assert_eq!(
        redactor.push(("tu-2".to_owned(), ToolOutputChannel::Stdout), &overlong),
        vec![OVERLONG_LINE_PLACEHOLDER]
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
