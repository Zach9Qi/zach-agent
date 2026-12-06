//! `security-redact` 分层与防复制结构测试（ADR-0003、ADR-0020 `G-01` / `G-07`）。
//!
//! 约束：
//! 1. `security-redact` 的全部生产依赖（`[dependencies]` 与 `[target.*.dependencies]`，
//!    含 `package = "..."` 改名与 `-`/`_` 归一化）及传递闭包不得包含 `agent-core`、
//!    存储插件、审批策略、异步运行时、HTTP/TLS、数据库、钥匙串或桌面壳；
//! 2. 除 `crates/security-redact`（及尚未迁入 `provider-common` 的 `provider-*`）外，
//!    全仓生产代码不得重定义底层字符脱敏扫描器 `fn redact_sk_tokens`/`fn redact_prefixed_secret`/
//!    `fn redact_sensitive_text`/`fn is_secret_token_char`。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const FORBIDDEN_DEPS: &[&str] = &[
    "agent-core",
    "storage-sqlite",
    "approval-policy",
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

const FORBIDDEN_SCANNER_FNS: &[&str] = &[
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "redact_sensitive_text",
    "is_secret_token_char",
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

/// 解析单个 `Cargo.toml` 的全部生产依赖（同时采集 `[dependencies]` 与 `[target.*.dependencies]`，
/// 解析 `package = "..."` 重命名并归一化 `-`/`_`，排除 `[dev-dependencies]` 与 `[build-dependencies]`）。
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

fn is_forbidden_dep(name: &str) -> bool {
    let norm = normalize_crate_name(name);
    FORBIDDEN_DEPS
        .iter()
        .any(|&ban| norm == ban || norm.starts_with(&format!("{ban}-")))
}

fn forbidden_in_prod_closure(manifests: &HashMap<String, Vec<String>>, root: &str) -> Vec<String> {
    let root_norm = normalize_crate_name(root);
    let mut offending = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![(root_norm.clone(), root_norm.clone())];
    while let Some((pkg, chain)) = stack.pop() {
        if !seen.insert(pkg.clone()) {
            continue;
        }
        if pkg != root_norm && is_forbidden_dep(&pkg) {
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

fn load_workspace_prod_manifests(root: &Path) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    let crates_dir = root.join("crates");
    for entry in std::fs::read_dir(&crates_dir).expect("读取 crates/ 失败") {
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

/// 去掉单行 `//` 注释，并把字符串与字符字面量内容替换为空格（与 `src-tauri/tests/layering.rs:code_only` 一致，
/// 避免 `'"'`/`'\"'` 字符字面量被误判为字符串起点）。
fn code_only(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            if c == '\\' {
                out.push_str("  ");
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
                out.push(c);
            } else {
                out.push(' ');
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        } else if c == '\'' {
            let len = match (chars.get(i + 1), chars.get(i + 2)) {
                (Some('\\'), _) => chars[i + 2..]
                    .iter()
                    .position(|&ch| ch == '\'')
                    .map(|p| p + 3),
                (Some(_), Some('\'')) => Some(3),
                _ => None,
            };
            if let Some(len) = len {
                out.push_str(&" ".repeat(len));
                i += len;
                continue;
            }
            out.push(c);
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn tokenize_all(source: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let chars: Vec<char> = code_only(line).chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_whitespace() {
                i += 1;
            } else if c.is_alphanumeric() || c == '_' {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                out.push((idx + 1, chars[start..i].iter().collect()));
            } else {
                out.push((idx + 1, c.to_string()));
                i += 1;
            }
        }
    }
    out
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

/// 提取生产代码 token 流：精确跳过被 `#[cfg(test)]` 修饰的单个项（`use ...;` 或 `{ ... }` 块），
/// 不因前置 `#[cfg(test)]` 提前截断整文件扫描。
fn tokenize_prod_source(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_all(source);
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
            // 跳过紧随其后的其他属性（如 #[allow(...)]）。
            while i + 1 < toks.len() && toks[i].1 == "#" && toks[i + 1].1 == "[" {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            // 跳过被修饰的单个语句（至 `;`）或块（至配对 `}`）。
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

fn find_forbidden_scanner_defs(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_prod_source(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].1 == "fn" && FORBIDDEN_SCANNER_FNS.contains(&toks[i + 1].1.as_str()) {
            hits.push((toks[i].0, toks[i + 1].1.clone()));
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

#[test]
fn prod_dep_parser_catches_normal_target_renamed_and_underscore_deps_and_ignores_dev() {
    let mut m = HashMap::new();

    for (label, manifest) in [
        (
            "normal",
            r#"
[package]
name = "security-redact"
[dependencies]
storage-sqlite = { path = "../storage-sqlite" }
"#,
        ),
        (
            "target",
            r#"
[package]
name = "security-redact"
[target.'cfg(windows)'.dependencies]
tokio = "1"
"#,
        ),
        (
            "renamed package",
            r#"
[package]
name = "security-redact"
[dependencies]
db = { package = "storage-sqlite", path = "../storage-sqlite" }
"#,
        ),
        (
            "underscore alias",
            r#"
[package]
name = "security-redact"
[dependencies]
storage_sqlite = { path = "../storage-sqlite" }
"#,
        ),
    ] {
        m.insert("security-redact".to_owned(), parse_prod_deps(manifest));
        assert!(
            !forbidden_in_prod_closure(&m, "security-redact").is_empty(),
            "{label} 违规依赖必须被拦截"
        );
    }

    let allowed_with_dev = r#"
[package]
name = "security-redact"
[dependencies]
serde_json = "1"
[dev-dependencies]
tokio = "1"
"#;
    m.insert(
        "security-redact".to_owned(),
        parse_prod_deps(allowed_with_dev),
    );
    assert!(
        forbidden_in_prod_closure(&m, "security-redact").is_empty(),
        "[dev-dependencies] 不应被误判为生产依赖"
    );
}

#[test]
fn scanner_def_detector_catches_char_literal_and_after_cfg_test_items() {
    let bad = "\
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
        find_forbidden_scanner_defs(bad),
        vec![
            (1, "redact_sensitive_text".to_owned()),
            (2, "redact_sk_tokens".to_owned()),
            (5, "redact_prefixed_secret".to_owned()),
            (8, "is_secret_token_char".to_owned()),
        ]
    );

    let ok = "\
// fn redact_sensitive_text 不应命中注释
pub use security_redact::redact_text as redact_sensitive_text;
pub fn redact_tool_output() {}
#[cfg(test)]
mod tests {
    fn redact_sk_tokens() {}
}
";
    assert!(find_forbidden_scanner_defs(ok).is_empty());
}

#[test]
fn security_redact_has_no_forbidden_prod_dependencies() {
    let manifests = load_workspace_prod_manifests(&workspace_root());
    let hits = forbidden_in_prod_closure(&manifests, "security-redact");
    assert!(
        hits.is_empty(),
        "security-redact 生产依赖不得引入上层/运行时/存储库：{hits:#?}"
    );
}

#[test]
fn no_other_crate_redefines_low_level_secret_scanners() {
    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        // provider-* 遗留扫描器将在 T-046 收口至 provider-common 后纳入全仓扫描。
        if name == "security-redact" || name.starts_with("provider-") {
            continue;
        }
        scan_dirs.push(dir.join("src"));
    }

    let mut offending = Vec::new();
    for dir in scan_dirs {
        for file in rust_files(&dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in find_forbidden_scanner_defs(&source) {
                offending.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "底层凭据扫描器只能定义在 crates/security-redact 中，发现重复定义：{offending:#?}"
    );
}
