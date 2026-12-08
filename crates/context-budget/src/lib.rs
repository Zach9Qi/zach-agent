#![forbid(unsafe_code)]
//! zach-agent 基础上下文预算插件（实现 `agent_core::Context` SPI）。
//!
//! 在不修改持久化存储历史的前提下，按模型上下文窗口对传给模型适配器的消息序列
//! 执行离线确定性 Token 估算、协议不变量预处理、两级裁剪（旧轮次 -> 末轮旧原子工具组）
//! 与 UTF-8 安全内容截断，保证三协议结构合法且工具调用配对完整。

mod budget;
mod estimate;
mod prune;
mod window;

use agent_core::{BoxFuture, Context, ContextInput, CoreError, PreparedContext};

pub use budget::{
    ContextBudgetConfig, DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_OUTPUT_RESERVE_TOKENS,
    DEFAULT_SAFETY_MARGIN_TOKENS, MAX_ALLOWED_RESERVE_PERCENT, compute_input_budget,
    effective_output_tokens,
};
pub use estimate::{
    BLOCK_OVERHEAD_TOKENS, IMAGE_TOKEN_ESTIMATE, MESSAGE_OVERHEAD_TOKENS, OPAQUE_OVERHEAD_TOKENS,
    REQUEST_OVERHEAD_TOKENS, SYSTEM_OVERHEAD_TOKENS, THINKING_OVERHEAD_TOKENS,
    TOOL_DEF_OVERHEAD_TOKENS, TOOL_RESULT_OVERHEAD_TOKENS, TOOL_USE_OVERHEAD_TOKENS,
    estimate_message_tokens, estimate_request_tokens, estimate_text_tokens,
};
pub use prune::{COMPACT_TRUNCATION_NOTICE, TRUNCATION_NOTICE};
pub use window::{DEFAULT_CONTEXT_WINDOW_TOKENS, resolve_model_context_window};

/// 实现 `agent_core::Context` SPI 的确定性上下文预算裁剪插件。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextBudgetPlugin {
    config: ContextBudgetConfig,
}

impl ContextBudgetPlugin {
    /// 使用指定预算配置构造插件实例。
    #[must_use]
    pub const fn new(config: ContextBudgetConfig) -> Self {
        Self { config }
    }

    /// 返回当前生效的预算配置引用。
    #[must_use]
    pub const fn config(&self) -> &ContextBudgetConfig {
        &self.config
    }

    /// 同步执行上下文准备与裁剪（供无异步场景与单测直接复用）。
    pub fn prepare_sync(&self, input: ContextInput) -> Result<PreparedContext, CoreError> {
        prune::prepare_context(&self.config, input)
    }
}

impl Context for ContextBudgetPlugin {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let result = self.prepare_sync(input);
        Box::pin(std::future::ready(result))
    }
}

#[cfg(test)]
mod manifest_tests {
    use std::path::Path;

    const FORBIDDEN_CRATES: &[&str] = &[
        "tauri",
        "wry",
        "tao",
        "tokio",
        "async-std",
        "smol",
        "async-io",
        "mio",
        "reqwest",
        "hyper",
        "ureq",
        "surf",
        "isahc",
        "awc",
        "h2",
        "rustls",
        "native-tls",
        "rusqlite",
        "libsqlite3-sys",
        "sqlx",
        "diesel",
        "sea-orm",
        "sled",
        "rocksdb",
        "keyring",
        "tiktoken-rs",
        "tokenizers",
    ];

    #[test]
    fn manifest_inherits_workspace_lints_and_stays_pure_offline() {
        let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let raw = std::fs::read_to_string(&manifest_path).expect("读取 Cargo.toml 失败");
        let doc: toml::Value = toml::from_str(&raw).expect("解析 Cargo.toml 失败");

        let inherits_lints = doc
            .get("lints")
            .and_then(|v| v.get("workspace"))
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        assert!(
            inherits_lints,
            "context-budget 必须声明 [lints] workspace = true"
        );

        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(table) = doc.get(section).and_then(toml::Value::as_table) {
                for dep_name in table.keys() {
                    let lower = dep_name.to_ascii_lowercase();
                    assert!(
                        !FORBIDDEN_CRATES
                            .iter()
                            .any(|bad| lower == *bad || lower.starts_with(&format!("{bad}-"))),
                        "context-budget 的 [{section}] 禁止引入外部重依赖或 I/O 依赖: {dep_name}"
                    );
                }
            }
        }
    }

    fn strip_comments_and_strings(src: &str) -> String {
        let bytes = src.as_bytes();
        let len = bytes.len();
        let mut out = String::with_capacity(len);
        let mut i = 0usize;
        let mut block_depth = 0usize;

        while i < len {
            if block_depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    block_depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    block_depth -= 1;
                    out.push_str("  ");
                    i += 2;
                } else if bytes[i] == b'\n' {
                    out.push('\n');
                    i += 1;
                } else {
                    out.push(' ');
                    i += 1;
                }
                continue;
            }
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                while i < len && bytes[i] != b'\n' {
                    out.push(' ');
                    i += 1;
                }
                continue;
            }
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth = 1;
                out.push_str("  ");
                i += 2;
                continue;
            }
            // 原始字符串 r"...", r#"..."#, br#"..."#
            if bytes[i] == b'r'
                && (i == 0
                    || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
                    || (bytes[i - 1] == b'b'
                        && (i == 1
                            || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_'))))
            {
                let mut hashes = 0usize;
                let mut j = i + 1;
                while j < len && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < len && bytes[j] == b'"' {
                    for _ in i..=j {
                        out.push(' ');
                    }
                    i = j + 1;
                    while i < len {
                        if bytes[i] == b'"'
                            && i + hashes < len
                            && bytes[i + 1..=i + hashes].iter().all(|&b| b == b'#')
                        {
                            for _ in 0..=hashes {
                                out.push(' ');
                            }
                            i += hashes + 1;
                            break;
                        }
                        out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                        i += 1;
                    }
                    continue;
                }
            }
            if bytes[i] == b'"' {
                out.push(' ');
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        out.push(' ');
                        out.push(if bytes[i + 1] == b'\n' { '\n' } else { ' ' });
                        i += 2;
                    } else if bytes[i] == b'"' {
                        out.push(' ');
                        i += 1;
                        break;
                    } else {
                        out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                        i += 1;
                    }
                }
                continue;
            }
            // 字符字面量（区分生命周期 'a，兼容多字节 UTF-8 与 \' 等转义字符）
            if bytes[i] == b'\'' && i + 1 < len {
                if bytes[i + 1] == b'\\' {
                    if i + 2 < len && bytes[i + 2] != b'\n' {
                        let mut j = i + 3;
                        while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
                            j += 1;
                        }
                        if j < len && bytes[j] == b'\'' {
                            for _ in i..=j {
                                out.push(' ');
                            }
                            i = j + 1;
                            continue;
                        }
                    }
                } else if let Some(ch) = src[i + 1..].chars().next() {
                    let close_idx = i + 1 + ch.len_utf8();
                    if close_idx < len && bytes[close_idx] == b'\'' {
                        for _ in i..=close_idx {
                            out.push(' ');
                        }
                        i = close_idx + 1;
                        continue;
                    }
                }
            }
            out.push(if bytes[i].is_ascii() {
                bytes[i] as char
            } else {
                ' '
            });
            i += 1;
        }
        out
    }

    fn is_cfg_test_attr(attr_body: &str) -> bool {
        let compact: String = attr_body.chars().filter(|c| !c.is_whitespace()).collect();
        compact == "cfg(test)"
    }

    fn skip_balanced_brackets(bytes: &[u8], start: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut i = start;
        while i < bytes.len() {
            if bytes[i] == b'[' {
                depth += 1;
            } else if bytes[i] == b']' {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            i += 1;
        }
        None
    }

    /// 仅屏蔽紧随 `#[cfg(test)]` 的单个语法项，不截断文件后续生产代码。
    fn mask_cfg_test_items(stripped: &str) -> String {
        let mut bytes = stripped.as_bytes().to_vec();
        let len = bytes.len();
        let mut i = 0usize;

        while i + 1 < len {
            if bytes[i] == b'#' && bytes[i + 1] == b'[' {
                let Some(attr_end) = skip_balanced_brackets(&bytes, i + 1) else {
                    break;
                };
                let inner = std::str::from_utf8(&bytes[i + 2..attr_end - 1]).unwrap_or("");
                if is_cfg_test_attr(inner) {
                    let item_start = i;
                    let mut pos = attr_end;
                    loop {
                        while pos < len && bytes[pos].is_ascii_whitespace() {
                            pos += 1;
                        }
                        if pos + 1 < len
                            && bytes[pos] == b'#'
                            && bytes[pos + 1] == b'['
                            && let Some(next_end) = skip_balanced_brackets(&bytes, pos + 1)
                        {
                            pos = next_end;
                            continue;
                        }
                        break;
                    }
                    let mut paren = 0isize;
                    let mut bracket = 0isize;
                    let mut brace = 0isize;
                    let mut seen_brace = false;
                    while pos < len {
                        match bytes[pos] {
                            b'(' => paren += 1,
                            b')' => paren -= 1,
                            b'[' => bracket += 1,
                            b']' => bracket -= 1,
                            b'{' if paren == 0 && bracket == 0 || seen_brace => {
                                brace += 1;
                                seen_brace = true;
                            }
                            b'}' if seen_brace => {
                                brace -= 1;
                                pos += 1;
                                if brace <= 0 {
                                    break;
                                }
                                continue;
                            }
                            b';' if !seen_brace && paren == 0 && bracket == 0 => {
                                pos += 1;
                                break;
                            }
                            _ => {}
                        }
                        pos += 1;
                    }
                    for b in &mut bytes[item_start..pos] {
                        if *b != b'\n' {
                            *b = b' ';
                        }
                    }
                    i = pos;
                    continue;
                }
                i = attr_end;
                continue;
            }
            i += 1;
        }

        String::from_utf8(bytes).expect("ASCII 剥离源码应为合法 UTF-8")
    }

    fn collect_rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("读取目录失败")
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_rust_files(&path, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn check_prune_dedup(label: &str, src: &str) -> Vec<String> {
        let stripped = strip_comments_and_strings(src);
        let code = mask_cfg_test_items(&stripped);
        let mut violations = Vec::new();
        for forbidden in [
            "fn compute_fixed_tokens",
            "fn sum_messages_tokens",
            "fn take_utf8_prefix_within_tokens",
            ".div_ceil(4)",
        ] {
            if code.contains(forbidden) {
                violations.push(format!(
                    "{label}: 禁止在 prune 中重复定义估算逻辑 `{forbidden}`，须复用 estimate.rs"
                ));
            }
        }
        violations
    }

    #[test]
    fn prune_does_not_duplicate_estimate_logic() {
        // 负向/正向样例自检（ADR-0003）；文件与函数行数预算已统一收口至 H-041（hx check arch + clippy::too_many_lines）。
        assert!(
            !check_prune_dedup(
                "synthetic_dup.rs",
                "fn foo(n: u64) -> u64 { n.div_ceil(4) }"
            )
            .is_empty(),
            "负向样例：prune 中重复估算公式必须被拦下"
        );
        assert!(
            check_prune_dedup(
                "synthetic_comment.rs",
                "// .div_ceil(4) fn compute_fixed_tokens"
            )
            .is_empty(),
            "注释中的文本不应触发误报"
        );

        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let prune_dir = src_dir.join("prune");
        assert!(
            prune_dir.is_dir(),
            "T-048 应将 prune.rs 拆分为 src/prune/ 子模块目录"
        );

        let mut targets = Vec::new();
        collect_rust_files(&prune_dir, &mut targets);

        let mut violations = Vec::new();
        for path in &targets {
            if path.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            let src = std::fs::read_to_string(path).expect("读取源码失败");
            let rel = path
                .strip_prefix(&src_dir)
                .unwrap_or(path)
                .display()
                .to_string();
            violations.extend(check_prune_dedup(&rel, &src));
        }
        assert!(
            violations.is_empty(),
            "context-budget prune 去重核验失败:\n{}",
            violations.join("\n")
        );
    }
}
