//! 微内核分层的结构测试：agent-core 不得直接或间接依赖桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库。
//!
//! `manifest.rs` 只看本 crate 的 Cargo.toml，挡不住“经由另一个 crate 间接引入禁用依赖”
//! 和“源码里写了 `use ...`”这两种情况，这里补上。每条检查都先用故意违规的样例
//! 证明它拦得住，再对真实代码断言干净，免得检查本身写错时永远是绿的。

use super::common;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::Table;

// 取自本 crate 的 Cargo.toml，改名后检查自动跟上，不会因为常量过期而查不到任何东西。
const CORE: &str = env!("CARGO_PKG_NAME");

const FIX_HINT: &str = "微内核不得依赖桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库：\
     agent-core 只定义 IR、Trait 与事件，具体能力由外部插件 crate 或 src-tauri 实现并注入";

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
        if name != root && common::is_forbidden_crate(name) {
            // 只报每条链上第一个被禁止的 crate，子依赖对修复没有帮助。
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

/// 最小化的 Rust 源码扫描辅助（仅剥离注释、字符与字符串字面量，产出带 1-based 行号的标识符/标点流）。
fn skip_quoted_or_raw_string(chars: &[char], start: usize, line: &mut usize) -> Option<usize> {
    let c = chars[start];
    if c == 'r' || (matches!(c, 'b' | 'c') && chars.get(start + 1) == Some(&'r')) {
        if start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            return None;
        }
        let mut i = if c == 'r' { start + 1 } else { start + 2 };
        let mut hashes = 0usize;
        while chars.get(i) == Some(&'#') {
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
            if chars[i] == '"' && (0..hashes).all(|k| chars.get(i + 1 + k) == Some(&'#')) {
                return Some(i + 1 + hashes);
            }
            i += 1;
        }
        return Some(chars.len());
    }
    if c == '"' || (matches!(c, 'b' | 'c') && chars.get(start + 1) == Some(&'"')) {
        let mut i = if c == '"' { start + 1 } else { start + 2 };
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\n' {
                *line += 1;
            }
            if ch == '\\' && i + 1 < chars.len() {
                if chars[i + 1] == '\n' {
                    *line += 1;
                }
                i += 2;
                continue;
            }
            i += 1;
            if ch == '"' {
                break;
            }
        }
        return Some(i);
    }
    None
}

fn char_literal_len(chars: &[char], start: usize) -> Option<usize> {
    match (chars.get(start + 1), chars.get(start + 2)) {
        (Some('\\'), Some(esc)) if *esc != '\n' => chars[start + 3..]
            .iter()
            .position(|&ch| ch == '\'' || ch == '\n')
            .and_then(|p| (chars[start + 3 + p] == '\'').then_some(p + 4)),
        (Some(ch), Some('\'')) if *ch != '\n' && *ch != '\'' => Some(3),
        _ => None,
    }
}

fn code_tokens(source: &str) -> Vec<(usize, String)> {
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
        if let Some(next_i) = skip_quoted_or_raw_string(&chars, i, &mut line) {
            i = next_i;
            continue;
        }
        if c == 'b'
            && !(i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
            && chars.get(i + 1) == Some(&'\'')
            && let Some(skip) = char_literal_len(&chars, i + 1)
        {
            i += 1 + skip;
            continue;
        }
        if c == '\''
            && let Some(skip) = char_literal_len(&chars, i)
        {
            i += skip;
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
        if c == ':' && chars.get(i + 1) == Some(&':') {
            out.push((line, "::".to_owned()));
            i += 2;
            continue;
        }
        out.push((line, c.to_string()));
        i += 1;
    }
    out
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !dir.is_dir() {
        return files;
    }
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("读取 {dir:?} 失败：{e}")) {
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

/// 在一段 Rust 源码里找出引用禁止 crate 的行，返回 (行号, 行内容)。
///
/// 剥离注释与字面量（保留 `#[cfg(test)]` 内容，确保内核内联单测也受约束），
/// 识别 `tokio::`、`::tokio::`、`use tokio;`、`extern crate h2;` 以及单行/多行顶层分组导入 `use { ... }`。
fn forbidden_uses(source: &str) -> Vec<(usize, String)> {
    let toks = code_tokens(source);
    let raw_lines: Vec<&str> = source.lines().collect();
    let mut state = UseScanState::default();
    let mut hits: Vec<(usize, String)> = Vec::new();

    for idx in 0..toks.len() {
        let (line, tok) = &toks[idx];
        let prev = idx.checked_sub(1).map(|p| toks[p].1.as_str());
        let prev2 = idx.checked_sub(2).map(|p| toks[p].1.as_str());
        let next = toks.get(idx + 1).map(|t| t.1.as_str());

        if tok == "use" {
            if !matches!(prev, Some("::" | ".")) {
                state.in_use = true;
                state.expect_top_level_brace = true;
            }
            continue;
        }

        if is_ident_str(tok) {
            if common::is_forbidden_source_root(tok)
                && is_path_root_token(prev, prev2, next, state.in_top_level_use_group())
                && hits.last().is_none_or(|(l, _)| *l != *line)
            {
                let raw = raw_lines
                    .get(line.saturating_sub(1))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                hits.push((*line, raw));
            }
            if state.in_use {
                state.expect_top_level_brace = false;
            }
            continue;
        }

        if state.in_use {
            match tok.as_str() {
                "{" => {
                    state.use_braces.push(state.expect_top_level_brace);
                    state.expect_top_level_brace = false;
                }
                "}" => {
                    state.use_braces.pop();
                    state.expect_top_level_brace = false;
                }
                ";" if state.use_braces.is_empty() => {
                    state.in_use = false;
                    state.expect_top_level_brace = false;
                }
                "::" => {}
                _ => {
                    state.expect_top_level_brace = false;
                }
            }
        }
    }
    hits
}

#[derive(Default)]
struct UseScanState {
    in_use: bool,
    expect_top_level_brace: bool,
    use_braces: Vec<bool>,
}

impl UseScanState {
    fn in_top_level_use_group(&self) -> bool {
        self.use_braces.last().copied().unwrap_or(false)
    }
}

fn is_ident_str(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_path_prefix_segment(s: &str) -> bool {
    is_ident_str(s)
        && !matches!(
            s,
            "use"
                | "pub"
                | "return"
                | "break"
                | "continue"
                | "else"
                | "in"
                | "as"
                | "if"
                | "while"
                | "for"
                | "loop"
                | "match"
                | "unsafe"
                | "async"
                | "await"
                | "move"
                | "yield"
                | "const"
                | "static"
                | "let"
                | "mut"
                | "ref"
                | "type"
                | "where"
                | "struct"
                | "enum"
                | "trait"
                | "impl"
                | "fn"
                | "mod"
                | "extern"
                | "dyn"
                | "true"
                | "false"
        )
}

/// 判定当前标识符 token 是否作为 crate 路径根被引用。
fn is_path_root_token(
    prev: Option<&str>,
    prev2: Option<&str>,
    next: Option<&str>,
    in_top_level_use_group: bool,
) -> bool {
    if prev == Some("::") {
        if prev2.is_some_and(is_path_prefix_segment) || prev2 == Some(">") {
            return false;
        }
        return true;
    }
    if next == Some("::") {
        return true;
    }
    if prev == Some("use") && !matches!(prev2, Some("::" | ".")) {
        return true;
    }
    if prev == Some("crate") && prev2 == Some("extern") {
        return true;
    }
    in_top_level_use_group && matches!(prev, Some("::" | "{" | ","))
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
    // 审查 T-002 首轮 + T-105 审查：tauri 子 crate 与关键字后 :: 根路径须全部拦截，模块同名子路径仍放行。
    let sample = "\
#[cfg(feature = \"desktop\")] use tauri_runtime::Runtime;
use tauri_plugin_shell::ShellExt;
let x = ::tauri_utils::config::Config::default();
use ::tokio::runtime::Runtime;
pub use ::tauri::AppHandle;
use ::tokio;
fn f() { return ::tokio::spawn(async {}); }
";
    let lines: Vec<usize> = forbidden_uses(sample).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines, [1, 2, 3, 4, 5, 6, 7]);

    let allowed_submodules = "\
use crate::tokio::helper;
use super::tauri::mock;
use my_mod::reqwest::Shim;
";
    assert!(
        forbidden_uses(allowed_submodules).is_empty(),
        "{:?}",
        forbidden_uses(allowed_submodules)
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
fn closure_check_catches_runtime_http_db_and_keyring() {
    let lock: Table = r#"
        [[package]]
        name = "agent-core"
        dependencies = ["bridge-rt", "bridge-net", "bridge-db", "keyring"]

        [[package]]
        name = "bridge-rt"
        dependencies = ["tokio 1.0.0", "tokio-util", "async-std", "smol", "async-io", "mio"]

        [[package]]
        name = "bridge-net"
        dependencies = ["reqwest", "hyper", "hyper-rustls", "ureq", "surf", "isahc", "awc", "h2", "rustls", "native-tls"]

        [[package]]
        name = "bridge-db"
        dependencies = ["rusqlite", "libsqlite3-sys", "sqlx-sqlite", "diesel-async", "sea-orm", "sled", "rocksdb"]
    "#
    .parse()
    .unwrap();
    let offending = forbidden_in_closure(&lock, CORE);
    for expected in [
        "agent-core -> bridge-rt -> tokio",
        "agent-core -> bridge-rt -> tokio-util",
        "agent-core -> bridge-rt -> async-std",
        "agent-core -> bridge-rt -> smol",
        "agent-core -> bridge-rt -> async-io",
        "agent-core -> bridge-rt -> mio",
        "agent-core -> bridge-net -> reqwest",
        "agent-core -> bridge-net -> hyper",
        "agent-core -> bridge-net -> hyper-rustls",
        "agent-core -> bridge-net -> ureq",
        "agent-core -> bridge-net -> surf",
        "agent-core -> bridge-net -> isahc",
        "agent-core -> bridge-net -> awc",
        "agent-core -> bridge-net -> h2",
        "agent-core -> bridge-net -> rustls",
        "agent-core -> bridge-net -> native-tls",
        "agent-core -> bridge-db -> rusqlite",
        "agent-core -> bridge-db -> libsqlite3-sys",
        "agent-core -> bridge-db -> sqlx-sqlite",
        "agent-core -> bridge-db -> diesel-async",
        "agent-core -> bridge-db -> sea-orm",
        "agent-core -> bridge-db -> sled",
        "agent-core -> bridge-db -> rocksdb",
        "agent-core -> keyring",
    ] {
        assert!(
            offending.iter().any(|chain| chain == expected),
            "预期拦截 {expected}，实际命中：{offending:#?}"
        );
    }
}

#[test]
fn closure_check_allows_similar_legit_names() {
    let lock: Table = r#"
        [[package]]
        name = "agent-core"
        dependencies = ["serde", "serde_json", "futures-core", "oauth2", "tokiox", "hyperbole", "sqlxtra", "mytauri", "taurix", "keyrings"]
    "#
    .parse()
    .unwrap();
    let offending = forbidden_in_closure(&lock, CORE);
    assert!(
        offending.is_empty(),
        "合法相似依赖名不应被误判，实际命中：{offending:#?}"
    );
}

#[test]
fn source_check_catches_runtime_http_db_keyring_and_hyphenated_roots() {
    let sample = "\
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use async_std::task;
use async_io::Timer;
use smol::Executor;
use mio::Poll;
use reqwest::Client;
use hyper::Body;
use hyper_util::rt::TokioIo;
use ureq::Agent;
use surf::Client as SurfClient;
use isahc::HttpClient;
use awc::Client as AwcClient;
use native_tls::TlsConnector;
use rusqlite::Connection;
use libsqlite3_sys::sqlite3;
use sqlx::SqlitePool;
use sqlx_core::pool::Pool;
use diesel::prelude::*;
use diesel_async::AsyncConnection;
use sea_orm::Database;
use sea_orm_migration::MigratorTrait;
use sled::Db;
use rocksdb::DB;
use keyring::Entry;
use zach_agent::main;
extern crate h2;
let x = ::rustls::ClientConfig::builder();
";
    let lines: Vec<usize> = forbidden_uses(sample).into_iter().map(|(l, _)| l).collect();
    let expected: Vec<usize> = (1..=28).collect();
    assert_eq!(lines, expected);
}

#[test]
fn source_check_catches_multiline_grouped_use_and_avoids_use_substring_false_positives() {
    let multiline_violation = "\
use {
    std::fmt,
    tokio,
    async_std as astd,
};
";
    let lines: Vec<usize> = forbidden_uses(multiline_violation)
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    assert_eq!(lines, [3, 4]);

    // 含 `use` 子串的标识符（如 IR 字段 tool_use_id / pause / user）与短禁用名同行，
    // 以及子模块分组导入 `use my_crate::{ h2 }`，均不得触发误报。
    let legit_code = "\
fn record(tool_use_id: &str, h2: u32, mio: bool) {}
let pause_turn = (tool_use_id, tokio);
use my_crate::{
    io,
    h2,
    tokio,
};
use std::io as h2;
";
    assert!(
        forbidden_uses(legit_code).is_empty(),
        "合法标识符或子模块分组不应误报，实际命中：{:?}",
        forbidden_uses(legit_code)
    );
}

#[test]
fn shared_forbidden_list_has_full_closure_and_source_coverage() {
    // 结构自检：共享禁用清单的每一项在传递闭包与源码路径检查中都 100% 命中。
    for exact in common::EXACT_FORBIDDEN_CRATES {
        let lock: Table =
            format!("[[package]]\nname = \"agent-core\"\ndependencies = [\"{exact}\"]\n")
                .parse()
                .unwrap();
        assert_eq!(
            forbidden_in_closure(&lock, CORE),
            vec![format!("agent-core -> {exact}")],
            "闭包未拦截精确禁用项 {exact}"
        );

        let root = exact.replace('-', "_");
        let src = format!("use {root}::Item;\n");
        assert_eq!(
            forbidden_uses(&src).len(),
            1,
            "源码检查未拦截精确禁用根 {root}"
        );
    }

    for heavy_image in common::FORBIDDEN_HEAVY_IMAGE_CRATES {
        let lock: Table =
            format!("[[package]]\nname = \"agent-core\"\ndependencies = [\"{heavy_image}\"]\n")
                .parse()
                .unwrap();
        assert_eq!(
            forbidden_in_closure(&lock, CORE),
            vec![format!("agent-core -> {heavy_image}")],
            "闭包未拦截重型图片编解码禁用项 {heavy_image}"
        );
    }

    for prefix in common::PREFIX_FORBIDDEN_CRATES {
        for crate_name in [prefix.to_owned(), format!("{prefix}-ext")] {
            let lock: Table =
                format!("[[package]]\nname = \"agent-core\"\ndependencies = [\"{crate_name}\"]\n")
                    .parse()
                    .unwrap();
            assert_eq!(
                forbidden_in_closure(&lock, CORE),
                vec![format!("agent-core -> {crate_name}")],
                "闭包未拦截前缀禁用项 {crate_name}"
            );

            let root = crate_name.replace('-', "_");
            let src = format!("use {root}::Item;\n");
            assert_eq!(
                forbidden_uses(&src).len(),
                1,
                "源码检查未拦截前缀禁用根 {root}"
            );
        }
    }
}

#[test]
fn source_check_allows_legit_similar_identifiers() {
    let sample = "\
use oauth2::Client;
let h2_frame = 1;
let tokio_like = tokiox::run();
let sub = foo::tokio::bar();
let msg = \"use async_std::task; use native_tls::TlsConnector; use sea_orm::Database;\";
// use keyring::Entry;
";
    assert!(
        forbidden_uses(sample).is_empty(),
        "合法相似路径不应被误判，实际命中：{:?}",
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

/// 图片体积与默认外发尺寸上限只允许在 agent-core 定义一次（ADR-0031），其余 crate 一律 `use agent_core::...` 复用。
const IMAGE_LIMIT_CONSTS: &[&str] = &[
    "MAX_USER_IMAGE_BYTES",
    "MAX_TOOL_IMAGE_BYTES",
    "MAX_OUTBOUND_IMAGE_BYTES",
    "MAX_TOTAL_ATTACHMENT_BYTES",
    "DEFAULT_OUTBOUND_IMAGE_MAX_DIM",
    "MAX_IMAGE_RAW_DIMENSION",
    "MAX_IMAGE_DECODE_PIXELS",
];
const IMAGE_LIMIT_HOME: &str = "crates/agent-core/src/ir/image.rs";

/// 返回源码中定义（`const`/`static`）图片上限常量的位置：(行号, 常量名)。
fn image_limit_const_defs(source: &str) -> Vec<(usize, String)> {
    let toks = code_tokens(source);
    toks.windows(2)
        .filter(|pair| matches!(pair[0].1.as_str(), "const" | "static"))
        .filter(|pair| IMAGE_LIMIT_CONSTS.contains(&pair[1].1.as_str()))
        .map(|pair| (pair[1].0, pair[1].1.clone()))
        .collect()
}

#[test]
fn image_limit_scan_catches_redefinitions_and_ignores_reexports() {
    let sample = "\
pub use agent_core::MAX_TOOL_IMAGE_BYTES;
const MAX_TOOL_IMAGE_BYTES: usize = 1;
pub(crate) static MAX_TOTAL_ATTACHMENT_BYTES: u64 = 2;
// const MAX_TOOL_IMAGE_BYTES: usize = 3;
let s = \"const MAX_TOOL_IMAGE_BYTES: usize = 4;\";
const MAX_TOOL_IMAGE_BYTES_HINT: usize = 5;
";
    let lines: Vec<usize> = image_limit_const_defs(sample)
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn image_limit_constants_have_single_source_in_agent_core() {
    let root = workspace_root();
    let mut src_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates 目录失败") {
        src_dirs.push(entry.expect("读取目录项失败").path().join("src"));
    }
    let mut defs: Vec<(String, String)> = Vec::new();
    for dir in src_dirs {
        for file in rust_files(&dir) {
            let text = std::fs::read_to_string(&file).expect("读取源码失败");
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            for (line, name) in image_limit_const_defs(&text) {
                defs.push((name, format!("{rel}:{line}")));
            }
        }
    }
    defs.sort();
    for name in IMAGE_LIMIT_CONSTS {
        let sites: Vec<&str> = defs
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, site)| site.as_str())
            .collect();
        assert!(
            sites.len() == 1 && sites[0].starts_with(IMAGE_LIMIT_HOME),
            "{name} 必须且只能在 {IMAGE_LIMIT_HOME} 定义，其余位置改为 `use agent_core::{name}`；实际定义：{sites:#?}"
        );
    }
}
