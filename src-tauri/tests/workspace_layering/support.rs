use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use toml::{Table, Value};

use crate::common::rust_lexer::{TokKind, matching_close, prod_tokens};

pub(super) const FORBIDDEN_BASE_CRATE_DEPS: &[&str] = &[
    "agent-core",
    "runtime-dto",
    "runtime-config",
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

pub(super) const FORBIDDEN_PROVIDER_COMMON_DEPS: &[&str] = &[
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "storage-sqlite",
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "context-manager",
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

/// 与 `crates/agent-core/tests/common/mod.rs` 对齐的全量桌面壳/异步运行时/HTTP/TLS/数据库/钥匙串禁用集合。
pub(super) const FORBIDDEN_SYNC_NO_IO_DEPS: &[&str] = &[
    "zach-agent",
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
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
    "sqlx",
    "diesel",
    "sea-orm",
    "sled",
    "rocksdb",
    "keyring",
];

/// `crates/runtime-dto/Cargo.toml` 严格允许的默认生产依赖白名单（按归一化名升序排列）。
pub(super) const ALLOWED_RUNTIME_DTO_PROD_DEPS: &[&str] =
    &["agent-core", "security-redact", "serde", "serde-json"];

/// `crates/runtime-config/Cargo.toml` 严格允许的生产依赖白名单（按归一化名升序排列）。
pub(super) const ALLOWED_RUNTIME_CONFIG_PROD_DEPS: &[&str] = &[
    "agent-core",
    "command-guard",
    "runtime-dto",
    "serde",
    "serde-json",
    "url",
    "workspace-sandbox",
];

const FORBIDDEN_RUNTIME_DTO_EXTRA_DEPS: &[&str] = &[
    "runtime-config",
    "agent-runtime",
    "approval-policy",
    "command-guard",
    "workspace-sandbox",
    "terminal-pty",
    "provider-common",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "tool-fs",
    "tool-terminal",
    "context-manager",
    "url",
    "ts-rs",
];

const FORBIDDEN_RUNTIME_CONFIG_EXTRA_DEPS: &[&str] = &[
    "agent-runtime",
    "approval-policy",
    "terminal-pty",
    "provider-common",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "tool-fs",
    "tool-terminal",
    "context-manager",
];

pub(super) static FORBIDDEN_RUNTIME_DTO_DEPS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    FORBIDDEN_SYNC_NO_IO_DEPS
        .iter()
        .chain(FORBIDDEN_RUNTIME_DTO_EXTRA_DEPS.iter())
        .copied()
        .collect()
});

pub(super) static FORBIDDEN_RUNTIME_CONFIG_DEPS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| {
        FORBIDDEN_SYNC_NO_IO_DEPS
            .iter()
            .chain(FORBIDDEN_RUNTIME_CONFIG_EXTRA_DEPS.iter())
            .copied()
            .collect()
    });

/// 严格校验实际生产依赖集合与白名单完全一致，返回 `(多出的未授权依赖, 缺失的白名单依赖)`。
pub(super) fn prod_dep_whitelist_diff(
    actual: &[String],
    allowed: &[&str],
) -> (Vec<String>, Vec<String>) {
    let allowed_set: BTreeSet<String> = allowed.iter().map(|s| normalize_crate_name(s)).collect();
    let actual_set: BTreeSet<String> = actual.iter().map(|s| normalize_crate_name(s)).collect();
    let unexpected = actual_set.difference(&allowed_set).cloned().collect();
    let missing = allowed_set.difference(&actual_set).cloned().collect();
    (unexpected, missing)
}

pub(super) const FORBIDDEN_AGENT_RUNTIME_DEPS: &[&str] = &[
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "keyring",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
];

pub(super) const FORBIDDEN_APPROVAL_POLICY_DEPS: &[&str] = &[
    "tool-fs",
    "tool-terminal",
    "runtime-dto",
    "runtime-config",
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

pub(super) const FORBIDDEN_CONTEXT_MANAGER_DEPS: &[&str] = &[
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "approval-policy",
    "storage-sqlite",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "provider-common",
    "tool-fs",
    "tool-terminal",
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

pub(super) const FORBIDDEN_TERMINAL_PTY_DEPS: &[&str] = &[
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "tauri",
    "wry",
    "tao",
    "zach-agent",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "reqwest",
    "hyper",
];

pub(super) const FORBIDDEN_SCANNER_FNS: &[&str] = &[
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "redact_sensitive_text",
    "is_secret_token_char",
];

pub(super) const FORBIDDEN_PATH_HELPER_FNS: &[&str] = &[
    "strip_display_path",
    "matches_inside_path_pattern",
    "matches_outside_path_pattern",
    "is_windows_drive_absolute",
    "snapshot_path_key",
    "workspace_roots_equivalent",
    "paths_equivalent",
];

pub(super) const FORBIDDEN_SHARED_PROVIDER_FNS: &[&str] = &[
    "is_retryable_status",
    "parse_retry_after",
    "backoff_delay",
    "read_bounded_body",
    "read_error_body",
    "read_error_body_with_deadline",
    "cancellable_sleep",
    "cancellable_sleep_until",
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
    "is_retryable_error_type",
    "parse_openai_models_response",
    "parse_sse_json_frame",
    "parse_sse_error",
    "build_bearer_headers",
    "prepare_authenticated_headers",
    "open_json_sse_stream",
    "fetch_openai_models",
];

const BUILTIN_TOOL_LITERALS: &[&str] =
    &["read", "write", "edit", "grep", "find", "exec", "terminals"];

pub(super) const DUPLICATE_LEXER_FNS: &[&str] = &[
    "code_only",
    "tokenize",
    "tokenize_source",
    "tokenize_approval_preserving_strings",
    "prod_tokens",
    "code_tokens",
    "strip_cfg_test_items",
    "strip_rust_comments_and_strings",
    "strip_comments_and_literals",
    "try_raw_string_open",
    "try_parse_raw_string",
    "skip_quoted_string",
];

pub(super) fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub(super) fn normalize_crate_name(name: &str) -> String {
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
pub(super) fn parse_prod_deps(manifest_source: &str) -> Vec<String> {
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

pub(super) fn load_workspace_prod_manifests(root: &Path) -> HashMap<String, Vec<String>> {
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

pub(super) fn load_cargo_lock_deps(root: &Path) -> HashMap<String, Vec<String>> {
    let text = std::fs::read_to_string(root.join("Cargo.lock")).expect("读取 Cargo.lock 失败");
    let table: Table = toml::from_str(&text).expect("解析 Cargo.lock 失败");
    let packages = table
        .get("package")
        .and_then(Value::as_array)
        .expect("Cargo.lock 缺少 [[package]]");
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for pkg in packages {
        let Some(name) = pkg.get("name").and_then(Value::as_str) else {
            continue;
        };
        let norm_name = normalize_crate_name(name);
        let deps = pkg
            .get("dependencies")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|entry| normalize_crate_name(entry.split(' ').next().unwrap_or(entry)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        map.entry(norm_name).or_default().extend(deps);
    }
    for deps in map.values_mut() {
        deps.sort();
        deps.dedup();
    }
    map
}

pub(super) fn closure_hits(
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

pub(super) fn missing_provider_common_dep(manifests: &HashMap<String, Vec<String>>) -> Vec<String> {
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

pub(super) fn find_fn_defs_matching(
    source: &str,
    pred: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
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

pub(super) fn find_const_def(source: &str, const_name: &str) -> Vec<usize> {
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

pub(super) fn find_ident_refs(source: &str, ident: &str) -> Vec<usize> {
    prod_tokens(source)
        .into_iter()
        .filter_map(|tok| match tok.kind {
            TokKind::Ident(id) if id == ident => Some(tok.line),
            _ => None,
        })
        .collect()
}

pub(super) fn is_forbidden_command_lexer_fn(name: &str) -> bool {
    name.starts_with("has_unquoted_redirection_or_wildcard")
        || name.starts_with("extract_safe_command_prefix")
        || name.starts_with("matches_remembered_command_prefix")
        || name.starts_with("is_builtin_read_only_command")
        || name.starts_with("inspect_command_high_risk_baseline")
        || matches!(name, "normalize_program_name" | "normalize_program_base")
}

pub(super) fn find_duplicate_program_normalizer_refs(source: &str) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len() {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "fn"
            && let Some(TokKind::Ident(name)) = toks.get(i + 1).map(|t| &t.kind)
            && matches!(
                name.as_str(),
                "normalize_program_base" | "normalize_program_name"
            )
        {
            hits.push((toks[i].line, format!("fn {name}")));
        }
        if let TokKind::StrLit(lit) = &toks[i].kind
            && matches!(lit.as_str(), ".exe" | ".cmd" | ".bat" | ".com")
        {
            hits.push((toks[i].line, format!("\"{lit}\"")));
        }
    }
    hits
}

fn is_forbidden_tool_ident(ident: &str) -> bool {
    matches!(
        ident,
        "TOOL_READ"
            | "TOOL_WRITE"
            | "TOOL_EDIT"
            | "TOOL_GREP"
            | "TOOL_FIND"
            | "TOOL_EXEC"
            | "TOOL_TERMINALS"
    )
}

pub(super) fn find_hardcoded_builtin_tool_refs(source: &str) -> Vec<(usize, String)> {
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

pub(super) fn workspace_src_dirs_except(root: &Path, excluded_crate: &str) -> Vec<PathBuf> {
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

pub(super) fn find_scattered_poison_recoveries(source: &str) -> Vec<(usize, String)> {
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

pub(super) fn find_let_underscore_must_use_allows(source: &str) -> Vec<usize> {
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

pub(super) fn find_boundary_sentinel_refs(
    source: &str,
    check_fn_boundary: bool,
) -> Vec<(usize, String)> {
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
