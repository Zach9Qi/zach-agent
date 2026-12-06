//! `workspace-sandbox` 分层与防复制结构测试（ADR-0003、ADR-0020 `G-01` / `G-07`）。
//!
//! 约束：
//! 1. `workspace-sandbox` 全部生产依赖（含 `[target.*.dependencies]`、`package = "..."` 改名与 `-`/`_` 归一化）
//!    不得引入上层 crate、DB、HTTP、运行时或桌面壳；
//! 2. `tool-fs` 全部生产依赖传递闭包与 `crates/tool-fs/src/` 源码不得出现 `approval-policy`；
//! 3. 除 `crates/workspace-sandbox` 外，全仓生产代码不得重定义路径沙箱核心函数
//!    `fn strip_display_path`、`fn matches_inside_path_pattern`、`fn matches_outside_path_pattern`、`fn is_windows_drive_absolute`。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const FORBIDDEN_SANDBOX_DEPS: &[&str] = &[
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
    "keyring",
];

const FORBIDDEN_PATH_HELPER_FNS: &[&str] = &[
    "strip_display_path",
    "matches_inside_path_pattern",
    "matches_outside_path_pattern",
    "is_windows_drive_absolute",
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

/// 去掉单行 `//` 注释，并把字符串与字符字面量内容替换为空格，避免 `'"'`/`'\"'` 触发误吞。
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

fn find_forbidden_helper_defs(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_prod_source(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].1 == "fn" && FORBIDDEN_PATH_HELPER_FNS.contains(&toks[i + 1].1.as_str()) {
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
fn dependency_and_helper_detectors_catch_violations_and_allow_clean_samples() {
    let mut manifests = HashMap::new();
    for (label, manifest) in [
        (
            "target table",
            r#"
[package]
name = "tool-fs"
[target.'cfg(windows)'.dependencies]
approval-policy = { path = "../approval-policy" }
"#,
        ),
        (
            "renamed package",
            r#"
[package]
name = "tool-fs"
[dependencies]
policy = { package = "approval-policy", path = "../approval-policy" }
"#,
        ),
        (
            "underscore alias",
            r#"
[package]
name = "tool-fs"
[dependencies]
approval_policy = { path = "../approval-policy" }
"#,
        ),
    ] {
        manifests.insert("tool-fs".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "tool-fs", &["approval-policy"]).is_empty(),
            "{label} 引入 approval-policy 必须被拦截"
        );
    }

    manifests.insert(
        "tool-fs".to_owned(),
        parse_prod_deps(
            r#"
[package]
name = "tool-fs"
[dependencies]
workspace-sandbox = { path = "../workspace-sandbox" }
[dev-dependencies]
approval-policy = { path = "../approval-policy" }
"#,
        ),
    );
    assert!(closure_hits(&manifests, "tool-fs", &["approval-policy"]).is_empty());

    let bad_helpers = "\
let q = '\"'; fn strip_display_path() {}
#[cfg(test)]
use std::fmt;
fn is_windows_drive_absolute() {}
";
    assert_eq!(
        find_forbidden_helper_defs(bad_helpers),
        vec![
            (1, "strip_display_path".to_owned()),
            (4, "is_windows_drive_absolute".to_owned()),
        ]
    );
    assert!(
        find_forbidden_helper_defs(
            "// fn strip_display_path 注释\npub use workspace_sandbox::strip_display_path;\n#[cfg(test)]\nmod t { fn strip_display_path() {} }\n"
        )
        .is_empty()
    );
    assert_eq!(
        find_ident_refs(
            "let q = '\"'; use approval_policy::PolicyError;\n#[cfg(test)]\nuse approval_policy::PolicyConfig;\n// approval_policy\n",
            "approval_policy"
        ),
        vec![1]
    );
}

#[test]
fn workspace_sandbox_and_tool_fs_prod_closures_are_clean() {
    let manifests = load_workspace_prod_manifests(&workspace_root());
    assert!(
        manifests.contains_key("zach-agent"),
        "工作区清单必须纳入 src-tauri/Cargo.toml"
    );

    let sandbox_hits = closure_hits(&manifests, "workspace-sandbox", FORBIDDEN_SANDBOX_DEPS);
    assert!(
        sandbox_hits.is_empty(),
        "workspace-sandbox 生产依赖不得包含上层或 IO/DB 库：{sandbox_hits:#?}"
    );

    let tool_fs_hits = closure_hits(&manifests, "tool-fs", &["approval-policy"]);
    assert!(
        tool_fs_hits.is_empty(),
        "tool-fs 生产依赖不得包含 approval-policy：{tool_fs_hits:#?}"
    );

    let mut source_hits = Vec::new();
    for file in rust_files(&workspace_root().join("crates/tool-fs/src")) {
        let src = std::fs::read_to_string(&file).expect("读取源码失败");
        for line in find_ident_refs(&src, "approval_policy") {
            source_hits.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(
        source_hits.is_empty(),
        "crates/tool-fs/src 生产代码不得引用 approval_policy：{source_hits:#?}"
    );
}

#[test]
fn no_other_crate_redefines_workspace_sandbox_path_helpers() {
    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.file_name().and_then(|n| n.to_str()) == Some("workspace-sandbox") {
            continue;
        }
        scan_dirs.push(dir.join("src"));
    }

    let mut offending = Vec::new();
    for dir in scan_dirs {
        for file in rust_files(&dir) {
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in find_forbidden_helper_defs(&src) {
                offending.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "路径归一化与禁用模式匹配只能定义在 crates/workspace-sandbox 中，发现重复定义：{offending:#?}"
    );
}
