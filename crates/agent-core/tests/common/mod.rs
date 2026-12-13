//! `manifest.rs` 与 `layering.rs` 共用的微内核禁用依赖真相源及集成测试公共夹具。
//!
//! 两处结构测试共用同一份清单与匹配函数，消除重复维护导致的清单漂移。

#![allow(dead_code)]

pub mod async_driver;
pub mod mocks;

/// 精确禁止的 crate 名（归一化连字符后匹配，避免 `.contains()` 误伤 `oauth2` 等合法依赖）。
pub const EXACT_FORBIDDEN_CRATES: [&str; 21] = [
    "zach-agent",
    "agent-runtime",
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
pub const PREFIX_FORBIDDEN_CRATES: [&str; 7] = [
    "tauri", "tokio", "hyper", "sqlx", "diesel", "sea-orm", "ts-rs",
];

/// 重型图片像素编解码 crate（ADR-0030）：仅在依赖清单与 Cargo.lock 闭包中禁止，
/// 不放进源码根标识扫描以免误伤 `agent-core::ir::image` 同名内部子模块。
pub const FORBIDDEN_HEAVY_IMAGE_CRATES: [&str; 5] =
    ["image", "png", "gif", "zune-jpeg", "image-webp"];

/// 桌面壳 crate 在 Rust 源码中的 `[lib] name` 别名（`src-tauri/Cargo.toml`）。
pub const EXTRA_FORBIDDEN_SOURCE_ROOTS: [&str; 1] = ["zach_agent_lib"];

/// 判定依赖包名（`Cargo.toml` 或 `Cargo.lock`）是否命中禁用清单。
pub fn is_forbidden_crate(name: &str) -> bool {
    let canonical = name.replace('_', "-");
    if EXACT_FORBIDDEN_CRATES.contains(&canonical.as_str())
        || FORBIDDEN_HEAVY_IMAGE_CRATES.contains(&canonical.as_str())
    {
        return true;
    }
    PREFIX_FORBIDDEN_CRATES.iter().any(|prefix| {
        canonical
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// 判定 Rust 源码中的 crate 路径根标识符是否命中禁用清单。
///
/// 直接由 `EXACT_FORBIDDEN_CRATES` / `PREFIX_FORBIDDEN_CRATES` 经 `-` → `_` 映射派生，
/// 保证源码规则与依赖清单规则永不漂移。
#[allow(dead_code)]
pub fn is_forbidden_source_root(ident: &str) -> bool {
    if EXTRA_FORBIDDEN_SOURCE_ROOTS.contains(&ident) {
        return true;
    }
    if EXACT_FORBIDDEN_CRATES
        .iter()
        .any(|name| name.replace('-', "_") == ident)
    {
        return true;
    }
    PREFIX_FORBIDDEN_CRATES.iter().any(|prefix| {
        let root = prefix.replace('-', "_");
        ident
            .strip_prefix(root.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
    })
}
