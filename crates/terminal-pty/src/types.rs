//! PTY 会话与管理器对外公开的数据模型、事件与错误类型（ADR-0026 第 2～4 节）。

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::env::TerminalRole;
use crate::filter::SanitizerConfig;
use crate::osc633::{CommandState, CwdTrust};
use crate::shell::{ResolvedShell, ShellKind};

/// 读流合批时间窗口（ADR-0026 第 3 节）。
pub const BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(16);

/// 读流合批字节阈值（8 KiB，ADR-0026 第 3 节）。
pub const BATCH_FLUSH_BYTES: usize = 8 * 1024;

/// 单次人类写键上限（16 KiB，ADR-0026 第 4 节）。
pub const MAX_INPUT_WRITE_BYTES: usize = 16 * 1024;

/// 默认 PTY 尺寸。
pub const DEFAULT_PTY_COLS: u16 = 100;
pub const DEFAULT_PTY_ROWS: u16 = 30;

/// 终端会话元数据快照（用于列举与状态推送，绝不含内部 `nonce`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionMeta {
    pub terminal_id: String,
    pub session_id: Option<String>,
    pub role: TerminalRole,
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

/// `Agent` 托管终端执行单条命令的终态结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCommandOutcome {
    Completed {
        exit_code: i32,
        output: String,
        cwd: PathBuf,
        cwd_trust: CwdTrust,
    },
    TimedOut {
        output: String,
        cwd: PathBuf,
        cwd_trust: CwdTrust,
    },
    Cancelled {
        output: String,
        cwd: PathBuf,
        cwd_trust: CwdTrust,
    },
    Exited {
        exit_code: i32,
        output: String,
    },
}

/// PTY 引擎错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyError {
    NotFound(String),
    InvalidInput(String),
    RoleMismatch(String),
    Busy(String),
    Exited(String),
    LimitExceeded(String),
    Io(String),
}

impl fmt::Display for PtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(m)
            | Self::InvalidInput(m)
            | Self::RoleMismatch(m)
            | Self::Busy(m)
            | Self::Exited(m)
            | Self::LimitExceeded(m)
            | Self::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for PtyError {}

/// 创建 PTY 会话的参数。
#[derive(Debug, Clone)]
pub struct CreateSessionOptions {
    pub session_id: Option<String>,
    pub role: TerminalRole,
    pub shell: ResolvedShell,
    pub cwd: PathBuf,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub base_env: Option<Vec<(OsString, OsString)>>,
    pub sanitizer: SanitizerConfig,
}
