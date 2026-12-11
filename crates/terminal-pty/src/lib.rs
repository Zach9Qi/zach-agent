#![forbid(unsafe_code)]
//! `terminal-pty`：跨平台真 PTY 终端引擎与抗伪造 OSC 633 Shell Integration（ADR-0026）。

pub mod env;
pub mod filter;
pub mod integration;
pub mod manager;
pub mod osc633;
mod process;
pub mod screen;
mod session;
pub mod shell;
pub mod types;

#[cfg(test)]
mod tests;

pub use env::{TerminalRole, build_pty_env, is_sensitive_env_key};
pub use filter::{
    ALLOWED_OSC8_SCHEMES, MAX_DSR_REPLIES_PER_CHUNK, MAX_SEQUENCE_BYTES, OutputSanitizer,
    SanitizedAction, SanitizerConfig, format_dsr_cursor_reply, sanitize_echo_command,
    sanitize_replay_ansi,
};
pub use integration::{
    ShellLaunchPlan, TempInitDir, build_launch_plan, format_agent_dispatch_line,
};
pub use manager::{MAX_AGENT_TERMINALS_PER_SESSION, PtyManager};
pub use osc633::{
    CommandState, CwdTrust, MAX_RETAINED_NONCES, Osc633Event, Osc633Tracker, Osc633Transition,
    generate_nonce, parse_osc633,
};
pub use screen::{
    DEFAULT_READ_LINES, DEFAULT_SCROLLBACK_ROWS, MAX_MODEL_OUTPUT_BYTES, MAX_READ_LINES,
    VirtualScreen, redact_and_truncate_utf8,
};
pub use shell::{
    HostShellProbe, RegistryHive, ResolvedShell, ShellKind, ShellOption, ShellPreference,
    ShellProbe, ShellResolution, git_bash_root_from_exe, list_host_shell_options,
    list_shell_options, probe_git_bash, probe_pwsh, probe_unix_shell, probe_windows_powershell,
    resolve_auto_shell, resolve_auto_shell_with, resolve_host_shell, resolve_shell,
    resolve_shell_from_options, windows_join,
};
pub use types::{
    AgentCommandOutcome, BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL, CreateSessionOptions,
    DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS, MAX_INPUT_WRITE_BYTES, PtyError, TerminalRegistryEvent,
    TerminalSessionMeta, TerminalSnapshot, TerminalStreamEvent,
};
