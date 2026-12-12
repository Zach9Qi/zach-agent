//! 受控终端 shell 偏好与内置真 PTY 终端 IPC DTO（契约见 ADR-0022 第 7 节、ADR-0026 第 3～4 节）。

use std::fmt;

use agent_core::ShellKind;
use serde::{Deserialize, Serialize};

/// 持久化至 `settings.json` 与 `set_terminal_shell` 入参使用的 shell 偏好（不含 `sh`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalShellPreference", export_to = "terminal/")
)]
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

    /// 面向错误提示的显示名（复用 `agent-core::ShellKind::display_name` 单一真相源）。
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

/// 实际生效或候选列表中的 shell 种类（5 个偏好 id 加 Unix 自动时的 `sh`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalShellKind", export_to = "terminal/")
)]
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
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalShellSyntax", export_to = "terminal/")
)]
pub enum TerminalShellSyntaxDto {
    PowerShell,
    Posix,
}

/// 单个候选或当前生效的 shell 信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalShellOptionDto {
    pub id: TerminalShellKindDto,
    pub label: String,
    pub syntax: TerminalShellSyntaxDto,
    pub available: bool,
    pub path: Option<String>,
}

/// `get_terminal_shells` 与 `set_terminal_shell` 返回的受控终端 shell 完整状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalShellsDto {
    pub selected: Option<TerminalShellPreferenceDto>,
    pub effective: Option<TerminalShellOptionDto>,
    pub selected_unavailable: bool,
    pub options: Vec<TerminalShellOptionDto>,
}

/// `set_terminal_shell` 入参：`shell: null` 表示恢复自动。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct SetTerminalShellInput {
    #[serde(default)]
    pub shell: Option<TerminalShellPreferenceDto>,
}

/// 终端工作目录可信度 DTO（ADR-0026 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalCwdTrust", export_to = "terminal/")
)]
pub enum TerminalCwdTrustDto {
    Verified,
    Untrusted,
}

/// 终端命令运行态 DTO（严禁暴露内部单次 `nonce`，ADR-0026 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalCommandState", export_to = "terminal/")
)]
pub enum TerminalCommandStateDto {
    Idle,
    Running {
        command_id: String,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        started_at_ms: u64,
    },
    Exited {
        exit_code: i32,
    },
}

/// 全局用户终端会话元数据 DTO（供 `terminal_create`、`terminal_list_sessions` 与 `terminal_watch_status` 返回）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalSessionDto {
    pub terminal_id: String,
    pub shell_kind: TerminalShellKindDto,
    pub cwd: String,
    pub cwd_trust: TerminalCwdTrustDto,
    pub cols: u16,
    pub rows: u16,
    pub command_state: TerminalCommandStateDto,
    pub alternate_screen: bool,
    pub awaiting_input: bool,
}

/// `terminal_attach` 原子返回的初始快照与单调序列号 DTO（ADR-0026 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalSnapshotDto {
    pub terminal_id: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub replay_ansi: String,
}

/// 终端展示轨有序增量事件 DTO（经 `terminal_attach` 的 `onData` Channel 下发，ADR-0026 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalStreamEvent", export_to = "terminal/")
)]
pub enum TerminalStreamEventDto {
    Data {
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        seq: u64,
        data: String,
    },
    Exited {
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        seq: u64,
        exit_code: i32,
    },
}

/// 终端注册表状态推送事件 DTO（经 `terminal_watch_status` 的 `onStatus` Channel 下发，ADR-0026 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "TerminalRegistryEvent", export_to = "terminal/")
)]
pub enum TerminalRegistryEventDto {
    Created { session: TerminalSessionDto },
    Updated { session: TerminalSessionDto },
    Exited { terminal_id: String, exit_code: i32 },
    Closed { terminal_id: String },
}

/// `terminal_create` 入参：创建全局用户交互终端，禁止传入未知字段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalCreateInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub cwd: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub cols: Option<u16>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub rows: Option<u16>,
}

/// `terminal_attach` 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalAttachInput {
    pub terminal_id: String,
}

/// `terminal_write_input` 入参（人类 UI 独占，Debug 绝不输出明文击键防密码泄露，ADR-0026 第 3 节）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalWriteInput {
    pub terminal_id: String,
    pub data: String,
}

impl fmt::Debug for TerminalWriteInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalWriteInput")
            .field("terminal_id", &self.terminal_id)
            .field("data", &"[REDACTED]")
            .finish()
    }
}

/// `terminal_resize` 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalResizeInput {
    pub terminal_id: String,
    pub cols: u16,
    pub rows: u16,
}

/// `terminal_close` 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "terminal/")
)]
pub struct TerminalCloseInput {
    pub terminal_id: String,
}
