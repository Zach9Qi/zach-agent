//! zach-agent 微内核。
//!
//! 只放 Agent 循环、生命周期事件与插件 SPI，不依赖 Tauri 或具体存储/网络框架，
//! 以便同一份内核既能挂在桌面壳下，也能编译成无头服务或 CLI。
//! 这条约束由 `tests/manifest.rs` 机械检查。

/// 内核自身的元信息，桌面壳和未来的 CLI 用它向用户展示内核版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreInfo {
    pub name: &'static str,
    pub version: &'static str,
}

/// 返回编译期从本 crate 的 `Cargo.toml` 读取的名称与版本。
#[must_use]
pub const fn core_info() -> CoreInfo {
    CoreInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    }
}
