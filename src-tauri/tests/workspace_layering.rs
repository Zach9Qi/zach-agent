//! 工作区级分层、依赖方向与反复制统一结构守卫（ADR-0003、ADR-0020 `G-01` / `G-07` / `G-08` / `G-11`）。
//!
//! 统一替代原分散在 `crates/{approval-policy,command-guard,provider-common,security-redact,workspace-sandbox}/tests/layering.rs`
//! 的 5 份重复清单解析与去注释词法器，共享单份实现并随 `src-tauri` 的 `integration` 二进制执行。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const FORBIDDEN_BASE_CRATE_DEPS: &[&str] = &[
    "agent-core",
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
];

const BUILTIN_TOOL_LITERALS: &[&str] = &[
    "file_read",
    "file_list",
    "file_write",
    "file_edit",
    "terminal_exec",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    StrLit(String),
    Punct(char),
}

#[derive(Debug, Clone)]
struct Tok {
    line: usize,
    kind: TokKind,
}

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

fn try_parse_raw_string(chars: &[char], start: usize, line: &mut usize) -> Option<(usize, String)> {
    let mut i = if chars[start] == 'b' {
        start + 2
    } else {
        start + 1
    };
    let mut hashes = 0usize;
    while i < chars.len() && chars[i] == '#' {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    let body_start = i;
    while i < chars.len() {
        if chars[i] == '\n' {
            *line += 1;
        }
        if chars[i] == '"' {
            let mut matched = 0usize;
            while matched < hashes && chars.get(i + 1 + matched) == Some(&'#') {
                matched += 1;
            }
            if matched == hashes {
                let body: String = chars[body_start..i].iter().collect();
                return Some((i + 1 + hashes, body));
            }
        }
        i += 1;
    }
    let body: String = chars[body_start..].iter().collect();
    Some((chars.len(), body))
}

fn skip_quoted_string(chars: &[char], start: usize, line: &mut usize) -> (usize, String) {
    let mut i = start;
    let mut body = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            *line += 1;
        }
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '\n' {
                *line += 1;
            }
            body.push(next);
            i += 2;
            continue;
        }
        i += 1;
        if ch == '"' {
            break;
        }
        body.push(ch);
    }
    (i, body)
}

fn char_literal_len(chars: &[char], start: usize) -> Option<usize> {
    match (chars.get(start + 1), chars.get(start + 2)) {
        (Some('\\'), _) => chars[start + 2..]
            .iter()
            .position(|&ch| ch == '\'' || ch == '\n')
            .and_then(|p| (chars[start + 2 + p] == '\'').then_some(p + 3)),
        (Some(ch), Some('\'')) if *ch != '\n' => Some(3),
        _ => None,
    }
}

/// 剥离 `//` 行注释、嵌套 `/* ... */` 块注释与字符字面量，区分标识符、字符串字面量与标点。
fn tokenize_source(source: &str) -> Vec<Tok> {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut block_depth = 0usize;
    let mut out = Vec::new();

    while i < len {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if block_depth > 0 {
            if c == '/' && chars.get(i + 1) == Some(&'*') {
                block_depth += 1;
                i += 2;
            } else if c == '*' && chars.get(i + 1) == Some(&'/') {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            block_depth = 1;
            i += 2;
            continue;
        }
        if c == 'r' || (c == 'b' && chars.get(i + 1) == Some(&'r')) {
            let start_line = line;
            if let Some((next_i, body)) = try_parse_raw_string(&chars, i, &mut line) {
                out.push(Tok {
                    line: start_line,
                    kind: TokKind::StrLit(body),
                });
                i = next_i;
                continue;
            }
        }
        if c == '"' || (c == 'b' && chars.get(i + 1) == Some(&'"')) {
            let start_line = line;
            let content_start = if c == 'b' { i + 2 } else { i + 1 };
            let (next_i, body) = skip_quoted_string(&chars, content_start, &mut line);
            out.push(Tok {
                line: start_line,
                kind: TokKind::StrLit(body),
            });
            i = next_i;
            continue;
        }
        if c == '\'' {
            if let Some(skip) = char_literal_len(&chars, i) {
                i += skip;
                continue;
            }
            out.push(Tok {
                line,
                kind: TokKind::Punct('\''),
            });
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok {
                line,
                kind: TokKind::Ident(chars[start..i].iter().collect()),
            });
            continue;
        }
        out.push(Tok {
            line,
            kind: TokKind::Punct(c),
        });
        i += 1;
    }

    out
}

fn matching_close(toks: &[Tok], open: usize) -> usize {
    let (left, right) = match toks[open].kind {
        TokKind::Punct('[') => ('[', ']'),
        TokKind::Punct('(') => ('(', ')'),
        _ => ('{', '}'),
    };
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(open) {
        if tok.kind == TokKind::Punct(left) {
            depth += 1;
        } else if tok.kind == TokKind::Punct(right) {
            depth -= 1;
            if depth == 0 {
                return idx;
            }
        }
    }
    toks.len()
}

fn is_cfg_test_attr(toks: &[Tok], i: usize) -> bool {
    toks[i].kind == TokKind::Punct('#')
        && toks
            .get(i + 1)
            .is_some_and(|t| t.kind == TokKind::Punct('['))
        && toks
            .get(i + 2)
            .is_some_and(|t| t.kind == TokKind::Ident("cfg".to_owned()))
        && toks
            .get(i + 3)
            .is_some_and(|t| t.kind == TokKind::Punct('('))
        && toks
            .get(i + 4)
            .is_some_and(|t| t.kind == TokKind::Ident("test".to_owned()))
        && toks
            .get(i + 5)
            .is_some_and(|t| t.kind == TokKind::Punct(')'))
        && toks
            .get(i + 6)
            .is_some_and(|t| t.kind == TokKind::Punct(']'))
}

/// 提取生产代码 token 流：精确跳过被 `#[cfg(test)]` 修饰的单个语句或块。
fn prod_tokens(source: &str) -> Vec<Tok> {
    let toks = tokenize_source(source);
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        if is_cfg_test_attr(&toks, i) {
            i += 7;
            while i + 1 < toks.len()
                && toks[i].kind == TokKind::Punct('#')
                && toks[i + 1].kind == TokKind::Punct('[')
            {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            while i < toks.len() {
                if toks[i].kind == TokKind::Punct(';') {
                    i += 1;
                    break;
                }
                if toks[i].kind == TokKind::Punct('{') {
                    i = matching_close(&toks, i).saturating_add(1);
                    break;
                }
                i += 1;
            }
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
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

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !dir.is_dir() {
        return files;
    }
    for entry in std::fs::read_dir(dir).expect("读取目录失败") {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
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
            "let q = '\"'; fn strip_display_path() {}\n#[cfg(test)]\nuse std::fmt;\nfn is_windows_drive_absolute() {}\n",
            |n| FORBIDDEN_PATH_HELPER_FNS.contains(&n)
        ),
        vec![
            (1, "strip_display_path".to_owned()),
            (4, "is_windows_drive_absolute".to_owned()),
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
";
    assert_eq!(
        find_fn_defs_matching(bad_provider, |n| FORBIDDEN_SHARED_PROVIDER_FNS.contains(&n)),
        vec![
            (1, "is_retryable_status".to_owned()),
            (4, "parse_retry_after".to_owned()),
            (7, "normalize_model_id".to_owned()),
            (8, "redact_tokens".to_owned()),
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
        manifests["zach-agent"]
            .iter()
            .any(|d| d == "provider-common"),
        "src-tauri/Cargo.toml 生产依赖必须包含 provider-common（用于复用 MAX_MODEL_ID_CHARS）"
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
    let mut const_scan_dirs = vec![root.join("src-tauri/src")];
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
