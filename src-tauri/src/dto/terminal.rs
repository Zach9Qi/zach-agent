//! 受控终端 shell 偏好与探测结果 IPC DTO（契约见 ADR-0022 第 7 节）。

use command_guard::ShellSyntax;
use serde::{Deserialize, Serialize};
use tool_terminal::{ResolvedShell, ShellKind, ShellOption, ShellPreference};

/// 持久化至 `settings.json` 与 `set_terminal_shell` 入参使用的 shell 偏好（不含 `sh`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalShellPreferenceDto {
    Pwsh,
    WindowsPowerShell,
    GitBash,
    Bash,
    Zsh,
}

impl TerminalShellPreferenceDto {
    /// 按持久化与 IPC 线格式解析偏好；未知值（如 `"cmd"`、`"sh"`）返回 `None`。
    #[must_use]
    pub fn from_wire_str(raw: &str) -> Option<Self> {
        match raw {
            "pwsh" => Some(Self::Pwsh),
            "windowsPowerShell" => Some(Self::WindowsPowerShell),
            "gitBash" => Some(Self::GitBash),
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            _ => None,
        }
    }

    /// 面向错误提示的显示名。
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pwsh => ShellKind::Pwsh.display_name(),
            Self::WindowsPowerShell => ShellKind::WindowsPowerShell.display_name(),
            Self::GitBash => ShellKind::GitBash.display_name(),
            Self::Bash => ShellKind::Bash.display_name(),
            Self::Zsh => ShellKind::Zsh.display_name(),
        }
    }
}

impl From<TerminalShellPreferenceDto> for ShellPreference {
    fn from(value: TerminalShellPreferenceDto) -> Self {
        match value {
            TerminalShellPreferenceDto::Pwsh => Self::Pwsh,
            TerminalShellPreferenceDto::WindowsPowerShell => Self::WindowsPowerShell,
            TerminalShellPreferenceDto::GitBash => Self::GitBash,
            TerminalShellPreferenceDto::Bash => Self::Bash,
            TerminalShellPreferenceDto::Zsh => Self::Zsh,
        }
    }
}

/// 实际生效或候选列表中的 shell 种类（5 个偏好 id 加 Unix 自动时的 `sh`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalShellKindDto {
    Pwsh,
    WindowsPowerShell,
    GitBash,
    Sh,
    Bash,
    Zsh,
}

impl From<ShellKind> for TerminalShellKindDto {
    fn from(value: ShellKind) -> Self {
        match value {
            ShellKind::Pwsh => Self::Pwsh,
            ShellKind::WindowsPowerShell => Self::WindowsPowerShell,
            ShellKind::GitBash => Self::GitBash,
            ShellKind::Sh => Self::Sh,
            ShellKind::Bash => Self::Bash,
            ShellKind::Zsh => Self::Zsh,
        }
    }
}

/// shell 命令语法族（对应 `command_guard::ShellSyntax`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalShellSyntaxDto {
    PowerShell,
    Posix,
}

impl From<ShellSyntax> for TerminalShellSyntaxDto {
    fn from(value: ShellSyntax) -> Self {
        match value {
            ShellSyntax::PowerShell => Self::PowerShell,
            ShellSyntax::Posix => Self::Posix,
        }
    }
}

/// 单个候选或当前生效的 shell 信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalShellOptionDto {
    pub id: TerminalShellKindDto,
    pub label: String,
    pub syntax: TerminalShellSyntaxDto,
    pub available: bool,
    pub path: Option<String>,
}

impl TerminalShellOptionDto {
    #[must_use]
    pub fn from_shell_option(option: &ShellOption) -> Self {
        Self {
            id: TerminalShellKindDto::from(option.kind),
            label: option.kind.display_name().to_owned(),
            syntax: TerminalShellSyntaxDto::from(option.kind.syntax()),
            available: option.available,
            path: option
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }

    #[must_use]
    pub fn from_resolved(resolved: &ResolvedShell) -> Self {
        Self {
            id: TerminalShellKindDto::from(resolved.kind),
            label: resolved.kind.display_name().to_owned(),
            syntax: TerminalShellSyntaxDto::from(resolved.kind.syntax()),
            available: true,
            path: Some(resolved.path.to_string_lossy().into_owned()),
        }
    }
}

/// `get_terminal_shells` 与 `set_terminal_shell` 返回的受控终端 shell 完整状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalShellsDto {
    pub selected: Option<TerminalShellPreferenceDto>,
    pub effective: Option<TerminalShellOptionDto>,
    pub selected_unavailable: bool,
    pub options: Vec<TerminalShellOptionDto>,
}

/// `set_terminal_shell` 入参：`shell: null` 表示恢复自动。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetTerminalShellInput {
    #[serde(default)]
    pub shell: Option<TerminalShellPreferenceDto>,
}
