//! 受控终端 shell 偏好与内置真 PTY 终端 IPC DTO（契约见 ADR-0022 第 7 节、ADR-0026 第 3～4 节）。

use std::fmt;

use command_guard::ShellSyntax;
use serde::{Deserialize, Serialize};
use terminal_pty::{
    CommandState, CwdTrust, ResolvedShell, ShellKind, ShellOption, ShellPreference,
    TerminalRegistryEvent, TerminalRole, TerminalSessionMeta, TerminalSnapshot,
    TerminalStreamEvent,
};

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

/// 终端会话角色 DTO（区分人类自建终端与 Agent 托管终端，ADR-0026 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalRoleDto {
    User,
    Agent,
}

impl From<TerminalRole> for TerminalRoleDto {
    fn from(value: TerminalRole) -> Self {
        match value {
            TerminalRole::User => Self::User,
            TerminalRole::Agent => Self::Agent,
        }
    }
}

/// 终端工作目录可信度 DTO（ADR-0026 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalCwdTrustDto {
    Verified,
    Untrusted,
}

impl From<CwdTrust> for TerminalCwdTrustDto {
    fn from(value: CwdTrust) -> Self {
        match value {
            CwdTrust::Verified => Self::Verified,
            CwdTrust::Untrusted => Self::Untrusted,
        }
    }
}

/// 终端命令运行态 DTO（严禁暴露内部单次 `nonce`，ADR-0026 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TerminalCommandStateDto {
    Idle,
    Running {
        command_id: String,
        started_at_ms: u64,
    },
    Exited {
        exit_code: i32,
    },
}

impl From<CommandState> for TerminalCommandStateDto {
    fn from(value: CommandState) -> Self {
        match value {
            CommandState::Idle => Self::Idle,
            CommandState::Running {
                command_id,
                started_at_ms,
            } => Self::Running {
                command_id,
                started_at_ms,
            },
            CommandState::Exited { exit_code } => Self::Exited { exit_code },
        }
    }
}

/// 终端会话元数据 DTO（供 `terminal_create`、`terminal_list_sessions` 与 `terminal_watch_status` 返回）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionDto {
    pub terminal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub role: TerminalRoleDto,
    pub shell_kind: TerminalShellKindDto,
    pub cwd: String,
    pub cwd_trust: TerminalCwdTrustDto,
    pub cols: u16,
    pub rows: u16,
    pub command_state: TerminalCommandStateDto,
    pub alternate_screen: bool,
    pub awaiting_input: bool,
}

impl From<TerminalSessionMeta> for TerminalSessionDto {
    fn from(meta: TerminalSessionMeta) -> Self {
        Self {
            terminal_id: meta.terminal_id,
            session_id: meta.session_id,
            role: TerminalRoleDto::from(meta.role),
            shell_kind: TerminalShellKindDto::from(meta.shell_kind),
            cwd: meta.cwd.to_string_lossy().into_owned(),
            cwd_trust: TerminalCwdTrustDto::from(meta.cwd_trust),
            cols: meta.cols,
            rows: meta.rows,
            command_state: TerminalCommandStateDto::from(meta.command_state),
            alternate_screen: meta.alternate_screen,
            awaiting_input: meta.awaiting_input,
        }
    }
}

/// `terminal_attach` 原子返回的初始快照与单调序列号 DTO（ADR-0026 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshotDto {
    pub terminal_id: String,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub replay_ansi: String,
}

impl From<TerminalSnapshot> for TerminalSnapshotDto {
    fn from(snapshot: TerminalSnapshot) -> Self {
        Self {
            terminal_id: snapshot.terminal_id,
            seq: snapshot.seq,
            cols: snapshot.cols,
            rows: snapshot.rows,
            replay_ansi: snapshot.replay_ansi,
        }
    }
}

/// 终端展示轨有序增量事件 DTO（经 `terminal_attach` 的 `onData` Channel 下发，ADR-0026 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TerminalStreamEventDto {
    Data { seq: u64, data: String },
    Exited { seq: u64, exit_code: i32 },
}

impl From<TerminalStreamEvent> for TerminalStreamEventDto {
    fn from(event: TerminalStreamEvent) -> Self {
        match event {
            TerminalStreamEvent::Data { seq, data } => Self::Data { seq, data },
            TerminalStreamEvent::Exited { seq, exit_code } => Self::Exited { seq, exit_code },
        }
    }
}

/// 终端注册表状态推送事件 DTO（经 `terminal_watch_status` 的 `onStatus` Channel 下发，ADR-0026 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TerminalRegistryEventDto {
    Created { session: TerminalSessionDto },
    Updated { session: TerminalSessionDto },
    Exited { terminal_id: String, exit_code: i32 },
    Closed { terminal_id: String },
}

impl From<TerminalRegistryEvent> for TerminalRegistryEventDto {
    fn from(event: TerminalRegistryEvent) -> Self {
        match event {
            TerminalRegistryEvent::Created { session } => Self::Created {
                session: TerminalSessionDto::from(session),
            },
            TerminalRegistryEvent::Updated { session } => Self::Updated {
                session: TerminalSessionDto::from(session),
            },
            TerminalRegistryEvent::Exited {
                terminal_id,
                exit_code,
            } => Self::Exited {
                terminal_id,
                exit_code,
            },
            TerminalRegistryEvent::Closed { terminal_id } => Self::Closed { terminal_id },
        }
    }
}

/// `terminal_create` 入参：前端固定创建 `role: User`，禁止传入 `role` 或未知字段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalCreateInput {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

/// `terminal_attach` 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalAttachInput {
    pub terminal_id: String,
}

/// `terminal_write_input` 入参（人类 UI 独占，Debug 绝不输出明文击键防密码泄露，ADR-0026 第 3 节）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
pub struct TerminalResizeInput {
    pub terminal_id: String,
    pub cols: u16,
    pub rows: u16,
}

/// `terminal_close` 入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalCloseInput {
    pub terminal_id: String,
}

/// `terminal_list_sessions` 入参。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalListInput {
    #[serde(default)]
    pub session_id: Option<String>,
}
