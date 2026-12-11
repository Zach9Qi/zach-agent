//! 受控终端 shell 的种类、偏好解析、候选探测与环境抽象（ADR-0022 第 1～3 节，ADR-0026 第 2 节）。
//!
//! 下沉至 `terminal-pty` 作为全仓唯一真相源，供 `terminal-pty`、`tool-terminal` 与 `agent-runtime` 共享：
//! - 解析只做文件与注册表检查、不拉起进程；环境、文件系统、注册表与 `/etc/shells` 均经 [`ShellProbe`] 注入；
//! - Windows 与 Unix 分支可在任意平台单测。

mod probe;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use command_guard::ShellSyntax;

pub use probe::{
    git_bash_root_from_exe, probe_git_bash, probe_pwsh, probe_unix_shell, probe_windows_powershell,
    windows_join,
};

/// 实际执行命令的 shell 种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellKind {
    /// PowerShell 7（`pwsh.exe`）。
    Pwsh,
    /// Windows PowerShell 5.1（`powershell.exe`）。
    WindowsPowerShell,
    /// Windows Git Bash（Git for Windows `bin\bash.exe`）。
    GitBash,
    /// Unix `/bin/sh`。
    Sh,
    /// Unix `bash`。
    Bash,
    /// Unix `zsh`。
    Zsh,
}

impl ShellKind {
    /// 该 shell 的语法族（决定审批侧引号/转义复检规则）。
    #[must_use]
    pub const fn syntax(self) -> ShellSyntax {
        match self {
            Self::Pwsh | Self::WindowsPowerShell => ShellSyntax::PowerShell,
            Self::GitBash | Self::Sh | Self::Bash | Self::Zsh => ShellSyntax::Posix,
        }
    }

    /// 面向模型与用户的显示名。
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7",
            Self::WindowsPowerShell => "Windows PowerShell 5.1",
            Self::GitBash => "Git Bash",
            Self::Sh => "/bin/sh",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }

    /// 写进英文工具描述的紧凑语法提示。
    #[must_use]
    pub const fn english_syntax_hint(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7 syntax: ; or &&/||, env $env:NAME",
            Self::WindowsPowerShell => "PowerShell 5.1 syntax: ; (no &&/||), env $env:NAME",
            Self::GitBash => "Git Bash POSIX syntax: use forward slashes /",
            Self::Sh => "POSIX sh syntax",
            Self::Bash => "bash syntax",
            Self::Zsh => "zsh syntax",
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
            Self::GitBash => {
                "命令按 Git Bash（POSIX bash）语法执行：路径请使用正斜杠 `/`，不要用反斜杠转义 Windows 路径。"
            }
            Self::Sh => "命令按 POSIX sh 语法执行。",
            Self::Bash => "命令按 bash（POSIX 兼容）语法执行。",
            Self::Zsh => "命令按 zsh（POSIX 兼容）语法执行。",
        }
    }

    /// 是否支持内置 OSC 633 Shell Integration 提示符钩子。
    #[must_use]
    pub const fn supports_osc633_integration(self) -> bool {
        !matches!(self, Self::Sh)
    }
}

/// 持久化与运行期解析使用的 shell 偏好（自动 + 5 个可选 id，不含 `sh`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShellPreference {
    /// 自动选择（Windows 优先 PowerShell 7 否则 Windows PowerShell 5.1；Unix 固定 `/bin/sh`）。
    #[default]
    Auto,
    /// PowerShell 7（Windows）。
    Pwsh,
    /// Windows PowerShell 5.1（Windows）。
    WindowsPowerShell,
    /// Git Bash（Windows）。
    GitBash,
    /// bash（Unix）。
    Bash,
    /// zsh（Unix）。
    Zsh,
}

impl ShellPreference {
    /// 对应具体 [`ShellKind`]；`Auto` 返回 `None`。
    #[must_use]
    pub const fn kind(self) -> Option<ShellKind> {
        match self {
            Self::Auto => None,
            Self::Pwsh => Some(ShellKind::Pwsh),
            Self::WindowsPowerShell => Some(ShellKind::WindowsPowerShell),
            Self::GitBash => Some(ShellKind::GitBash),
            Self::Bash => Some(ShellKind::Bash),
            Self::Zsh => Some(ShellKind::Zsh),
        }
    }

    /// 判断该偏好是否属于给定平台（Windows 与 Unix 候选集不相交，`Auto` 跨平台有效）。
    #[must_use]
    pub const fn is_for_platform(self, windows: bool) -> bool {
        match self {
            Self::Auto => true,
            Self::Pwsh | Self::WindowsPowerShell | Self::GitBash => windows,
            Self::Bash | Self::Zsh => !windows,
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

/// 单个当前平台候选 shell 的探测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOption {
    pub kind: ShellKind,
    pub available: bool,
    pub path: Option<PathBuf>,
}

/// 结合偏好与探测环境解析出的结果：包含实际生效的 shell 与已选偏好是否不可用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellResolution {
    pub resolved: Option<ResolvedShell>,
    pub selected_unavailable: bool,
}

/// Windows 注册表根键（用于读取 `SOFTWARE\GitForWindows\InstallPath`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegistryHive {
    LocalMachine,
    CurrentUser,
}

/// shell 探测的可注入输入抽象（环境变量、文件存在判断、注册表字符串与 Unix `/etc/shells`）。
pub trait ShellProbe: Send + Sync {
    /// 是否按 Windows 平台规则探测。
    fn is_windows(&self) -> bool;

    /// 读取宿主进程环境变量。
    fn env_var(&self, key: &str) -> Option<OsString>;

    /// 判断给定路径是否为存在的文件。
    fn file_exists(&self, path: &Path) -> bool;

    /// 读取 Windows 注册表字符串键值；非 Windows 平台恒返回 `None`。
    fn read_registry_string(
        &self,
        hive: RegistryHive,
        subkey: &str,
        value_name: &str,
    ) -> Option<String>;

    /// 读取 Unix `/etc/shells` 文本内容；非 Unix 平台恒返回 `None`。
    fn read_etc_shells(&self) -> Option<String>;
}

/// 生产环境探测实现：直接读宿主进程环境、`std::fs`、`windows-registry` 与 `/etc/shells`，不缓存。
#[derive(Debug, Clone, Copy, Default)]
pub struct HostShellProbe;

impl ShellProbe for HostShellProbe {
    fn is_windows(&self) -> bool {
        cfg!(windows)
    }

    fn env_var(&self, key: &str) -> Option<OsString> {
        std::env::var_os(key)
    }

    fn file_exists(&self, path: &Path) -> bool {
        #[cfg(windows)]
        {
            // Microsoft Store 版 pwsh 位于 WindowsApps 下，是 App Execution Alias 重解析点，
            // `metadata` 无法跟随，仅在 Windows 退回 `symlink_metadata` 判断其存在且不是目录。
            std::fs::metadata(path)
                .map(|meta| meta.is_file())
                .or_else(|_| std::fs::symlink_metadata(path).map(|meta| !meta.is_dir()))
                .unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            // Unix 上严格跟随符号链接，悬空符号链接视为不可用。
            std::fs::metadata(path)
                .map(|meta| meta.is_file())
                .unwrap_or(false)
        }
    }

    fn read_registry_string(
        &self,
        hive: RegistryHive,
        subkey: &str,
        value_name: &str,
    ) -> Option<String> {
        #[cfg(windows)]
        {
            let root = match hive {
                RegistryHive::LocalMachine => windows_registry::LOCAL_MACHINE,
                RegistryHive::CurrentUser => windows_registry::CURRENT_USER,
            };
            root.open(subkey)
                .and_then(|key| key.get_string(value_name))
                .ok()
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, subkey, value_name);
            None
        }
    }

    fn read_etc_shells(&self) -> Option<String> {
        #[cfg(unix)]
        {
            std::fs::read_to_string("/etc/shells").ok()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// 按宿主进程真实环境与偏好解析 shell；每次调用都重新探测，不缓存。
#[must_use]
pub fn resolve_host_shell(preference: ShellPreference) -> ShellResolution {
    resolve_shell(preference, &HostShellProbe)
}

/// 按宿主进程真实环境自动解析 shell：Windows 有 pwsh 用 pwsh，否则 Windows PowerShell 5.1，都没有返回 `None`；
/// Unix 固定 `/bin/sh`。每次调用都重新探测，不缓存。
#[must_use]
pub fn resolve_auto_shell() -> Option<ResolvedShell> {
    resolve_auto_shell_with(&HostShellProbe)
}

/// 按宿主进程真实环境列举当前平台候选 shell（不含自动与 Unix `sh`）。
#[must_use]
pub fn list_host_shell_options() -> Vec<ShellOption> {
    list_shell_options(&HostShellProbe)
}

/// 按注入的探测环境自动解析 shell（规则同 [`resolve_auto_shell`]）。
#[must_use]
pub fn resolve_auto_shell_with(probe: &(impl ShellProbe + ?Sized)) -> Option<ResolvedShell> {
    if !probe.is_windows() {
        return Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"));
    }
    if let Some(path) = probe_pwsh(probe) {
        return Some(ResolvedShell::new(ShellKind::Pwsh, path));
    }
    probe_windows_powershell(probe)
        .map(|path| ResolvedShell::new(ShellKind::WindowsPowerShell, path))
}

/// 按注入的探测环境与偏好解析 shell：可用即选中；不可用或跨平台 id 回退自动并置 `selected_unavailable = true`。
#[must_use]
pub fn resolve_shell(
    preference: ShellPreference,
    probe: &(impl ShellProbe + ?Sized),
) -> ShellResolution {
    if preference == ShellPreference::Auto {
        return ShellResolution {
            resolved: resolve_auto_shell_with(probe),
            selected_unavailable: false,
        };
    }

    if preference.is_for_platform(probe.is_windows())
        && let Some(kind) = preference.kind()
        && let Some(path) = probe_kind(kind, probe)
    {
        return ShellResolution {
            resolved: Some(ResolvedShell::new(kind, path)),
            selected_unavailable: false,
        };
    }

    ShellResolution {
        resolved: resolve_auto_shell_with(probe),
        selected_unavailable: true,
    }
}

/// 按注入的探测环境列举当前平台全部可选候选（Windows：`pwsh`/`windowsPowerShell`/`gitBash`；Unix：`bash`/`zsh`）。
#[must_use]
pub fn list_shell_options(probe: &(impl ShellProbe + ?Sized)) -> Vec<ShellOption> {
    let kinds: &[ShellKind] = if probe.is_windows() {
        &[
            ShellKind::Pwsh,
            ShellKind::WindowsPowerShell,
            ShellKind::GitBash,
        ]
    } else {
        &[ShellKind::Bash, ShellKind::Zsh]
    };

    kinds
        .iter()
        .copied()
        .map(|kind| {
            let path = probe_kind(kind, probe);
            ShellOption {
                kind,
                available: path.is_some(),
                path,
            }
        })
        .collect()
}

/// 基于单次探测得到的候选列表与偏好推导出 [`ShellResolution`]（保证同一次调用的 `options` 与 `effective` 一致）。
#[must_use]
pub fn resolve_shell_from_options(
    preference: ShellPreference,
    windows: bool,
    options: &[ShellOption],
) -> ShellResolution {
    let auto_resolved = || -> Option<ResolvedShell> {
        if !windows {
            return Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"));
        }
        for kind in [ShellKind::Pwsh, ShellKind::WindowsPowerShell] {
            if let Some(path) = options
                .iter()
                .find(|opt| opt.kind == kind)
                .and_then(|opt| opt.path.clone())
            {
                return Some(ResolvedShell::new(kind, path));
            }
        }
        None
    };

    if preference == ShellPreference::Auto {
        return ShellResolution {
            resolved: auto_resolved(),
            selected_unavailable: false,
        };
    }

    if preference.is_for_platform(windows)
        && let Some(kind) = preference.kind()
        && let Some(path) = options
            .iter()
            .find(|opt| opt.kind == kind)
            .and_then(|opt| opt.path.clone())
    {
        return ShellResolution {
            resolved: Some(ResolvedShell::new(kind, path)),
            selected_unavailable: false,
        };
    }

    ShellResolution {
        resolved: auto_resolved(),
        selected_unavailable: true,
    }
}

fn probe_kind(kind: ShellKind, probe: &(impl ShellProbe + ?Sized)) -> Option<PathBuf> {
    match kind {
        ShellKind::Pwsh => probe_pwsh(probe),
        ShellKind::WindowsPowerShell => probe_windows_powershell(probe),
        ShellKind::GitBash => probe_git_bash(probe),
        ShellKind::Sh => (!probe.is_windows()).then(|| PathBuf::from("/bin/sh")),
        ShellKind::Bash => probe_unix_shell("bash", probe),
        ShellKind::Zsh => probe_unix_shell("zsh", probe),
    }
}
