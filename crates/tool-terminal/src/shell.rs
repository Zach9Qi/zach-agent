//! 仅限单测使用的 shell 夹具（shell 种类与探测的唯一真相源见 `crates/terminal-pty/src/shell/`）。

mod tests;

use terminal_pty::shell::{ResolvedShell, ShellKind, windows_join};

/// 单测共用的 shell 夹具：Windows 取 Windows PowerShell 5.1 固定路径，Unix 取 `/bin/sh`。
pub(crate) fn test_shell() -> ResolvedShell {
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        ResolvedShell::new(
            ShellKind::WindowsPowerShell,
            windows_join(&root, r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        )
    } else {
        ResolvedShell::new(ShellKind::Sh, "/bin/sh")
    }
}
