//! 守住微内核清单约束：对外报告的元信息来自本 crate 的 Cargo.toml，
//! 以及 agent-core 的任何依赖表里都不出现桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库。

mod common;

use std::path::Path;

use agent_core::core_info;
use toml::Table;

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
        .filter(|n| common::is_forbidden_crate(n))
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
        zach-agent = "0.1"
        wry = "0.47"
        tao = "0.30"
        tauri = "2"
        tauri-runtime = "2"
        tokio = "1"
        tokio-util = "0.7"
        async-std = "1"
        async_std = "1"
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
        native_tls = "0.2"
        rusqlite = "0.32"
        libsqlite3-sys = "0.30"
        sqlx-sqlite = "0.8"
        diesel = "2"
        diesel-async = "0.5"
        sea-orm = "1"
        sea_orm = "1"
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
        "zach-agent",
        "wry",
        "tao",
        "tauri",
        "tauri-runtime",
        "tokio",
        "tokio-util",
        "async-std",
        "async_std",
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
        "native_tls",
        "rusqlite",
        "libsqlite3-sys",
        "sqlx-sqlite",
        "sqlx-macros",
        "diesel",
        "diesel-async",
        "sea-orm",
        "sea_orm",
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
fn manifest_check_covers_every_entry_in_shared_forbidden_list() {
    // 结构自检：共享禁用清单中每一项（含连字符与下划线写法、前缀族本体与子 crate）均必须被拦截。
    for exact in common::EXACT_FORBIDDEN_CRATES {
        for variant in [exact.to_owned(), exact.replace('-', "_")] {
            let sample: Table = format!("[dependencies]\n\"{variant}\" = \"1\"\n")
                .parse()
                .unwrap();
            assert_eq!(
                forbidden_dependencies(&sample),
                vec![variant.clone()],
                "精确禁用项 {variant} 未被拦截"
            );
        }
    }
    for prefix in common::PREFIX_FORBIDDEN_CRATES {
        for variant in [
            prefix.to_owned(),
            format!("{prefix}-sub"),
            format!("{}_sub", prefix.replace('-', "_")),
        ] {
            let sample: Table = format!("[dependencies]\n\"{variant}\" = \"1\"\n")
                .parse()
                .unwrap();
            assert_eq!(
                forbidden_dependencies(&sample),
                vec![variant.clone()],
                "前缀族禁用项 {variant} 未被拦截"
            );
        }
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
