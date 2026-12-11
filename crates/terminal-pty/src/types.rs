//! PTY 会话与一次性命令执行对外公开的数据模型、事件与错误类型（ADR-0026 第 2～4 节）。

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::filter::SanitizerConfig;
use crate::osc633::{CommandState, CwdTrust};
use crate::shell::{ResolvedShell, ShellKind};

/// 读流合批时间窗口（ADR-0026 第 3 节）。
pub const BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(16);

/// 读流合批字节阈值（8 KiB，ADR-0026 第 3 节）。
pub const BATCH_FLUSH_BYTES: usize = 8 * 1024;

/// 单次人类写键上限（16 KiB，ADR-0026 第 4 节）。
pub const MAX_INPUT_WRITE_BYTES: usize = 16 * 1024;

/// 单条一次性命令允许的最大 UTF-16 码元数（低于 Windows `CreateProcess` 32,767 上限）。
pub const MAX_EPHEMERAL_COMMAND_UTF16_UNITS: usize = 8_192;

/// 默认 PTY 尺寸。
pub const DEFAULT_PTY_COLS: u16 = 100;
pub const DEFAULT_PTY_ROWS: u16 = 30;

/// 全局人类交互终端元数据快照（用于列举与状态推送）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionMeta {
    pub terminal_id: String,
    pub shell_kind: ShellKind,
    pub cwd: PathBuf,
    pub cwd_trust: CwdTrust,
    pub cols: u16,
    pub rows: u16,
    pub command_state: CommandState,
    pub alternate_screen: bool,
    pub awaiting_input: bool,
}

/// `attach` 原子返回的初始快照与单调序列号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshot {
    pub terminal_id: String,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub replay_ansi: String,
}

/// 面向前端展示轨的有序增量事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TerminalStreamEvent {
    Data { seq: u64, data: String },
    Exited { seq: u64, exit_code: i32 },
}

/// 终端注册表状态推送事件（驱动顶栏呼吸点与多标签实时同步）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TerminalRegistryEvent {
    Created { session: TerminalSessionMeta },
    Updated { session: TerminalSessionMeta },
    Exited { terminal_id: String, exit_code: i32 },
    Closed { terminal_id: String },
}

/// 一次性 Agent 命令真 PTY 执行入参。
#[derive(Debug, Clone)]
pub struct EphemeralCommandOptions {
    pub shell: ResolvedShell,
    pub command: String,
    pub cwd: PathBuf,
    pub timeout: Duration,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub base_env: Option<Vec<(OsString, OsString)>>,
    pub sanitizer: SanitizerConfig,
}

/// 一次性 Agent 命令真 PTY 执行终态结果（双轨脱敏：纯文本给模型，安全 SGR 给前端展示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EphemeralCommandOutcome {
    Completed {
        exit_code: i32,
        plain_output: String,
        display_ansi: String,
    },
    TimedOut {
        plain_output: String,
        display_ansi: String,
    },
    Cancelled {
        plain_output: String,
        display_ansi: String,
    },
}

/// PTY 引擎错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyError {
    NotFound(String),
    InvalidInput(String),
    Exited(String),
    Io(String),
}

impl fmt::Display for PtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(m) | Self::InvalidInput(m) | Self::Exited(m) | Self::Io(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for PtyError {}

/// 创建全局人类交互 PTY 会话的参数。
#[derive(Debug, Clone)]
pub struct CreateSessionOptions {
    pub shell: ResolvedShell,
    pub cwd: PathBuf,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub base_env: Option<Vec<(OsString, OsString)>>,
    pub sanitizer: SanitizerConfig,
}
