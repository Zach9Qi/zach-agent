//! 工作区级分层、依赖方向与反复制统一结构守卫（ADR-0003、ADR-0020 `G-01` / `G-07` / `G-08` / `G-11` / `G-12`）。
//!
//! 统一替代原分散在 `crates/{approval-policy,command-guard,provider-common,security-redact,workspace-sandbox}/tests/layering.rs`
//! 的 5 份重复清单解析与去注释词法器，共享单份 `common::rust_lexer` 实现并随 `src-tauri` 的 `integration` 二进制执行。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use super::common::rust_lexer::{TokKind, matching_close, prod_tokens, rust_files, tokenize};

const FORBIDDEN_BASE_CRATE_DEPS: &[&str] = &[
    "agent-core",
    "agent-runtime",
    "approval-policy",
    "storage-sqlite",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "tokio",
    "async-std",
    "smol",
    "reqwest",
    "hyper",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
];

const FORBIDDEN_PROVIDER_COMMON_DEPS: &[&str] = &[
    "agent-runtime",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "storage-sqlite",
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "context-budget",
    "workspace-sandbox",
    "command-guard",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
];

const FORBIDDEN_AGENT_RUNTIME_DEPS: &[&str] = &[
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "keyring",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
];

const FORBIDDEN_APPROVAL_POLICY_DEPS: &[&str] = &[
    "tool-fs",
    "tool-terminal",
    "agent-runtime",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "keyring",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
];

const FORBIDDEN_SCANNER_FNS: &[&str] = &[
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "redact_sensitive_text",
    "is_secret_token_char",
];

const FORBIDDEN_PATH_HELPER_FNS: &[&str] = &[
    "strip_display_path",
    "matches_inside_path_pattern",
    "matches_outside_path_pattern",
    "is_windows_drive_absolute",
    "snapshot_path_key",
    "workspace_roots_equivalent",
    "paths_equivalent",
];

const FORBIDDEN_SHARED_PROVIDER_FNS: &[&str] = &[
    "is_retryable_status",
    "parse_retry_after",
    "backoff_delay",
    "read_bounded_body",
    "read_error_body",
    "read_error_body_with_deadline",
    "cancellable_sleep",
    "cancellable_sleep_until",
    "normalize_model_id",
    "map_http_error",
    "map_transport_error",
    "redact_message",
    "redact_tokens",
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "spawn_sse_stream",
    "validate_request_basics",
    "encode_image_url",
    "normalize_tool_use_input_value",
    "serialize_tool_use_arguments",
    "render_tool_result_text",
    "deserialize_null_default",
    "is_retryable_error_code",
    "parse_openai_models_response",
    "parse_sse_json_frame",
    "parse_openai_sse_error",
    "build_bearer_headers",
    "prepare_authenticated_headers",
    "open_json_sse_stream",
    "fetch_openai_models",
];

const BUILTIN_TOOL_LITERALS: &[&str] = &[
    "file_read",
    "file_list",
    "file_write",
    "file_edit",
    "terminal_exec",
];

const DUPLICATE_LEXER_FNS: &[&str] = &[
    "code_only",
    "tokenize_source",
    "tokenize_approval_preserving_strings",
    "strip_rust_comments_and_strings",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn normalize_crate_name(name: &str) -> String {
    name.replace('_', "-")
}

fn collect_dep_table(table: &Table, out: &mut Vec<String>) {
    for (alias, spec) in table {
        let actual = spec
            .as_table()
            .and_then(|t| t.get("package"))
            .and_then(Value::as_str)
            .unwrap_or(alias.as_str());
        out.push(normalize_crate_name(actual));
    }
}

/// 解析单个 `Cargo.toml` 的全部生产依赖（采集 `[dependencies]` 与 `[target.*.dependencies]`，
/// 解析 `package = "..."` 改名并归一化 `-`/`_`，排除 `[dev-dependencies]` 与 `[build-dependencies]`）。
fn parse_prod_deps(manifest_source: &str) -> Vec<String> {
    let table: Table = toml::from_str(manifest_source).expect("解析 Cargo.toml 失败");
    let mut deps = Vec::new();
    if let Some(normal) = table.get("dependencies").and_then(Value::as_table) {
        collect_dep_table(normal, &mut deps);
    }
    if let Some(targets) = table.get("target").and_then(Value::as_table) {
        for target_cfg in targets.values().filter_map(Value::as_table) {
            if let Some(normal) = target_cfg.get("dependencies").and_then(Value::as_table) {
                collect_dep_table(normal, &mut deps);
            }
        }
    }
    deps.sort();
    deps.dedup();
    deps
}

fn load_workspace_prod_manifests(root: &Path) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            let text = std::fs::read_to_string(&manifest).expect("读取 Cargo.toml 失败");
            let parsed: Table = toml::from_str(&text).expect("解析 Cargo.toml 失败");
            let name = normalize_crate_name(
                parsed["package"]["name"]
                    .as_str()
                    .expect("缺少 package.name"),
            );
            map.insert(name, parse_prod_deps(&text));
        }
    }
    let tauri_manifest = root.join("src-tauri/Cargo.toml");
    if tauri_manifest.is_file() {
        let text =
            std::fs::read_to_string(&tauri_manifest).expect("读取 src-tauri/Cargo.toml 失败");
        let parsed: Table = toml::from_str(&text).expect("解析 Cargo.toml 失败");
        let name = normalize_crate_name(
            parsed["package"]["name"]
                .as_str()
                .expect("缺少 package.name"),
        );
        map.insert(name, parse_prod_deps(&text));
    }
    map
}

fn closure_hits(
    manifests: &HashMap<String, Vec<String>>,
    root: &str,
    forbidden: &[&str],
) -> Vec<String> {
    let root_norm = normalize_crate_name(root);
    let mut offending = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![(root_norm.clone(), root_norm.clone())];
    while let Some((pkg, chain)) = stack.pop() {
        if !seen.insert(pkg.clone()) {
            continue;
        }
        if pkg != root_norm
            && forbidden
                .iter()
                .any(|&ban| pkg == ban || pkg.starts_with(&format!("{ban}-")))
        {
            offending.push(chain);
            continue;
        }
        if let Some(deps) = manifests.get(&pkg) {
            for dep in deps {
                stack.push((dep.clone(), format!("{chain} -> {dep}")));
            }
        }
    }
    offending.sort();
    offending
}

fn missing_provider_common_dep(manifests: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut missing = Vec::new();
    for (pkg, deps) in manifests {
        if pkg.starts_with("provider-")
            && pkg != "provider-common"
            && !deps.iter().any(|d| d == "provider-common")
        {
            missing.push(pkg.clone());
        }
    }
    missing.sort();
    missing
}

fn find_fn_defs_matching(source: &str, pred: impl Fn(&str) -> bool) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "fn"
            && let TokKind::Ident(name) = &toks[i + 1].kind
            && pred(name)
        {
            hits.push((toks[i].line, name.clone()));
        }
    }
    hits
}

fn find_const_def(source: &str, const_name: &str) -> Vec<usize> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "const"
            && let TokKind::Ident(name) = &toks[i + 1].kind
            && name == const_name
        {
            hits.push(toks[i].line);
        }
    }
    hits
}

fn find_ident_refs(source: &str, ident: &str) -> Vec<usize> {
    prod_tokens(source)
        .into_iter()
        .filter_map(|tok| match tok.kind {
            TokKind::Ident(id) if id == ident => Some(tok.line),
            _ => None,
        })
        .collect()
}

fn is_forbidden_command_lexer_fn(name: &str) -> bool {
    name.starts_with("has_unquoted_redirection_or_wildcard")
        || name.starts_with("classify_safe_command_prefix")
}

fn is_forbidden_tool_ident(ident: &str) -> bool {
    ident.starts_with("TOOL_FILE_")
        || ident == "TOOL_TERMINAL_EXEC"
        || ident == "TERMINAL_TOOL_NAME"
}

fn find_hardcoded_builtin_tool_refs(source: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    for tok in prod_tokens(source) {
        match tok.kind {
            TokKind::StrLit(s) if BUILTIN_TOOL_LITERALS.contains(&s.as_str()) => {
                hits.push((tok.line, format!("\"{s}\"")));
            }
            TokKind::Ident(id) if is_forbidden_tool_ident(&id) => {
                hits.push((tok.line, id));
            }
            _ => {}
        }
    }
    hits
}

fn workspace_src_dirs_except(root: &Path, excluded_crate: &str) -> Vec<PathBuf> {
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.file_name().and_then(|n| n.to_str()) == Some(excluded_crate) {
            continue;
        }
        scan_dirs.push(dir.join("src"));
    }
    scan_dirs
}

#[test]
fn prod_dep_parser_and_closure_detectors_catch_violations_and_ignore_dev() {
    let mut manifests = HashMap::new();
    for (label, manifest) in [
        (
            "normal",
            "[package]\nname = \"security-redact\"\n[dependencies]\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        ),
        (
            "target",
            "[package]\nname = \"security-redact\"\n[target.'cfg(windows)'.dependencies]\ntokio = \"1\"\n",
        ),
        (
            "renamed package",
            "[package]\nname = \"security-redact\"\n[dependencies]\ndb = { package = \"storage-sqlite\", path = \"../storage-sqlite\" }\n",
        ),
        (
            "underscore alias",
            "[package]\nname = \"security-redact\"\n[dependencies]\nstorage_sqlite = { path = \"../storage-sqlite\" }\n",
        ),
    ] {
        manifests.insert("security-redact".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS).is_empty(),
            "{label} 违规依赖必须被拦截"
        );
    }

    // 传递依赖拦截
    manifests.insert("tool-terminal".to_owned(), vec!["helper".to_owned()]);
    manifests.insert("helper".to_owned(), vec!["approval-policy".to_owned()]);
    assert_eq!(
        closure_hits(&manifests, "tool-terminal", &["approval-policy"]),
        vec!["tool-terminal -> helper -> approval-policy".to_owned()]
    );

    // 仅 [dev-dependencies] 放行
    manifests.insert(
        "tool-fs".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"tool-fs\"\n[dependencies]\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\n[dev-dependencies]\napproval-policy = { path = \"../approval-policy\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "tool-fs", &["approval-policy"]).is_empty());

    // provider-common 缺失与重命名引入
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\nprovider-common = { path = \"../provider-common\" }\n",
        ),
    );
    assert_eq!(
        missing_provider_common_dep(&manifests),
        vec!["provider-demo".to_owned()]
    );
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\ncommon = { package = \"provider_common\", path = \"../provider-common\" }\n",
        ),
    );
    assert!(missing_provider_common_dep(&manifests).is_empty());

    // security-redact 引入 agent-core（G-01 / T-075 A2）
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        ),
    );
    assert_eq!(
        closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS),
        vec!["security-redact -> agent-core".to_owned()]
    );
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nregex = \"1\"\n[dev-dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS).is_empty());

    // agent-runtime 反向引入桌面壳、系统钥匙串或 SQLite（T-075 A2）
    for (label, manifest) in [
        (
            "tauri",
            "[package]\nname = \"agent-runtime\"\n[dependencies]\ntauri = \"2\"\n",
        ),
        (
            "keyring target",
            "[package]\nname = \"agent-runtime\"\n[target.'cfg(windows)'.dependencies]\nkeyring = \"3\"\n",
        ),
        (
            "storage-sqlite renamed",
            "[package]\nname = \"agent-runtime\"\n[dependencies]\ndb = { package = \"storage_sqlite\", path = \"../storage-sqlite\" }\n",
        ),
    ] {
        manifests.insert("agent-runtime".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS).is_empty(),
            "agent-runtime 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert("agent-runtime".to_owned(), vec!["mid-helper".to_owned()]);
    manifests.insert("mid-helper".to_owned(), vec!["storage-sqlite".to_owned()]);
    assert_eq!(
        closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS),
        vec!["agent-runtime -> mid-helper -> storage-sqlite".to_owned()]
    );
    manifests.insert(
        "agent-runtime".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"agent-runtime\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\ntauri = \"2\"\nkeyring = \"3\"\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS).is_empty());

    // approval-policy 反向引入 tool-fs / tool-terminal（T-075 A2）
    for (label, manifest) in [
        (
            "tool-fs",
            "[package]\nname = \"approval-policy\"\n[dependencies]\ntool-fs = { path = \"../tool-fs\" }\n",
        ),
        (
            "tool-terminal renamed",
            "[package]\nname = \"approval-policy\"\n[dependencies]\nterm = { package = \"tool_terminal\", path = \"../tool-terminal\" }\n",
        ),
    ] {
        manifests.insert("approval-policy".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(
                &manifests,
                "approval-policy",
                FORBIDDEN_APPROVAL_POLICY_DEPS
            )
            .is_empty(),
            "approval-policy 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "approval-policy".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"approval-policy\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\ntool-fs = { path = \"../tool-fs\" }\ntool-terminal = { path = \"../tool-terminal\" }\n",
        ),
    );
    assert!(
        closure_hits(
            &manifests,
            "approval-policy",
            FORBIDDEN_APPROVAL_POLICY_DEPS
        )
        .is_empty()
    );

    // provider-common 反向引入上层 crate / DB / keyring
    for manifest in [
        "[package]\nname = \"provider-common\"\n[dependencies]\nprovider-anthropic = { path = \"../provider-anthropic\" }\n",
        "[package]\nname = \"provider-common\"\n[target.'cfg(unix)'.dependencies]\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        "[package]\nname = \"provider-common\"\n[dependencies]\nvault = { package = \"keyring\", version = \"3\" }\n",
    ] {
        manifests.insert("provider-common".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(
                &manifests,
                "provider-common",
                FORBIDDEN_PROVIDER_COMMON_DEPS
            )
            .is_empty()
        );
    }
}

#[test]
fn source_scanners_catch_redefinitions_and_hardcoding_and_ignore_comments_and_cfg_test() {
    // G-07: security-redact 扫描器防复制
    let bad_scanners = "\
pub fn redact_sensitive_text(s: &str) -> String { s.into() }
let q = '\"'; fn redact_sk_tokens() {}
#[cfg(test)]
use std::fmt;
fn redact_prefixed_secret() {}
#[cfg(test)]
mod unit { fn is_secret_token_char() {} }
fn is_secret_token_char() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_scanners, |n| FORBIDDEN_SCANNER_FNS.contains(&n)),
        vec![
            (1, "redact_sensitive_text".to_owned()),
            (2, "redact_sk_tokens".to_owned()),
            (5, "redact_prefixed_secret".to_owned()),
            (8, "is_secret_token_char".to_owned()),
        ]
    );
    assert!(
        find_fn_defs_matching(
            "// fn redact_sensitive_text\npub use security_redact::redact_text as redact_sensitive_text;\n#[cfg(test)]\nmod tests { fn redact_sk_tokens() {} }\n",
            |n| FORBIDDEN_SCANNER_FNS.contains(&n)
        )
        .is_empty()
    );

    // G-07: command-guard 与 workspace-sandbox 辅助函数防复制与标识符引用
    let bad_cmd = "\
let q = '\"'; pub fn has_unquoted_redirection_or_wildcard_for() {}
/* 块注释 */ fn has_unquoted_redirection_or_wildcard_custom() {}
#[cfg(test)]
use approval_policy::PolicyConfig;
pub(crate) fn classify_safe_command_prefix() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_cmd, is_forbidden_command_lexer_fn),
        vec![
            (1, "has_unquoted_redirection_or_wildcard_for".to_owned()),
            (2, "has_unquoted_redirection_or_wildcard_custom".to_owned()),
            (5, "classify_safe_command_prefix".to_owned()),
        ]
    );
    assert!(
        find_fn_defs_matching(
            "let note = r#\"fn has_unquoted_redirection_or_wildcard() {}\"#;\npub use command_guard::classify_safe_command_prefix;\n#[cfg(test)]\nmod t { fn has_unquoted_redirection_or_wildcard() {} }\n",
            is_forbidden_command_lexer_fn
        )
        .is_empty()
    );
    assert_eq!(
        find_fn_defs_matching(
            "let q = '\"'; fn strip_display_path() {}\n#[cfg(test)]\nuse std::fmt;\nfn is_windows_drive_absolute() {}\nfn snapshot_path_key() {}\nfn workspace_roots_equivalent() {}\n",
            |n| FORBIDDEN_PATH_HELPER_FNS.contains(&n)
        ),
        vec![
            (1, "strip_display_path".to_owned()),
            (4, "is_windows_drive_absolute".to_owned()),
            (5, "snapshot_path_key".to_owned()),
            (6, "workspace_roots_equivalent".to_owned()),
        ]
    );
    assert_eq!(
        find_ident_refs(
            "let q = '\"'; use approval_policy::PolicyError;\n#[cfg(test)]\nuse approval_policy::PolicyConfig;\n// approval_policy\n",
            "approval_policy"
        ),
        vec![1]
    );

    // G-08: provider-common 公共函数与 MAX_MODEL_ID_CHARS
    let bad_provider = "\
let q = '\"'; fn is_retryable_status(status: u16) -> bool { status == 429 }
#[cfg(test)]
use std::time::Duration;
fn parse_retry_after() {}
#[cfg(test)]
mod unit { fn backoff_delay() {} }
pub fn normalize_model_id(raw: &str) -> Option<String> { None }
fn redact_tokens(s: &str) -> String { s.into() }
fn encode_image_url() {}
fn deserialize_null_default() {}
fn is_retryable_error_code() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_provider, |n| FORBIDDEN_SHARED_PROVIDER_FNS.contains(&n)),
        vec![
            (1, "is_retryable_status".to_owned()),
            (4, "parse_retry_after".to_owned()),
            (7, "normalize_model_id".to_owned()),
            (8, "redact_tokens".to_owned()),
            (9, "encode_image_url".to_owned()),
            (10, "deserialize_null_default".to_owned()),
            (11, "is_retryable_error_code".to_owned()),
        ]
    );
    assert_eq!(
        find_const_def(
            "pub const MAX_MODEL_ID_CHARS: usize = 128;\n",
            "MAX_MODEL_ID_CHARS"
        ),
        vec![1]
    );
    assert!(
        find_const_def(
            "pub use provider_common::MAX_MODEL_ID_CHARS;\n",
            "MAX_MODEL_ID_CHARS"
        )
        .is_empty()
    );

    // G-11: approval-policy 内置工具名硬编码检测
    let bad_tools = "\
fn check(name: &str) -> bool {
    let q = '\"';
    matches!(name, \"file_read\" | \"file_list\" | \"file_write\" | \"file_edit\" | \"terminal_exec\")
        || name == r#\"terminal_exec\"#
        || name == TOOL_FILE_READ
        || name == TOOL_TERMINAL_EXEC
        || name == TERMINAL_TOOL_NAME
}
";
    assert_eq!(
        find_hardcoded_builtin_tool_refs(bad_tools),
        vec![
            (3, "\"file_read\"".to_owned()),
            (3, "\"file_list\"".to_owned()),
            (3, "\"file_write\"".to_owned()),
            (3, "\"file_edit\"".to_owned()),
            (3, "\"terminal_exec\"".to_owned()),
            (4, "\"terminal_exec\"".to_owned()),
            (5, "TOOL_FILE_READ".to_owned()),
            (6, "TOOL_TERMINAL_EXEC".to_owned()),
            (7, "TERMINAL_TOOL_NAME".to_owned()),
        ]
    );
    assert!(
        find_hardcoded_builtin_tool_refs(
            "// \"terminal_exec\" TOOL_FILE_WRITE\n/* \"file_read\" TOOL_TERMINAL_EXEC */\npub fn inspect(key: &str) -> bool { matches!(key, \"path\" | \"command\" | \"cwd\") }\n#[cfg(test)]\nmod tests { const SAMPLE: &str = \"terminal_exec\"; }\n"
        )
        .is_empty()
    );
}

#[test]
fn workspace_base_and_tool_crate_prod_closures_are_clean() {
    let root = workspace_root();
    let manifests = load_workspace_prod_manifests(&root);
    for required in [
        "agent-runtime",
        "approval-policy",
        "command-guard",
        "provider-common",
        "security-redact",
        "tool-fs",
        "tool-terminal",
        "workspace-sandbox",
        "zach-agent",
    ] {
        assert!(
            manifests.contains_key(required),
            "工作区清单必须包含 {required}"
        );
    }

    // G-01: 基础 crate 生产依赖闭包不得反向引入上层、运行时或 IO/DB 库
    for base in ["security-redact", "workspace-sandbox", "command-guard"] {
        let hits = closure_hits(&manifests, base, FORBIDDEN_BASE_CRATE_DEPS);
        assert!(
            hits.is_empty(),
            "{base} 生产依赖不得包含上层、运行时或 IO/DB 库：{hits:#?}"
        );
    }
    assert!(
        manifests["command-guard"].is_empty(),
        "command-guard 应保持零生产依赖，实际：{:?}",
        manifests["command-guard"]
    );

    let agent_runtime_hits =
        closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS);
    assert!(
        agent_runtime_hits.is_empty(),
        "agent-runtime 生产依赖闭包不得包含桌面壳、系统钥匙串或 SQLite：{agent_runtime_hits:#?}"
    );
    let approval_policy_hits = closure_hits(
        &manifests,
        "approval-policy",
        FORBIDDEN_APPROVAL_POLICY_DEPS,
    );
    assert!(
        approval_policy_hits.is_empty(),
        "approval-policy 生产依赖闭包不得包含 tool-fs/tool-terminal、上层运行时或桌面壳：{approval_policy_hits:#?}"
    );

    let provider_common_hits = closure_hits(
        &manifests,
        "provider-common",
        FORBIDDEN_PROVIDER_COMMON_DEPS,
    );
    assert!(
        provider_common_hits.is_empty(),
        "provider-common 生产依赖不得引入上层协议/存储/审批/桌面壳：{provider_common_hits:#?}"
    );
    assert!(
        manifests["agent-runtime"]
            .iter()
            .any(|d| d == "provider-common"),
        "crates/agent-runtime/Cargo.toml 生产依赖必须包含 provider-common（用于复用 MAX_MODEL_ID_CHARS 与 normalize_model_id）"
    );

    // G-01: tool-fs 与 tool-terminal 生产依赖与源码均不得依赖 approval-policy
    for (pkg, src_rel) in [
        ("tool-fs", "crates/tool-fs/src"),
        ("tool-terminal", "crates/tool-terminal/src"),
    ] {
        let hits = closure_hits(&manifests, pkg, &["approval-policy"]);
        assert!(
            hits.is_empty(),
            "{pkg} 生产依赖闭包不得包含 approval-policy：{hits:#?}"
        );
        let files = rust_files(&root.join(src_rel));
        assert!(!files.is_empty(), "{src_rel} 源码文件列表不应为空");
        let mut refs = Vec::new();
        for file in files {
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            for line in find_ident_refs(&src, "approval_policy") {
                refs.push(format!("{}:{line}", file.display()));
            }
        }
        assert!(
            refs.is_empty(),
            "{src_rel} 生产代码不得引用 approval_policy：{refs:#?}"
        );
    }
}

#[test]
fn workspace_anti_copy_and_provider_common_single_source_guards_hold() {
    let root = workspace_root();
    let manifests = load_workspace_prod_manifests(&root);

    // G-07: security-redact / workspace-sandbox / command-guard 唯一真相源
    type AntiCopyRule = (&'static str, &'static str, fn(&str) -> bool);
    let anti_copy_rules: &[AntiCopyRule] = &[
        (
            "security-redact",
            "底层凭据扫描器只能定义在 crates/security-redact 中",
            |n| FORBIDDEN_SCANNER_FNS.contains(&n),
        ),
        (
            "workspace-sandbox",
            "路径归一化与禁用模式匹配只能定义在 crates/workspace-sandbox 中",
            |n| FORBIDDEN_PATH_HELPER_FNS.contains(&n),
        ),
        (
            "command-guard",
            "跨平台命令词法与安全前缀分类只能定义在 crates/command-guard 中",
            is_forbidden_command_lexer_fn,
        ),
    ];
    for &(owner, msg, matcher) in anti_copy_rules {
        let mut scanned = 0usize;
        let mut offending = Vec::new();
        for dir in workspace_src_dirs_except(&root, owner) {
            for file in rust_files(&dir) {
                scanned += 1;
                let src = std::fs::read_to_string(&file).expect("读取源码失败");
                for (line, func) in find_fn_defs_matching(&src, matcher) {
                    offending.push(format!("{}:{line}: fn {func}", file.display()));
                }
            }
        }
        assert!(scanned > 0, "未扫描到任何工作区源码文件");
        assert!(offending.is_empty(), "{msg}，发现重复定义：{offending:#?}");
    }

    // G-08: 所有 provider-* 依赖 provider-common 且不重定义公共函数与 MAX_MODEL_ID_CHARS
    let provider_names: Vec<&String> = manifests
        .keys()
        .filter(|name| name.starts_with("provider-") && name.as_str() != "provider-common")
        .collect();
    assert!(
        provider_names.len() >= 3,
        "工作区应至少存在三个协议 provider crate，实际：{provider_names:?}"
    );
    let missing = missing_provider_common_dep(&manifests);
    assert!(
        missing.is_empty(),
        "以下 provider crate 缺失 provider-common 生产依赖（G-08）：{missing:#?}"
    );

    let mut dup_fns = Vec::new();
    let mut const_scan_dirs = vec![
        root.join("src-tauri/src"),
        root.join("crates/agent-runtime/src"),
    ];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !name.starts_with("provider-") || name == "provider-common" {
            continue;
        }
        let src_dir = dir.join("src");
        for file in rust_files(&src_dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in
                find_fn_defs_matching(&source, |n| FORBIDDEN_SHARED_PROVIDER_FNS.contains(&n))
            {
                dup_fns.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
        const_scan_dirs.push(src_dir);
    }
    assert!(
        dup_fns.is_empty(),
        "provider-* 生产源码不得重定义已下沉至 provider-common 的公共传输/重试/脱敏函数（G-08）：{dup_fns:#?}"
    );

    let mut dup_consts = Vec::new();
    for dir in const_scan_dirs {
        for file in rust_files(&dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for line in find_const_def(&source, "MAX_MODEL_ID_CHARS") {
                dup_consts.push(format!(
                    "{}:{line}: const MAX_MODEL_ID_CHARS",
                    file.display()
                ));
            }
        }
    }
    assert!(
        dup_consts.is_empty(),
        "MAX_MODEL_ID_CHARS 唯一真相源为 crates/provider-common，发现重复定义：{dup_consts:#?}"
    );
}

#[test]
fn approval_policy_prod_sources_have_no_hardcoded_builtin_tool_names() {
    let files = rust_files(&workspace_root().join("crates/approval-policy/src"));
    assert!(!files.is_empty(), "approval-policy/src 文件列表不应为空");

    let mut offending = Vec::new();
    for file in files {
        let src = std::fs::read_to_string(&file).expect("读取源码失败");
        for (line, item) in find_hardcoded_builtin_tool_refs(&src) {
            offending.push(format!("{}:{line}: {item}", file.display()));
        }
    }
    assert!(
        offending.is_empty(),
        "crates/approval-policy/src 生产代码禁止硬编码内置工具名字面量或常量（G-11）：{offending:#?}"
    );
}

// --- G-12：锁中毒恢复统一收敛到 agent_core::sync，且生产代码禁新增 let_underscore_must_use 豁免 ---

fn find_scattered_poison_recoveries(source: &str) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        if let TokKind::Ident(id) = &toks[i].kind {
            if id == "PoisonError" {
                hits.push((toks[i].line, "PoisonError".to_owned()));
                i += 1;
                continue;
            }
            if id == "unwrap_or_else"
                && i >= 4
                && toks[i - 1].kind == TokKind::Punct('.')
                && toks[i - 2].kind == TokKind::Punct(')')
                && toks[i - 3].kind == TokKind::Punct('(')
                && matches!(
                    &toks[i - 4].kind,
                    TokKind::Ident(m) if matches!(m.as_str(), "lock" | "read" | "write")
                )
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Punct('('))
            {
                let close = matching_close(&toks, i + 1).min(toks.len());
                if toks[i + 2..close]
                    .iter()
                    .any(|t| t.kind == TokKind::Ident("into_inner".to_owned()))
                {
                    hits.push((toks[i].line, "unwrap_or_else(...into_inner)".to_owned()));
                    i = close + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    hits
}

fn find_let_underscore_must_use_allows(source: &str) -> Vec<usize> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    let mut i = 0usize;
    while i + 1 < toks.len() {
        if toks[i].kind == TokKind::Punct('#') {
            let bracket_idx = if toks[i + 1].kind == TokKind::Punct('[') {
                Some(i + 1)
            } else if toks[i + 1].kind == TokKind::Punct('!')
                && toks
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokKind::Punct('['))
            {
                Some(i + 2)
            } else {
                None
            };
            if let Some(open) = bracket_idx {
                let close = matching_close(&toks, open).min(toks.len());
                let body = &toks[open + 1..close];
                let has_allow_or_expect = body.iter().any(
                    |t| matches!(&t.kind, TokKind::Ident(id) if id == "allow" || id == "expect"),
                );
                let targets_lint = body.iter().enumerate().any(|(idx, t)| match &t.kind {
                    TokKind::Ident(id) if id == "let_underscore_must_use" || id == "warnings" => {
                        true
                    }
                    TokKind::Ident(id) if id == "restriction" => {
                        idx >= 3
                            && body[idx - 1].kind == TokKind::Punct(':')
                            && body[idx - 2].kind == TokKind::Punct(':')
                            && body[idx - 3].kind == TokKind::Ident("clippy".to_owned())
                    }
                    _ => false,
                });
                if has_allow_or_expect && targets_lint {
                    hits.push(toks[i].line);
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    hits
}

#[test]
fn shared_rust_lexer_handles_nested_comments_raw_strings_chars_and_cfg_test() {
    let src = "\
/* 外层 /* 内层 */ 仍在注释里 fn fake() {} */
let a = r#\"inner \"quote\" fn fake2() {}\"#;
let b = br##\"bytes \"# \"##;
let c = b'\"';
let kw = r#match;
fn keep<'a>(x: &'a str) -> &'a str { x }
#[cfg(test)]
#[allow(dead_code)]
mod unit { fn only_test() {} }
fn after_test() {}
";
    let all = tokenize(src);
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("keep".to_owned()))
    );
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("only_test".to_owned()))
    );
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("match".to_owned()))
    );
    assert!(
        !all.iter()
            .any(|t| t.kind == TokKind::Ident("fake".to_owned()))
    );
    assert!(
        !all.iter()
            .any(|t| t.kind == TokKind::Ident("fake2".to_owned()))
    );

    let prod = prod_tokens(src);
    assert!(
        prod.iter()
            .any(|t| t.kind == TokKind::Ident("keep".to_owned()))
    );
    assert!(
        prod.iter()
            .any(|t| t.kind == TokKind::Ident("after_test".to_owned()))
    );
    assert!(
        !prod
            .iter()
            .any(|t| t.kind == TokKind::Ident("only_test".to_owned()))
    );

    assert!(prod_tokens("#![cfg(test)]\nfn test_only_file() {}\n").is_empty());

    // 结构体字段、枚举变体与函数参数上的 #[cfg(test)] 必须在逗号/闭括号准确停住，不得吞掉后续生产违规代码。
    let field_and_param_cfg = "\
pub struct State {
    #[cfg(test)]
    pub test_map: std::collections::HashMap<String, Vec<i32>>,
    pub lock: Mutex<()>,
    #[cfg(test)]
    pub last_flag: bool
}
pub enum Kind {
    #[cfg(test)]
    Mock { x: i32 },
    Real,
}
pub fn run(a: i32, #[cfg(test)] hook: Option<fn() -> i32>) {
    let _g = m.lock().unwrap_or_else(|p| p.into_inner());
}
";
    let prod_after_cfg = prod_tokens(field_and_param_cfg);
    assert!(
        !prod_after_cfg
            .iter()
            .any(|t| matches!(&t.kind, TokKind::Ident(id) if id == "test_map" || id == "last_flag" || id == "Mock" || id == "hook")),
        "字段/变体/参数级 #[cfg(test)] 应被剥离"
    );
    assert!(
        prod_after_cfg
            .iter()
            .any(|t| t.kind == TokKind::Ident("lock".to_owned()))
            && prod_after_cfg
                .iter()
                .any(|t| t.kind == TokKind::Ident("Real".to_owned())),
        "同结构体/枚举内的生产字段与变体不得被吞掉"
    );
    assert_eq!(
        find_scattered_poison_recoveries(field_and_param_cfg),
        vec![(14, "unwrap_or_else(...into_inner)".to_owned())],
        "字段/参数级 #[cfg(test)] 后的生产违规必须仍被检出"
    );
}

#[test]
fn tauri_tests_share_single_rust_lexer_module() {
    let tests_dir = workspace_root().join("src-tauri/tests");
    let shared_rel = Path::new("common").join("rust_lexer.rs");
    let mut duplicates = Vec::new();
    let mut scanned = 0usize;
    for file in rust_files(&tests_dir) {
        let rel = file.strip_prefix(&tests_dir).unwrap_or(&file);
        if rel == shared_rel {
            continue;
        }
        scanned += 1;
        let src = std::fs::read_to_string(&file).expect("读取测试源码失败");
        for (line, func) in find_fn_defs_matching(&src, |n| DUPLICATE_LEXER_FNS.contains(&n)) {
            duplicates.push(format!("{}:{line}: fn {func}", file.display()));
        }
    }
    assert!(scanned >= 5, "应扫描到 src-tauri/tests 下的测试文件");
    assert!(
        duplicates.is_empty(),
        "src-tauri/tests/ 须复用 common/rust_lexer.rs，禁止重复定义词法器：{duplicates:#?}"
    );
}

#[test]
fn g12_poison_recovery_and_let_underscore_allows_are_centralized() {
    // 负向样例：散落 PoisonError / unwrap_or_else(...into_inner) 与新增 allow(clippy::let_underscore_must_use) 必须被拦截。
    let bad_poison = "\
let g1 = m.lock().unwrap_or_else(|p| p.into_inner());
let g2 = rw.read().unwrap_or_else(PoisonError::into_inner);
let g3 = rw.write().unwrap_or_else(|e| e.into_inner());
let g4: PoisonError<u8>;
";
    assert_eq!(
        find_scattered_poison_recoveries(bad_poison),
        vec![
            (1, "unwrap_or_else(...into_inner)".to_owned()),
            (2, "unwrap_or_else(...into_inner)".to_owned()),
            (3, "unwrap_or_else(...into_inner)".to_owned()),
            (4, "PoisonError".to_owned()),
        ]
    );
    assert!(
        find_scattered_poison_recoveries(
            "// m.lock().unwrap_or_else(|p| p.into_inner())\nlet g = lock_unpoisoned(&m);\nlet buf = writer.into_inner();\n#[cfg(test)]\nmod t { fn f() { let _ = m.lock().unwrap_or_else(|p| p.into_inner()); } }\n"
        )
        .is_empty()
    );

    let bad_allow = "\
#[allow(clippy::let_underscore_must_use)]
fn a() {}
#![expect(clippy::let_underscore_must_use)]
#[allow(clippy::restriction)]
fn b() {}
#[allow(warnings)]
fn c() {}
";
    assert_eq!(
        find_let_underscore_must_use_allows(bad_allow),
        vec![1, 3, 4, 6]
    );
    assert!(
        find_let_underscore_must_use_allows(
            "// #[allow(clippy::let_underscore_must_use)]\n#[cfg(test)]\n#[allow(clippy::let_underscore_must_use)]\nfn t() {}\n"
        )
        .is_empty()
    );

    // 真仓全量生产源码扫描。
    let root = workspace_root();
    let mut poison_hits = Vec::new();
    let mut allow_hits = Vec::new();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.is_dir() {
            scan_dirs.push(dir.join("src"));
        }
    }

    for dir in scan_dirs {
        for file in rust_files(&dir) {
            if file.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            if rel != "crates/agent-core/src/sync.rs" {
                for (line, what) in find_scattered_poison_recoveries(&src) {
                    poison_hits.push(format!("{rel}:{line}: {what}"));
                }
            }
            if rel != "src-tauri/src/commands.rs" {
                for line in find_let_underscore_must_use_allows(&src) {
                    allow_hits.push(format!("{rel}:{line}"));
                }
            }
        }
    }

    assert!(
        poison_hits.is_empty(),
        "G-12：生产代码锁中毒恢复须统一调用 agent_core::{{lock,read,write}}_unpoisoned，发现散落写法：{poison_hits:#?}"
    );
    assert!(
        allow_hits.is_empty(),
        "G-12：除 src-tauri/src/commands.rs（Tauri 宏展开）外，生产代码禁止 allow/expect(clippy::let_underscore_must_use)：{allow_hits:#?}"
    );
}

// --- ADR-0024 第 2 节：全仓生产代码禁止回潮 StepTrace::boundary 哨兵与 is_step_boundary_marker 补丁 ---

fn find_boundary_sentinel_refs(source: &str, check_fn_boundary: bool) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len() {
        if let TokKind::Ident(id) = &toks[i].kind {
            if id == "is_step_boundary_marker" {
                hits.push((toks[i].line, id.clone()));
            }
            if id == "StepTrace"
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Punct(':'))
                && toks
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokKind::Punct(':'))
                && toks
                    .get(i + 3)
                    .is_some_and(|t| t.kind == TokKind::Ident("boundary".to_owned()))
            {
                hits.push((toks[i].line, "StepTrace::boundary".to_owned()));
            }
            if check_fn_boundary
                && id == "fn"
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Ident("boundary".to_owned()))
            {
                hits.push((toks[i].line, "fn boundary".to_owned()));
            }
        }
    }
    hits
}

#[test]
fn workspace_prod_sources_have_no_step_boundary_sentinel_or_heuristic_filter() {
    let bad = "\
impl StepTrace {
    pub(super) fn boundary(step_index: u32) -> Self { Self::new(step_index) }
}
fn run() {
    let _b = StepTrace::boundary(1);
}
fn is_step_boundary_marker() -> bool { false }
";
    assert_eq!(
        find_boundary_sentinel_refs(bad, true),
        vec![
            (2, "fn boundary".to_owned()),
            (5, "StepTrace::boundary".to_owned()),
            (7, "is_step_boundary_marker".to_owned()),
        ]
    );
    assert!(
        find_boundary_sentinel_refs(
            "// StepTrace::boundary & is_step_boundary_marker\nconst DOC: &str = \"StepTrace::boundary\";\n#[cfg(test)]\nmod t { fn is_step_boundary_marker() {} }\n",
            true
        )
        .is_empty()
    );

    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.is_dir() {
            scan_dirs.push(dir.join("src"));
        }
    }

    let mut offending = Vec::new();
    let mut scanned = 0usize;
    for dir in scan_dirs {
        for file in rust_files(&dir) {
            if file.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            scanned += 1;
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            let check_fn_boundary = rel.starts_with("crates/agent-core/src/runtime/");
            for (line, what) in find_boundary_sentinel_refs(&src, check_fn_boundary) {
                offending.push(format!("{rel}:{line}: {what}"));
            }
        }
    }
    assert!(scanned >= 10, "应扫描全仓生产源文件");
    assert!(
        offending.is_empty(),
        "ADR-0024 第 2 节：全仓生产代码禁止残留或回潮 StepTrace::boundary / is_step_boundary_marker：{offending:#?}"
    );
}
