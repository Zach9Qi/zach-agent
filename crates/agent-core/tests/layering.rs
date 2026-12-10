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

/// 在一段 Rust 源码里找出引用禁止 crate 的行，返回 (行号, 行内容)。
///
/// 只认代码里的路径写法（`tokio::`、`async_std::`、`use tokio`、`extern crate h2`
/// 以及单行/多行顶层分组导入 `use { ... }`）。先去掉注释和字符串内容，文档或日志文案不计入。
fn forbidden_uses(source: &str) -> Vec<(usize, String)> {
    let mut state = UseScanState::default();
    let mut hits = Vec::new();
    let stripped = strip_comments_and_literals(source);
    for (index, (raw_line, code)) in source.lines().zip(stripped.lines()).enumerate() {
        if state.scan_line(code) {
            hits.push((index + 1, raw_line.trim().to_owned()));
        }
    }
    hits
}

#[derive(Default)]
struct UseScanState {
    /// 处于 `use ...;` 语句中（可跨行）。
    in_use: bool,
    /// 当前正等待紧接在 `use`（或 `use ::`）之后的顶层 `{`。
    expect_top_level_brace: bool,
    /// `use` 语句内每层 `{` 的归属：`true` 表示顶层 crate 列表（如 `use { a, b }`），
    /// `false` 表示某模块下的子项列表（如 `use foo::{ a, b }`）。
    use_braces: Vec<bool>,
}

impl UseScanState {
    fn in_top_level_use_group(&self) -> bool {
        self.use_braces.last().copied().unwrap_or(false)
    }

    fn scan_line(&mut self, code: &str) -> bool {
        let chars: Vec<char> = code.chars().collect();
        let mut i = 0;
        let mut matched = false;
        while i < chars.len() {
            let c = chars[i];
            if is_ident(c) {
                let start = i;
                while i < chars.len() && is_ident(chars[i]) {
                    i += 1;
                }
                let ident: String = chars[start..i].iter().collect();
                if ident == "use" {
                    let before: String = chars[..start].iter().collect();
                    let before_trimmed = before.trim_end();
                    // 排除 `foo::use` 或 `x.use` 这类成员位置，仅识别语句级 `use` 关键字。
                    if !before_trimmed.ends_with("::") && !before_trimmed.ends_with('.') {
                        self.in_use = true;
                        self.expect_top_level_brace = true;
                    }
                    continue;
                }
                if common::is_forbidden_source_root(&ident)
                    && is_path_root(&chars, start, i, self.in_top_level_use_group())
                {
                    matched = true;
                }
                if self.in_use {
                    self.expect_top_level_brace = false;
                }
                continue;
            }
            if self.in_use {
                match c {
                    '{' => {
                        self.use_braces.push(self.expect_top_level_brace);
                        self.expect_top_level_brace = false;
                    }
                    '}' => {
                        self.use_braces.pop();
                        self.expect_top_level_brace = false;
                    }
                    ';' if self.use_braces.is_empty() => {
                        self.in_use = false;
                        self.expect_top_level_brace = false;
                    }
                    ':' if chars.get(i + 1) == Some(&':') => {
                        // `use ::{ ... }` 仍是顶层 crate 列表，跳过双冒号不清空标记。
                        i += 2;
                        continue;
                    }
                    ch if !ch.is_whitespace() => {
                        self.expect_top_level_brace = false;
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        matched
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 按完整标识符词边界判定 `s` 是否以关键字 `kw` 结尾，避免把 `tool_use` 当成 `use`。
fn ends_with_keyword(s: &str, kw: &str) -> bool {
    let Some(rest) = s.strip_suffix(kw) else {
        return false;
    };
    rest.chars().next_back().is_none_or(|c| !is_ident(c))
}

fn char_literal_len(chars: &[char], start: usize) -> Option<usize> {
    match (chars.get(start + 1), chars.get(start + 2)) {
        (Some('\\'), Some(escaped)) if *escaped != '\n' => chars[start + 3..]
            .iter()
            .position(|&ch| ch == '\'' || ch == '\n')
            .and_then(|p| (chars[start + 3 + p] == '\'').then_some(p + 4)),
        (Some(ch), Some('\'')) if *ch != '\n' && *ch != '\'' => Some(3),
        _ => None,
    }
}

fn try_raw_string_open(chars: &[char], start: usize) -> Option<(usize, usize)> {
    let prev_is_ident = start > 0 && is_ident(chars[start - 1]);
    if prev_is_ident {
        return None;
    }
    let after_r = if chars[start] == 'r' {
        start + 1
    } else if matches!(chars[start], 'b' | 'c') && chars.get(start + 1) == Some(&'r') {
        start + 2
    } else {
        return None;
    };
    let mut j = after_r;
    while j < chars.len() && chars[j] == '#' {
        j += 1;
    }
    if chars.get(j) == Some(&'"') {
        Some((j + 1, j - after_r))
    } else {
        None
    }
}

/// 剥离行注释、块注释、普通/原始字符串及字符字面量，保持行号 1:1 对齐。
fn strip_comments_and_literals(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut block_depth = 0usize;
    let mut in_line_comment = false;
    let mut in_str = false;
    let mut raw_hashes: Option<usize> = None;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if in_line_comment {
            if c == '\n' {
                in_line_comment = false;
                out.push('\n');
            }
            i += 1;
            continue;
        }
        if block_depth > 0 {
            if c == '\n' {
                out.push('\n');
                i += 1;
            } else if c == '/' && chars.get(i + 1) == Some(&'*') {
                block_depth += 1;
                i += 2;
            } else if c == '*' && chars.get(i + 1) == Some(&'/') {
                block_depth -= 1;
                if block_depth == 0 {
                    out.push(' ');
                }
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(hashes) = raw_hashes {
            if c == '\n' {
                out.push('\n');
                i += 1;
            } else if c == '"' && (0..hashes).all(|k| chars.get(i + 1 + k) == Some(&'#')) {
                raw_hashes = None;
                out.push(' ');
                i += 1 + hashes;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if in_str {
            if c == '\\' && i + 1 < chars.len() {
                out.push(' ');
                out.push(if chars[i + 1] == '\n' { '\n' } else { ' ' });
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
                out.push(' ');
            } else {
                out.push(if c == '\n' { '\n' } else { ' ' });
            }
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            block_depth = 1;
            i += 2;
            continue;
        }
        if let Some((next_i, hashes)) = try_raw_string_open(&chars, i) {
            raw_hashes = Some(hashes);
            out.push(' ');
            i = next_i;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(' ');
            i += 1;
            continue;
        }
        if c == 'b'
            && !(i > 0 && is_ident(chars[i - 1]))
            && chars.get(i + 1) == Some(&'\'')
            && let Some(len) = char_literal_len(&chars, i + 1)
        {
            out.push(' ');
            i += 1 + len;
            continue;
        }
        if c == '\''
            && let Some(len) = char_literal_len(&chars, i)
        {
            out.push(' ');
            i += len;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `chars[start..end]` 处的标识符是否作为 crate 路径根被引用。
fn is_path_root(chars: &[char], start: usize, end: usize, in_top_level_use_group: bool) -> bool {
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
    // `use tauri;`、`use tauri as t;`、`extern crate tauri;` 以及单行/多行顶层分组 `use { std::io, tao };`。
    let prefix = before.trim_end_matches("::").trim_end();
    if ends_with_keyword(prefix, "use") || ends_with_keyword(prefix, "crate") {
        return true;
    }
    in_top_level_use_group && (prefix.is_empty() || prefix.ends_with('{') || prefix.ends_with(','))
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
let raw = r\"use tauri::AppHandle;\";
let raw_hash = r#\"
use tokio::runtime::Runtime;
\"#;
let byte_raw = br\"use reqwest::Client;\";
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
fn source_check_handles_inline_block_comments_as_token_separators() {
    // 块注释在 Rust 词法上等价于空白分隔符，剥离时必须保留分隔，禁止粘连关键字与路径绕过检查。
    let bypass_sample = "\
use/*c*/tauri::AppHandle;
pub/*nested /*c*/ */use tokio;
extern/*c*/crate tauri;
";
    let lines: Vec<usize> = forbidden_uses(bypass_sample)
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    assert_eq!(lines, [1, 2, 3]);

    let ignored_sample = "\
/* use tauri::AppHandle; */
/* 外层 /* use tokio::net; */ 注释 */
";
    assert!(
        forbidden_uses(ignored_sample).is_empty(),
        "{:?}",
        forbidden_uses(ignored_sample)
    );
}

#[test]
fn source_check_handles_escaped_single_quote_char_literals() {
    // D-002：'\'' 若误把被转义的单引号当作结束定界符，会与后续 ',' / '"' 失步并吞掉真实导入。
    let sample = "\
let pair = ['\\'','\"']; use tauri::AppHandle;
let bytes = [b'\\'',b'\"']; use tokio::net;
";
    let lines: Vec<usize> = forbidden_uses(sample).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines, [1, 2]);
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
