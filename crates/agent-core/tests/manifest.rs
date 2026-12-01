//! 守住微内核清单约束：对外报告的元信息来自本 crate 的 Cargo.toml，
//! 以及 agent-core 的任何依赖表里都不出现桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库。

use std::path::Path;

use agent_core::core_info;
use toml::Table;

/// 精确禁止的 crate 名（归一化连字符后匹配，避免 `.contains()` 误伤 `oauth2` 等合法依赖）。
const EXACT_FORBIDDEN_CRATES: [&str; 20] = [
    "zach-agent",
    "wry",
    "tao",
    "async-std",
    "smol",
    "async-io",
    "mio",
    "reqwest",
    "ureq",
    "surf",
    "isahc",
    "awc",
    "h2",
    "rustls",
    "native-tls",
    "rusqlite",
    "libsqlite3-sys",
    "sled",
    "rocksdb",
    "keyring",
];

/// 带 `-` 边界的前缀禁止族（匹配 `prefix` 本身或 `prefix-*`）。
const PREFIX_FORBIDDEN_CRATES: [&str; 6] = ["tauri", "tokio", "hyper", "sqlx", "diesel", "sea-orm"];

fn is_forbidden_dependency(name: &str) -> bool {
    let canonical = name.replace('_', "-");
    if EXACT_FORBIDDEN_CRATES.contains(&canonical.as_str()) {
        return true;
    }
    PREFIX_FORBIDDEN_CRATES.iter().any(|prefix| {
        canonical
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

fn manifest() -> Table {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let text = std::fs::read_to_string(&path).expect("读取 agent-core/Cargo.toml 失败");
    text.parse::<Table>()
        .expect("agent-core/Cargo.toml 不是合法 TOML")
}

/// 收集清单里所有依赖名，包括 `[target.'cfg(..)'.dependencies]` 这类按平台声明的表。
fn all_dependency_names(manifest: &Table) -> Vec<String> {
    const KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut tables: Vec<&Table> = KINDS
        .iter()
        .filter_map(|kind| manifest.get(*kind).and_then(|v| v.as_table()))
        .collect();
    if let Some(targets) = manifest.get("target").and_then(|v| v.as_table()) {
        for target in targets.values().filter_map(|v| v.as_table()) {
            tables.extend(
                KINDS
                    .iter()
                    .filter_map(|kind| target.get(*kind).and_then(|v| v.as_table())),
            );
        }
    }
    let mut names = Vec::new();
    for table in tables {
        for (key, value) in table {
            names.push(key.clone());
            // `foo = { package = "tauri" }` 这种改名写法也要拦住。
            if let Some(real) = value.get("package").and_then(|v| v.as_str()) {
                names.push(real.to_owned());
            }
        }
    }
    names
}

fn forbidden_dependencies(manifest: &Table) -> Vec<String> {
    let mut offending: Vec<String> = all_dependency_names(manifest)
        .into_iter()
        .filter(|n| is_forbidden_dependency(n))
        .collect();
    offending.sort();
    offending.dedup();
    offending
}

#[test]
fn core_info_matches_manifest() {
    let manifest = manifest();
    let package = manifest["package"].as_table().unwrap();
    let info = core_info();
    assert_eq!(info.name, package["name"].as_str().unwrap());
    assert_eq!(info.version, package["version"].as_str().unwrap());
}

#[test]
fn core_has_no_tauri_dependency() {
    let offending = forbidden_dependencies(&manifest());
    assert!(
        offending.is_empty(),
        "agent-core 不得依赖桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库，发现：{offending:?}"
    );
}

#[test]
fn manifest_check_catches_forbidden_runtime_http_db_and_keyring() {
    let sample: Table = r#"
        [dependencies]
        tauri = "2"
        tokio = "1"
        tokio-util = "0.7"
        async-std = "1"
        smol = "2"
        async-io = "2"
        mio = "1"
        reqwest = "0.12"
        hyper = "1"
        hyper-util = "0.1"
        ureq = "3"
        surf = "2"
        isahc = "1"
        awc = "3"
        h2 = "0.4"
        rustls = "0.23"
        native-tls = "0.2"
        rusqlite = "0.32"
        libsqlite3-sys = "0.30"
        sqlx-sqlite = "0.8"
        diesel = "2"
        sea-orm = "1"
        sled = "0.34"
        rocksdb = "0.22"
        keyring = "3"

        [dev-dependencies]
        rt = { package = "tokio" }

        [build-dependencies]
        sqlx-macros = "0.8"

        [target.'cfg(unix)'.dependencies]
        sea-orm-migration = "1"
    "#
    .parse()
    .unwrap();
    let offending = forbidden_dependencies(&sample);
    for expected in [
        "tauri",
        "tokio",
        "tokio-util",
        "async-std",
        "smol",
        "async-io",
        "mio",
        "reqwest",
        "hyper",
        "hyper-util",
        "ureq",
        "surf",
        "isahc",
        "awc",
        "h2",
        "rustls",
        "native-tls",
        "rusqlite",
        "libsqlite3-sys",
        "sqlx-sqlite",
        "sqlx-macros",
        "diesel",
        "sea-orm",
        "sea-orm-migration",
        "sled",
        "rocksdb",
        "keyring",
    ] {
        assert!(
            offending.iter().any(|item| item == expected),
            "预期拦截 {expected}，实际命中：{offending:?}"
        );
    }
}

#[test]
fn manifest_check_allows_legit_similar_names() {
    let sample: Table = r#"
        [dependencies]
        serde = "1"
        serde_json = "1"
        futures-core = "0.3"
        oauth2 = "5"
        mytauri = "0.1"
        taurix = "0.1"
        tokiox = "0.1"
        hyperbole = "0.1"
        sqlxtra = "0.1"
        keyrings = "0.1"

        [dev-dependencies]
        toml = "1"
    "#
    .parse()
    .unwrap();
    let offending = forbidden_dependencies(&sample);
    assert!(
        offending.is_empty(),
        "合法相似依赖名不应被误判，实际命中：{offending:?}"
    );
}
