//! 微内核分层的结构测试：agent-core 不得直接或间接依赖桌面壳与 UI 层。
//!
//! `manifest.rs` 只看本 crate 的 Cargo.toml，挡不住“经由另一个 crate 间接引入 tauri”
//! 和“源码里写了 `use tauri::...`”这两种情况，这里补上。每条检查都先用故意违规的样例
//! 证明它拦得住，再对真实代码断言干净，免得检查本身写错时永远是绿的。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::Table;

// 取自本 crate 的 Cargo.toml，改名后检查自动跟上，不会因为常量过期而查不到任何东西。
const CORE: &str = env!("CARGO_PKG_NAME");

/// 微内核不得出现在依赖闭包里的 crate：桌面壳本身、Tauri 全家与它的窗口/WebView 层。
fn is_forbidden_crate(name: &str) -> bool {
    name == "zach-agent" || name.starts_with("tauri") || name == "wry" || name == "tao"
}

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
    assert!(
        deps.contains_key(root),
        "Cargo.lock 里找不到 {root}：crate 改名或移出 workspace 后要同步本检查，否则闭包为空会假阴性通过"
    );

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
/// 只认代码里的路径写法（`tauri::`、`tauri_runtime::`、`use tauri`、`extern crate tauri`）。
/// 先去掉注释和字符串内容，文档或日志文案里提到 tauri 不算违规。
fn forbidden_uses(source: &str) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| references_forbidden_root(&code_only(line)))
        .map(|(index, line)| (index + 1, line.trim().to_owned()))
        .collect()
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// crate 名在代码里用下划线形式；tauri 生态的子 crate（tauri-runtime 等）写作 `tauri_xxx`。
fn is_forbidden_root(ident: &str) -> bool {
    matches!(ident, "tauri" | "wry" | "tao" | "zach_agent_lib") || ident.starts_with("tauri_")
}

/// 去掉行尾 `//` 注释，并把字符串字面量的内容替换为空格。
/// 只处理单行内的普通字符串和字符字面量，跨行字符串仍可能误报（见 ADR-0003）。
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
            // 字符字面量 '"' 或 '\"' 不能让后面的代码被当成字符串；生命周期 'a 原样保留。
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

fn references_forbidden_root(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !is_ident(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_ident(chars[i]) {
            i += 1;
        }
        let ident: String = chars[start..i].iter().collect();
        if is_forbidden_root(&ident) && is_path_root(code, &chars, start, i) {
            return true;
        }
    }
    false
}

/// `chars[start..end]` 处的标识符是否作为 crate 路径根被引用。
fn is_path_root(code: &str, chars: &[char], start: usize, end: usize) -> bool {
    let before: String = chars[..start].iter().collect();
    let before = before.trim_end();
    // `foo::tauri::x` 里的 tauri 是 foo 的子模块，不是 crate；`::tauri::x` 才是。
    if let Some(head) = before.strip_suffix("::")
        && head.trim_end().chars().next_back().is_some_and(is_ident)
    {
        return false;
    }
    let after: String = chars[end..].iter().collect();
    if after.trim_start().starts_with("::") {
        return true;
    }
    // `use tauri;`、`use tauri as t;`、`extern crate tauri;`、`use {std::io, tao};` 这类不带 `::` 的写法。
    let prefix = before.trim_end_matches("::").trim_end();
    prefix.ends_with("use")
        || prefix.ends_with("crate")
        || (code.contains("use") && (prefix.ends_with('{') || prefix.ends_with(',')))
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
fn source_check_catches_tauri_subcrates() {
    // 审查 T-002 首轮：tauri 生态的子 crate 在代码里写作 tauri_xxx。
    let sample = "\
#[cfg(feature = \"desktop\")] use tauri_runtime::Runtime;
use tauri_plugin_shell::ShellExt;
let x = ::tauri_utils::config::Config::default();
";
    let lines: Vec<usize> = forbidden_uses(sample).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines, [1, 2, 3]);
}

#[test]
fn source_check_ignores_trailing_comments_and_strings() {
    let sample = "\
pub trait Tool {} // 由 tauri::Builder 注入
let msg = \"use tauri::AppHandle\";
let tauri_free = 1;
let p = foo::tauri::bar();
";
    assert!(
        forbidden_uses(sample).is_empty(),
        "{:?}",
        forbidden_uses(sample)
    );
}

#[test]
#[should_panic(expected = "Cargo.lock 里找不到")]
fn closure_check_rejects_missing_root() {
    // crate 改名而常量没跟上时，闭包为空会让检查假阴性通过，必须直接失败。
    let lock: Table = "[[package]]\nname = \"renamed-core\"\n".parse().unwrap();
    forbidden_in_closure(&lock, CORE);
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
