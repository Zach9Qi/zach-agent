//! `command-guard` 分层与防复制结构测试（ADR-0003、ADR-0020 `G-01` / `G-07`）。
//!
//! 约束：
//! 1. `G-01`：`command-guard` 全部生产依赖（含 `[target.*.dependencies]`、`package = "..."` 改名与 `-`/`_` 归一化）
//!    及传递闭包不得包含 `agent-core`、`approval-policy`、DB、HTTP、运行时、钥匙串或桌面壳（当前为零生产依赖）；
//! 2. `G-01`：`tool-terminal` 全部生产依赖传递闭包与 `crates/tool-terminal/src/` 去注释源码不得出现 `approval-policy`；
//! 3. `G-07`：除 `crates/command-guard` 外，全仓生产代码不得重定义 `fn has_unquoted_redirection_or_wildcard*`
//!    或 `fn classify_safe_command_prefix*`。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const FORBIDDEN_COMMAND_GUARD_DEPS: &[&str] = &[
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

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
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

/// 剥离 `//` 行注释、嵌套 `/* ... */` 块注释，以及普通/原始字符串与字符字面量内容，按行号输出词法 token。
fn tokenize_code_only(source: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut block_comment_depth = 0usize;
    let mut out = Vec::new();

    while i < len {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if c == '/' && chars.get(i + 1) == Some(&'*') {
                block_comment_depth += 1;
                i += 2;
            } else if c == '*' && chars.get(i + 1) == Some(&'/') {
                block_comment_depth -= 1;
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
            block_comment_depth = 1;
            i += 2;
            continue;
        }
        // 原始字符串 `r"..."` / `r#"..."#` / `br#"..."#`
        if (c == 'r' || (c == 'b' && chars.get(i + 1) == Some(&'r')))
            && let Some(next_i) = try_skip_raw_string(&chars, i, &mut line)
        {
            i = next_i;
            continue;
        }
        // 普通字符串字面量 `"..."`
        if c == '"' {
            i += 1;
            while i < len {
                let ch = chars[i];
                if ch == '\n' {
                    line += 1;
                }
                if ch == '\\' && i + 1 < len {
                    if chars[i + 1] == '\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
                i += 1;
                if ch == '"' {
                    break;
                }
            }
            continue;
        }
        // 字符字面量 `'c'` / `'\''` / `'\x7f'`（保留生命周期 `'a`）
        if c == '\'' {
            let char_lit_len = match (chars.get(i + 1), chars.get(i + 2)) {
                (Some('\\'), _) => chars[i + 2..]
                    .iter()
                    .position(|&ch| ch == '\'' || ch == '\n')
                    .and_then(|p| (chars[i + 2 + p] == '\'').then_some(p + 3)),
                (Some(ch), Some('\'')) if *ch != '\n' => Some(3),
                _ => None,
            };
            if let Some(skip) = char_lit_len {
                i += skip;
                continue;
            }
            out.push((line, "'".to_owned()));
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
            out.push((line, chars[start..i].iter().collect()));
            continue;
        }
        out.push((line, c.to_string()));
        i += 1;
    }

    out
}

fn try_skip_raw_string(chars: &[char], start: usize, line: &mut usize) -> Option<usize> {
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
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(chars.len())
}

fn matching_close(toks: &[(usize, String)], open: usize) -> usize {
    let (left, right) = match toks[open].1.as_str() {
        "[" => ("[", "]"),
        "(" => ("(", ")"),
        _ => ("{", "}"),
    };
    let mut depth = 0usize;
    for (i, (_, t)) in toks.iter().enumerate().skip(open) {
        if t == left {
            depth += 1;
        } else if t == right {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    toks.len()
}

fn tokenize_prod_source(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_code_only(source);
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if toks[i].1 == "#"
            && toks.get(i + 1).is_some_and(|(_, t)| t == "[")
            && toks.get(i + 2).is_some_and(|(_, t)| t == "cfg")
            && toks.get(i + 3).is_some_and(|(_, t)| t == "(")
            && toks.get(i + 4).is_some_and(|(_, t)| t == "test")
            && toks.get(i + 5).is_some_and(|(_, t)| t == ")")
            && toks.get(i + 6).is_some_and(|(_, t)| t == "]")
        {
            i += 7;
            while i + 1 < toks.len() && toks[i].1 == "#" && toks[i + 1].1 == "[" {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            while i < toks.len() {
                if toks[i].1 == ";" {
                    i += 1;
                    break;
                }
                if toks[i].1 == "{" {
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

fn is_forbidden_command_lexer_fn(name: &str) -> bool {
    name.starts_with("has_unquoted_redirection_or_wildcard")
        || name.starts_with("classify_safe_command_prefix")
}

fn find_forbidden_command_lexer_defs(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_prod_source(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].1 == "fn" && is_forbidden_command_lexer_fn(&toks[i + 1].1) {
            hits.push((toks[i].0, toks[i + 1].1.clone()));
        }
    }
    hits
}

fn find_ident_refs(source: &str, ident: &str) -> Vec<usize> {
    tokenize_prod_source(source)
        .into_iter()
        .filter(|(_, t)| t == ident)
        .map(|(line, _)| line)
        .collect()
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

#[test]
fn dependency_and_lexer_detectors_catch_violations_and_allow_clean_samples() {
    let mut manifests = HashMap::new();
    for (label, manifest) in [
        (
            "target table",
            r#"
[package]
name = "tool-terminal"
[target.'cfg(windows)'.dependencies]
approval-policy = { path = "../approval-policy" }
"#,
        ),
        (
            "renamed package",
            r#"
[package]
name = "tool-terminal"
[dependencies]
policy = { package = "approval-policy", path = "../approval-policy" }
"#,
        ),
        (
            "underscore alias",
            r#"
[package]
name = "tool-terminal"
[dependencies]
approval_policy = { path = "../approval-policy" }
"#,
        ),
    ] {
        manifests.insert("tool-terminal".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "tool-terminal", &["approval-policy"]).is_empty(),
            "{label} 引入 approval-policy 必须被拦截"
        );
    }

    // 传递依赖拦截
    manifests.insert("tool-terminal".to_owned(), vec!["helper".to_owned()]);
    manifests.insert("helper".to_owned(), vec!["approval-policy".to_owned()]);
    assert_eq!(
        closure_hits(&manifests, "tool-terminal", &["approval-policy"]),
        vec!["tool-terminal -> helper -> approval-policy".to_owned()]
    );

    // 仅 [dev-dependencies] 保留 approval-policy 允许通过
    manifests.insert(
        "tool-terminal".to_owned(),
        parse_prod_deps(
            r#"
[package]
name = "tool-terminal"
[dependencies]
command-guard = { path = "../command-guard" }
[dev-dependencies]
approval-policy = { path = "../approval-policy" }
"#,
        ),
    );
    assert!(closure_hits(&manifests, "tool-terminal", &["approval-policy"]).is_empty());

    // command-guard 引入禁用依赖必须被拦截
    manifests.insert(
        "command-guard".to_owned(),
        parse_prod_deps(
            r#"
[package]
name = "command-guard"
[target.'cfg(unix)'.dependencies]
core_pkg = { package = "agent-core", path = "../agent-core" }
"#,
        ),
    );
    assert!(
        !closure_hits(&manifests, "command-guard", FORBIDDEN_COMMAND_GUARD_DEPS).is_empty(),
        "command-guard 引入 agent-core 必须被拦截"
    );

    // G-07 正/负向源码检测
    let bad_helpers = "\
let q = '\"'; pub fn has_unquoted_redirection_or_wildcard_for() {}
/* 块注释 */ fn has_unquoted_redirection_or_wildcard_custom() {}
#[cfg(test)]
use approval_policy::PolicyConfig;
pub(crate) fn classify_safe_command_prefix() {}
";
    assert_eq!(
        find_forbidden_command_lexer_defs(bad_helpers),
        vec![
            (1, "has_unquoted_redirection_or_wildcard_for".to_owned()),
            (2, "has_unquoted_redirection_or_wildcard_custom".to_owned()),
            (5, "classify_safe_command_prefix".to_owned()),
        ]
    );
    let clean_helpers = "\
// fn has_unquoted_redirection_or_wildcard() {}
/* fn classify_safe_command_prefix_for() {} */
pub use command_guard::{has_unquoted_redirection_or_wildcard, classify_safe_command_prefix};
let note = r#\"fn has_unquoted_redirection_or_wildcard() {}\"#;
#[cfg(test)]
mod t { fn has_unquoted_redirection_or_wildcard() {} }
";
    assert!(find_forbidden_command_lexer_defs(clean_helpers).is_empty());

    assert_eq!(
        find_ident_refs(
            "let q = '\"'; use approval_policy::PolicyError;\n#[cfg(test)]\nuse approval_policy::PolicyConfig;\n// approval_policy\n",
            "approval_policy"
        ),
        vec![1]
    );
}

#[test]
fn command_guard_and_tool_terminal_prod_closures_are_clean() {
    let manifests = load_workspace_prod_manifests(&workspace_root());
    assert!(
        manifests.contains_key("command-guard"),
        "工作区清单必须包含 command-guard"
    );
    assert!(
        manifests.contains_key("tool-terminal"),
        "工作区清单必须包含 tool-terminal"
    );
    assert!(
        manifests.contains_key("zach-agent"),
        "工作区清单必须纳入 src-tauri/Cargo.toml"
    );

    let guard_hits = closure_hits(&manifests, "command-guard", FORBIDDEN_COMMAND_GUARD_DEPS);
    assert!(
        guard_hits.is_empty(),
        "command-guard 生产依赖不得包含上层、运行时或 IO/DB 库：{guard_hits:#?}"
    );
    assert!(
        manifests["command-guard"].is_empty(),
        "command-guard 应保持零生产依赖，实际：{:?}",
        manifests["command-guard"]
    );

    let term_hits = closure_hits(&manifests, "tool-terminal", &["approval-policy"]);
    assert!(
        term_hits.is_empty(),
        "tool-terminal 生产依赖闭包不得包含 approval-policy：{term_hits:#?}"
    );

    let mut source_hits = Vec::new();
    let term_files = rust_files(&workspace_root().join("crates/tool-terminal/src"));
    assert!(
        !term_files.is_empty(),
        "crates/tool-terminal/src 源码文件列表不应为空"
    );
    for file in term_files {
        let src = std::fs::read_to_string(&file).expect("读取源码失败");
        for line in find_ident_refs(&src, "approval_policy") {
            source_hits.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(
        source_hits.is_empty(),
        "crates/tool-terminal/src 生产代码不得引用 approval_policy：{source_hits:#?}"
    );
}

#[test]
fn no_other_crate_redefines_command_guard_lexer_or_whitelist_helpers() {
    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.file_name().and_then(|n| n.to_str()) == Some("command-guard") {
            continue;
        }
        scan_dirs.push(dir.join("src"));
    }

    let mut scanned = 0usize;
    let mut offending = Vec::new();
    for dir in scan_dirs {
        for file in rust_files(&dir) {
            scanned += 1;
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in find_forbidden_command_lexer_defs(&src) {
                offending.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(scanned > 0, "未扫描到任何工作区源码文件");
    assert!(
        offending.is_empty(),
        "跨平台命令词法与安全前缀分类只能定义在 crates/command-guard 中，发现重复定义：{offending:#?}"
    );
}
