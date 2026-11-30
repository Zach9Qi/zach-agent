//! 微内核分层的结构测试：agent-core 不得直接或间接依赖桌面壳与 UI 层。
//!
//! `manifest.rs` 只看本 crate 的 Cargo.toml，挡不住“经由另一个 crate 间接引入 tauri”
//! 和“源码里写了 `use tauri::...`”这两种情况，这里补上。每条检查都先用故意违规的样例
//! 证明它拦得住，再对真实代码断言干净，免得检查本身写错时永远是绿的。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::Table;

const CORE: &str = "agent-core";

/// 微内核不得出现在依赖闭包里的 crate：桌面壳本身、Tauri 全家与它的窗口/WebView 层。
fn is_forbidden_crate(name: &str) -> bool {
    name == "zach-agent" || name.starts_with("tauri") || name == "wry" || name == "tao"
}

/// 源码里不得出现的路径根（crate 名在代码里用下划线形式）。
const FORBIDDEN_PATH_ROOTS: [&str; 4] = ["tauri", "wry", "tao", "zach_agent_lib"];

const FIX_HINT: &str = "微内核不得依赖桌面壳：agent-core 只定义 Trait 与事件，\
     需要 Tauri 能力时在 agent-core 里声明 Trait，由 src-tauri 实现并注入";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// 从 Cargo.lock 计算 `root` 的传递依赖闭包，返回其中被禁止的 crate 及引入路径。
///
/// Cargo.lock 不区分依赖种类和目标平台，得到的是超集：宁可误报，也不放过间接引入。
fn forbidden_in_closure(lock: &Table, root: &str) -> Vec<String> {
    let packages = lock
        .get("package")
        .and_then(|v| v.as_array())
        .expect("Cargo.lock 缺少 [[package]]");
    let mut deps: HashMap<&str, Vec<&str>> = HashMap::new();
    for pkg in packages {
        let Some(name) = pkg.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let list = pkg
            .get("dependencies")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|d| d.as_str())
                    // 同名多版本时条目写成 "name version"，只取名字。
                    .map(|d| d.split(' ').next().unwrap_or(d))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        deps.entry(name).or_default().extend(list);
    }

    let mut offending = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![(root, root.to_owned())];
    while let Some((name, chain)) = stack.pop() {
        if !seen.insert(name) {
            continue;
        }
        if name != root && is_forbidden_crate(name) {
            // 只报每条链上第一个被禁止的 crate，tauri 自己的几十个子依赖对修复没有帮助。
            offending.push(chain);
            continue;
        }
        for dep in deps.get(name).into_iter().flatten() {
            stack.push((dep, format!("{chain} -> {dep}")));
        }
    }
    offending.sort();
    offending
}

/// 在一段 Rust 源码里找出引用禁止 crate 的行，返回 (行号, 行内容)。
///
/// 只认代码里的路径写法（`tauri::`、`use tauri`、`extern crate tauri`），
/// 跳过注释行，文档里提到 “Tauri” 不算违规。
fn forbidden_uses(source: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        if FORBIDDEN_PATH_ROOTS
            .iter()
            .any(|root| references_root(code, root))
        {
            hits.push((index + 1, line.trim().to_owned()));
        }
    }
    hits
}

fn references_root(code: &str, root: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(root).any(|(start, _)| {
        let before = code[..start].chars().next_back();
        if before.is_some_and(is_ident) {
            return false;
        }
        let rest = &code[start + root.len()..];
        if rest.starts_with("::") {
            return true;
        }
        // `use tauri;`、`use tauri as t;`、`extern crate tauri;` 这类不带 `::` 的写法。
        let after_ok = rest.chars().next().is_none_or(|c| !is_ident(c));
        let prefix = code[..start].trim_end().trim_end_matches("::").trim_end();
        after_ok
            && (prefix.ends_with("use")
                || prefix.ends_with("crate")
                || prefix.ends_with('{')
                || prefix.ends_with(','))
    })
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("读取 {dir:?} 失败：{e}"));
    for entry in entries {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn closure_check_catches_direct_and_indirect_tauri() {
    let lock: Table = r#"
        [[package]]
        name = "agent-core"
        dependencies = ["helper", "serde"]

        [[package]]
        name = "helper"
        dependencies = ["tauri-runtime 2.0.0"]

        [[package]]
        name = "tauri-runtime"
        version = "2.0.0"

        [[package]]
        name = "serde"
    "#
    .parse()
    .unwrap();
    assert_eq!(
        forbidden_in_closure(&lock, CORE),
        ["agent-core -> helper -> tauri-runtime"]
    );

    let direct: Table = r#"
        [[package]]
        name = "agent-core"
        dependencies = ["zach-agent", "wry"]
    "#
    .parse()
    .unwrap();
    assert_eq!(
        forbidden_in_closure(&direct, CORE),
        ["agent-core -> wry", "agent-core -> zach-agent"]
    );
}

#[test]
fn closure_check_ignores_unrelated_crates() {
    let lock: Table = r#"
        [[package]]
        name = "agent-core"
        dependencies = ["toml", "mytauri"]

        [[package]]
        name = "toml"
        dependencies = ["serde"]

        [[package]]
        name = "zach-agent"
        dependencies = ["agent-core", "tauri"]
    "#
    .parse()
    .unwrap();
    // 名字里含 tauri 但不以它开头的 crate 不算；桌面壳依赖内核是允许的方向，不能反算到内核头上。
    assert!(forbidden_in_closure(&lock, CORE).is_empty());
}

#[test]
fn source_check_catches_tauri_paths() {
    let sample = "\
use tauri::AppHandle;
use std::fmt;
pub fn f() { ::tauri::async_runtime::spawn(async {}); }
extern crate wry;
use {std::io, tao};
use zach_agent_lib::app_info;
";
    let lines: Vec<usize> = forbidden_uses(sample).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines, [1, 3, 4, 5, 6]);
}

#[test]
fn source_check_ignores_comments_and_similar_names() {
    let sample = "\
//! 内核不依赖 Tauri，也不 use tauri::AppHandle。
// tauri::Builder 只出现在注释里
let tauri_free = 1;
let my_tauri = mytauri::x();
let s = \"Tauri\";
";
    assert!(
        forbidden_uses(sample).is_empty(),
        "{:?}",
        forbidden_uses(sample)
    );
}

#[test]
fn agent_core_dependency_closure_has_no_desktop_shell() {
    let path = workspace_root().join("Cargo.lock");
    let lock: Table = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读取 {path:?} 失败：{e}"))
        .parse()
        .expect("Cargo.lock 不是合法 TOML");
    let offending = forbidden_in_closure(&lock, CORE);
    assert!(offending.is_empty(), "{FIX_HINT}。依赖链：{offending:#?}");
}

#[test]
fn agent_core_sources_do_not_reference_desktop_shell() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offending = Vec::new();
    for file in rust_files(&src) {
        let text = std::fs::read_to_string(&file).expect("读取源码失败");
        for (line, code) in forbidden_uses(&text) {
            offending.push(format!("{}:{line}: {code}", file.display()));
        }
    }
    assert!(offending.is_empty(), "{FIX_HINT}。违规位置：{offending:#?}");
}
