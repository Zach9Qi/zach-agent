//! 受控终端 shell 的种类、自动解析与 PowerShell 启动参数（ADR-0022 第 1～3 节）。
//!
//! - 解析只做文件存在检查、不拉起进程；环境与文件系统可注入，Windows 分支可在任意平台单测；
//! - `tool-terminal` 不提供默认解析：`TerminalConfig::new` 必须显式接收 [`ResolvedShell`]，
//!   解析来源只有宿主每轮快照一处。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use command_guard::ShellSyntax;

/// 实际执行命令的 shell 种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    /// PowerShell 7（`pwsh.exe`）。
    Pwsh,
    /// Windows PowerShell 5.1（`powershell.exe`）。
    WindowsPowerShell,
    /// Unix `/bin/sh`。
    Sh,
}

impl ShellKind {
    /// 该 shell 的语法族（决定审批侧引号/转义复检规则）。
    #[must_use]
    pub const fn syntax(self) -> ShellSyntax {
        match self {
            Self::Pwsh | Self::WindowsPowerShell => ShellSyntax::PowerShell,
            Self::Sh => ShellSyntax::Posix,
        }
    }

    /// 面向模型与用户的显示名。
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7",
            Self::WindowsPowerShell => "Windows PowerShell 5.1",
            Self::Sh => "/bin/sh",
        }
    }

    /// 写进工具描述的语法提示。
    #[must_use]
    pub const fn syntax_hint(self) -> &'static str {
        match self {
            Self::Pwsh => {
                "命令按 PowerShell 语法执行：语句用 `;` 分隔，支持 `&&`/`||`，环境变量写作 `$env:NAME`。"
            }
            Self::WindowsPowerShell => {
                "命令按 PowerShell 语法执行：语句用 `;` 分隔，不支持 `&&`/`||`（用 `if ($?) { ... }` 判断上一条是否成功），环境变量写作 `$env:NAME`。"
            }
            Self::Sh => "命令按 POSIX sh 语法执行。",
        }
    }
}

/// 一轮内固定使用的 shell 快照：种类与可执行文件绝对路径。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedShell {
    pub kind: ShellKind,
    pub path: PathBuf,
}

impl ResolvedShell {
    #[must_use]
    pub fn new(kind: ShellKind, path: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            path: path.into(),
        }
    }
}

/// 自动解析的可注入输入：宿主进程环境与文件存在判断。
pub struct ShellProbe<'a> {
    /// 是否按 Windows 规则解析（生产取 `cfg!(windows)`）。
    pub windows: bool,
    /// `%ProgramFiles%`。
    pub program_files: Option<OsString>,
    /// `%SystemRoot%`。
    pub system_root: Option<OsString>,
    /// 宿主进程 `PATH`。
    pub path_var: Option<OsString>,
    /// 判断路径是否为存在的文件。
    pub file_exists: &'a dyn Fn(&Path) -> bool,
}

impl std::fmt::Debug for ShellProbe<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellProbe")
            .field("windows", &self.windows)
            .field("program_files", &self.program_files)
            .field("system_root", &self.system_root)
            .field("path_var", &self.path_var)
            .finish_non_exhaustive()
    }
}

/// 按宿主进程真实环境自动解析 shell：Windows 有 pwsh 用 pwsh，否则 Windows PowerShell 5.1，都没有返回 `None`；
/// Unix 固定 `/bin/sh`。每次调用都重新探测，不缓存。
#[must_use]
pub fn resolve_auto_shell() -> Option<ResolvedShell> {
    let probe = ShellProbe {
        windows: cfg!(windows),
        program_files: std::env::var_os("ProgramFiles"),
        system_root: std::env::var_os("SystemRoot"),
        path_var: std::env::var_os("PATH"),
        file_exists: &host_file_exists,
    };
    resolve_auto_shell_with(&probe)
}

/// 按注入的环境与文件系统自动解析 shell（规则同 [`resolve_auto_shell`]）。
#[must_use]
pub fn resolve_auto_shell_with(probe: &ShellProbe<'_>) -> Option<ResolvedShell> {
    if !probe.windows {
        return Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"));
    }
    if let Some(path) = probe_pwsh(probe) {
        return Some(ResolvedShell::new(ShellKind::Pwsh, path));
    }
    probe_windows_powershell(probe)
        .map(|path| ResolvedShell::new(ShellKind::WindowsPowerShell, path))
}

/// 探测 PowerShell 7：依次 `%ProgramFiles%\PowerShell\7\pwsh.exe`、宿主 `PATH` 绝对条目中的 `pwsh.exe`。
#[must_use]
pub fn probe_pwsh(probe: &ShellProbe<'_>) -> Option<PathBuf> {
    let standard = probe
        .program_files
        .as_deref()
        .and_then(OsStr::to_str)
        .filter(|dir| is_windows_absolute(dir))
        .map(|dir| windows_join(dir, r"PowerShell\7\pwsh.exe"));
    if let Some(candidate) = standard
        && (probe.file_exists)(&candidate)
    {
        return Some(candidate);
    }
    let path_var = probe.path_var.as_deref()?.to_str()?;
    path_var
        .split(';')
        .map(str::trim)
        .filter(|entry| is_windows_absolute(entry))
        .map(|entry| windows_join(entry, "pwsh.exe"))
        .find(|candidate| (probe.file_exists)(candidate))
}

/// 探测 Windows PowerShell 5.1：固定 `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`。
#[must_use]
pub fn probe_windows_powershell(probe: &ShellProbe<'_>) -> Option<PathBuf> {
    let root = probe.system_root.as_deref()?.to_str()?;
    if !is_windows_absolute(root) {
        return None;
    }
    let candidate = windows_join(root, r"System32\WindowsPowerShell\v1.0\powershell.exe");
    (probe.file_exists)(&candidate).then_some(candidate)
}

fn host_file_exists(path: &Path) -> bool {
    // Microsoft Store 版 pwsh 位于 WindowsApps 下，是 App Execution Alias 重解析点，
    // `metadata` 无法跟随，需退回 `symlink_metadata` 判断其存在且不是目录。
    std::fs::metadata(path)
        .map(|meta| meta.is_file())
        .or_else(|_| std::fs::symlink_metadata(path).map(|meta| !meta.is_dir()))
        .unwrap_or(false)
}

/// 词法判断 Windows 绝对路径（`X:\`、`X:/` 或 UNC `\\`），与宿主平台无关，相对条目（如 `.`）一律不接受。
fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || path.starts_with(r"\\")
}

pub(crate) fn windows_join(dir: &str, tail: &str) -> PathBuf {
    PathBuf::from(format!("{}\\{tail}", dir.trim_end_matches(['\\', '/'])))
}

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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use command_guard::ShellSyntax;

    use super::{
        ResolvedShell, ShellKind, ShellProbe, resolve_auto_shell, resolve_auto_shell_with,
    };

    fn windows_probe<'a>(path_var: &str, file_exists: &'a dyn Fn(&Path) -> bool) -> ShellProbe<'a> {
        ShellProbe {
            windows: true,
            program_files: Some(OsString::from(r"C:\Program Files")),
            system_root: Some(OsString::from(r"C:\Windows")),
            path_var: Some(OsString::from(path_var)),
            file_exists,
        }
    }

    fn fake_fs(files: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<PathBuf> = files.iter().map(PathBuf::from).collect();
        move |path: &Path| set.contains(path)
    }

    const STANDARD_PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
    const WINDOWS_POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

    #[test]
    fn auto_resolution_prefers_standard_pwsh_then_absolute_path_entries_then_windows_powershell() {
        let all = fake_fs(&[STANDARD_PWSH, r"D:\tools\pwsh.exe", WINDOWS_POWERSHELL]);
        assert_eq!(
            resolve_auto_shell_with(&windows_probe(r"D:\tools", &all)),
            Some(ResolvedShell::new(ShellKind::Pwsh, STANDARD_PWSH))
        );

        let path_only = fake_fs(&[r"D:\tools\pwsh.exe", WINDOWS_POWERSHELL]);
        assert_eq!(
            resolve_auto_shell_with(&windows_probe(r"C:\Windows;D:\tools\", &path_only)),
            Some(ResolvedShell::new(ShellKind::Pwsh, r"D:\tools\pwsh.exe"))
        );

        // `PATH` 中的相对条目（如 `.`、`tools`）一律跳过，即使其下存在 pwsh.exe。
        let relative = fake_fs(&[r".\pwsh.exe", r"tools\pwsh.exe", WINDOWS_POWERSHELL]);
        assert_eq!(
            resolve_auto_shell_with(&windows_probe(".;tools", &relative)),
            Some(ResolvedShell::new(
                ShellKind::WindowsPowerShell,
                WINDOWS_POWERSHELL
            ))
        );

        let nothing = fake_fs(&[]);
        assert_eq!(
            resolve_auto_shell_with(&windows_probe(r"C:\Windows", &nothing)),
            None
        );

        let unix = ShellProbe {
            windows: false,
            program_files: None,
            system_root: None,
            path_var: None,
            file_exists: &nothing,
        };
        assert_eq!(
            resolve_auto_shell_with(&unix),
            Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"))
        );
    }

    #[test]
    fn shell_kinds_map_to_syntax_families() {
        assert_eq!(ShellKind::Pwsh.syntax(), ShellSyntax::PowerShell);
        assert_eq!(
            ShellKind::WindowsPowerShell.syntax(),
            ShellSyntax::PowerShell
        );
        assert_eq!(ShellKind::Sh.syntax(), ShellSyntax::Posix);
    }

    /// A8：Windows CI 上必须同时探测到 pwsh 与 powershell.exe，防止 pwsh 集成用例在 CI 上静默缺席。
    #[test]
    fn windows_ci_detects_both_pwsh_and_windows_powershell() {
        if !cfg!(windows) || std::env::var_os("CI").is_none() {
            return;
        }
        let resolved = resolve_auto_shell().expect("Windows CI 上必须解析到可用 shell");
        assert_eq!(resolved.kind, ShellKind::Pwsh, "Windows CI 上应探测到 pwsh");
        let probe = ShellProbe {
            windows: true,
            program_files: std::env::var_os("ProgramFiles"),
            system_root: std::env::var_os("SystemRoot"),
            path_var: std::env::var_os("PATH"),
            file_exists: &|path: &Path| path.is_file(),
        };
        assert!(
            super::probe_windows_powershell(&probe).is_some(),
            "Windows CI 上应探测到 Windows PowerShell 5.1"
        );
    }
}
