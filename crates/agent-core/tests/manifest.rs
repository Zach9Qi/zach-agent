//! 守住两条微内核约束：对外报告的元信息来自本 crate 的 Cargo.toml，
//! 以及 agent-core 的任何依赖表里都不出现 tauri（内核要能脱离桌面壳编译）。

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
    let names = all_dependency_names(&manifest());
    let offending: Vec<&String> = names.iter().filter(|n| n.contains("tauri")).collect();
    assert!(
        offending.is_empty(),
        "agent-core 不得依赖 tauri，发现：{offending:?}"
    );
}
