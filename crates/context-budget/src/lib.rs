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

    const MAX_PROD_FILE_LINES: usize = 650;
    const MAX_PROD_FN_LINES: usize = 150;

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
            // 字符字面量（区分生命周期 'a，兼容多字节 UTF-8 字符字面量）
            if bytes[i] == b'\''
                && let Some(ch) = src[i + 1..].chars().next()
            {
                if ch == '\\' {
                    let mut j = i + 2;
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
                } else {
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

    fn fn_name_on_line(trimmed: &str) -> Option<&str> {
        let mut rest = trimmed;
        if let Some(after_pub) = rest.strip_prefix("pub") {
            let after_pub = after_pub.trim_start();
            if let Some(after_paren) = after_pub.strip_prefix('(') {
                let (_, tail) = after_paren.split_once(')')?;
                rest = tail.trim_start();
            } else if trimmed.starts_with("pub ") || trimmed.starts_with("pub\t") {
                rest = after_pub;
            }
        }
        for kw in ["default ", "const ", "async ", "unsafe "] {
            if let Some(tail) = rest.strip_prefix(kw) {
                rest = tail.trim_start();
            }
        }
        let after_fn = rest.strip_prefix("fn ")?.trim_start();
        let end = after_fn
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after_fn.len());
        (end > 0).then_some(&after_fn[..end])
    }

    fn check_source_size_budget(label: &str, src: &str) -> Vec<String> {
        let stripped = strip_comments_and_strings(src);
        let raw_lines: Vec<&str> = src.lines().collect();
        let code_lines: Vec<&str> = stripped.lines().collect();
        let prod_limit = raw_lines
            .iter()
            .position(|line| line.trim() == "#[cfg(test)]")
            .unwrap_or(raw_lines.len());
        let mut violations = Vec::new();
        if prod_limit > MAX_PROD_FILE_LINES {
            violations.push(format!(
                "{label}: 生产有效行数 {prod_limit} 超出上限 {MAX_PROD_FILE_LINES}"
            ));
        }

        let mut i = 0usize;
        while i < prod_limit {
            let trimmed = code_lines.get(i).copied().unwrap_or("").trim_start();
            if let Some(name) = fn_name_on_line(trimmed) {
                let start = i;
                let mut depth = 0isize;
                let mut started = false;
                let mut j = i;
                while j < prod_limit {
                    for ch in code_lines.get(j).copied().unwrap_or("").chars() {
                        if ch == '{' {
                            depth += 1;
                            started = true;
                        } else if ch == '}' {
                            depth -= 1;
                        } else if !started && ch == ';' {
                            break;
                        }
                    }
                    if started && depth <= 0 {
                        break;
                    }
                    if !started && code_lines.get(j).copied().unwrap_or("").contains(';') {
                        break;
                    }
                    j += 1;
                }
                if started {
                    let len = j - start + 1;
                    if len > MAX_PROD_FN_LINES {
                        violations.push(format!(
                            "{label}:{} fn {name} 共 {len} 行，超出上限 {MAX_PROD_FN_LINES}",
                            start + 1
                        ));
                    }
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
        violations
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
        let code = strip_comments_and_strings(src);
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
    fn prune_and_estimate_size_budget() {
        // 负向样例自检：先证明超 650 行文件、超 150 行函数与重复估算公式必被拦截（ADR-0003）。
        let big_file = "fn ok() {}\n".repeat(MAX_PROD_FILE_LINES + 1);
        assert!(
            !check_source_size_budget("synthetic_big_file.rs", &big_file).is_empty(),
            "负向样例：超 650 行文件必须被拦下"
        );
        let big_fn = format!(
            "pub fn oversized() {{\n{}}}\n",
            "    let _x = 1;\n".repeat(MAX_PROD_FN_LINES)
        );
        assert!(
            !check_source_size_budget("synthetic_big_fn.rs", &big_fn).is_empty(),
            "负向样例：超 150 行函数必须被拦下"
        );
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

        let mut targets = vec![src_dir.join("estimate.rs")];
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
            violations.extend(check_source_size_budget(&rel, &src));

            if path.starts_with(&prune_dir) {
                violations.extend(check_prune_dedup(&rel, &src));
            }
        }
        assert!(
            violations.is_empty(),
            "context-budget 体量与去重核验失败:\n{}",
            violations.join("\n")
        );
    }
}
