#![cfg(test)]
//! 单测共用夹具（仅 `cfg(test)` 编译）。

use tool_terminal::{ResolvedShell, ShellKind};

/// 共享 shell 夹具：Windows 取 Windows PowerShell 5.1 固定路径，Unix 取 `/bin/sh`（ADR-0022 第 5 节：
/// 生产路径只经每轮快照解析，测试不走自动探测以保证结果确定）。
#[cfg(windows)]
pub(crate) fn test_shell() -> ResolvedShell {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    ResolvedShell::new(
        ShellKind::WindowsPowerShell,
        format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"),
    )
}

/// 共享 shell 夹具：Windows 取 Windows PowerShell 5.1 固定路径，Unix 取 `/bin/sh`。
#[cfg(not(windows))]
pub(crate) fn test_shell() -> ResolvedShell {
    ResolvedShell::new(ShellKind::Sh, "/bin/sh")
}
