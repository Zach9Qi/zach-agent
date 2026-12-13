//! 守住微内核清单约束：对外报告的元信息来自本 crate 的 Cargo.toml，
//! 以及 agent-core 的任何依赖表里都不出现桌面壳、异步运行时、HTTP/TLS、数据库或钥匙串库。

use super::common;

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
    for exact in common::EXACT_FORBIDDEN_CRATES
        .iter()
        .chain(common::FORBIDDEN_HEAVY_IMAGE_CRATES.iter())
    {
        for variant in [(*exact).to_owned(), exact.replace('-', "_")] {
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

fn has_workspace_lints(manifest: &Table) -> bool {
    manifest
        .get("lints")
        .and_then(|v| v.as_table())
        .and_then(|t| t.get("workspace"))
        .and_then(|v| v.as_bool())
        == Some(true)
}

/// 展开根 `Cargo.toml` `[workspace].members`（支持 `<dir>/*` 通配与直接路径，排除 `exclude`），
/// 返回每个成员相对于仓库根的目录路径列表。
fn expand_workspace_member_manifests(repo_root: &Path) -> Vec<(String, std::path::PathBuf)> {
    let root_toml_path = repo_root.join("Cargo.toml");
    let root_text = std::fs::read_to_string(&root_toml_path)
        .unwrap_or_else(|err| panic!("读取根 Cargo.toml 失败：{err}"));
    let root_table: Table = root_text.parse().expect("根 Cargo.toml 不是合法 TOML");
    let workspace = root_table
        .get("workspace")
        .and_then(|v| v.as_table())
        .expect("根 Cargo.toml 缺少 [workspace]");
    let members = workspace
        .get("members")
        .and_then(|v| v.as_array())
        .expect("根 Cargo.toml 缺少 workspace.members");
    let excludes: Vec<&str> = workspace
        .get("exclude")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    let mut out = Vec::new();
    for entry in members {
        let pattern = entry
            .as_str()
            .expect("workspace.members 每一项必须是字符串");
        if let Some(prefix) = pattern.strip_suffix("/*") {
            let parent = repo_root.join(prefix);
            let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&parent)
                .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", parent.display()))
                .filter_map(|e| e.ok().map(|item| item.path()))
                .filter(|path| path.is_dir() && path.join("Cargo.toml").is_file())
                .collect();
            dirs.sort();
            for dir in dirs {
                let name = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .expect("成员目录名须为有效 UTF-8");
                let rel = format!("{prefix}/{name}");
                if !excludes.contains(&rel.as_str()) {
                    out.push((rel, dir.join("Cargo.toml")));
                }
            }
        } else if !excludes.contains(&pattern) {
            let manifest_path = repo_root.join(pattern).join("Cargo.toml");
            assert!(
                manifest_path.is_file(),
                "workspace 成员 `{pattern}` 缺少 Cargo.toml：{}",
                manifest_path.display()
            );
            out.push((pattern.to_owned(), manifest_path));
        }
    }
    out
}

#[test]
fn all_workspace_members_inherit_workspace_lints() {
    // ADR-0012 机械守卫：防止新增 workspace crate 遗漏 `[lints] workspace = true`，
    // 导致绕过根 Cargo.toml 的 `unsafe_code = "forbid"` 与 clippy 门禁。
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("无法从 crates/agent-core 向上定位仓库根目录");
    let members = expand_workspace_member_manifests(repo_root);
    assert!(
        members.len() >= 2,
        "workspace 至少应包含 crates/* 与 src-tauri，实际：{members:?}"
    );
    assert!(
        members.iter().any(|(rel, _)| rel == "crates/agent-core"),
        "展开结果缺少 crates/agent-core"
    );
    assert!(
        members.iter().any(|(rel, _)| rel == "src-tauri"),
        "展开结果缺少 src-tauri"
    );

    let mut missing = Vec::new();
    for (rel, manifest_path) in &members {
        let text = std::fs::read_to_string(manifest_path)
            .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", manifest_path.display()));
        let table: Table = text
            .parse()
            .unwrap_or_else(|err| panic!("{} 不是合法 TOML：{err}", manifest_path.display()));
        if !has_workspace_lints(&table) {
            missing.push(rel.clone());
        }
    }
    assert!(
        missing.is_empty(),
        "以下 workspace 成员缺少 `[lints] workspace = true`：{missing:?}"
    );

    // 负向自检：缺省、false 或非布尔 lints.workspace 均必须被拦截。
    for bad in [
        "[package]\nname = \"demo\"\n",
        "[lints]\nworkspace = false\n",
        "[lints.rust]\nunsafe_code = \"allow\"\n",
    ] {
        let parsed: Table = bad.parse().expect("样例 TOML 合法");
        assert!(
            !has_workspace_lints(&parsed),
            "非法 lints 样例必须被判为缺失：{bad}"
        );
    }
    let good: Table = "[lints]\nworkspace = true\n"
        .parse()
        .expect("样例 TOML 合法");
    assert!(has_workspace_lints(&good));
}
