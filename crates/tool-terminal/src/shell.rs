//! 重导出下沉至 `terminal-pty` 的 shell 种类、偏好解析与候选探测（唯一真相源见 `crates/terminal-pty/src/shell/`）。

#[cfg(test)]
mod tests;

pub use terminal_pty::shell::{
    HostShellProbe, RegistryHive, ResolvedShell, ShellKind, ShellOption, ShellPreference,
    ShellProbe, ShellResolution, git_bash_root_from_exe, list_host_shell_options,
    list_shell_options, probe_git_bash, probe_pwsh, probe_unix_shell, probe_windows_powershell,
    resolve_auto_shell, resolve_auto_shell_with, resolve_host_shell, resolve_shell,
    resolve_shell_from_options, windows_join,
};

/// 单测与集成测试共用的 shell 夹具：Windows 取 Windows PowerShell 5.1 固定路径，Unix 取 `/bin/sh`。
#[cfg(test)]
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
