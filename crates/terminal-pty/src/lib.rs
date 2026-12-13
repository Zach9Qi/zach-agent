#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `terminal-pty`：跨平台单一真 PTY 终端引擎（全局人类交互终端 + 一次性按需 Agent 命令 PTY，ADR-0026）。

pub mod env;
pub mod ephemeral;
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

pub use env::{PtyEnvProfile, build_pty_env, is_sensitive_env_key};
pub use ephemeral::run_ephemeral_command;
pub use filter::{
    ALLOWED_OSC8_SCHEMES, MAX_DSR_REPLIES_PER_CHUNK, MAX_SEQUENCE_BYTES, OutputSanitizer,
    SanitizedAction, SanitizerConfig, format_dsr_cursor_reply, sanitize_replay_ansi,
};
pub use integration::{
    EphemeralLaunchPlan, GIT_BASH_COMMAND_ENV, ShellLaunchPlan, TempInitDir,
    build_ephemeral_launch_plan, build_launch_plan,
};
pub use manager::PtyManager;
pub use osc633::{
    CommandState, CwdTrust, Osc633Event, Osc633Tracker, Osc633Transition, generate_nonce,
    parse_osc633,
};
pub use screen::{
    CapturedScreenOutput, DEFAULT_READ_LINES, DEFAULT_SCROLLBACK_ROWS, MAX_MODEL_OUTPUT_BYTES,
    MAX_READ_LINES, VirtualScreen, redact_and_truncate_utf8, redact_display_and_truncate_utf8,
    truncate_display_tail_utf8, truncate_utf8_prefix_preserving_sgr,
    truncate_utf8_suffix_preserving_sgr,
};
pub use shell::{
    HostShellProbe, RegistryHive, ResolvedShell, ShellKind, ShellKindSyntax, ShellOption,
    ShellPreference, ShellProbe, ShellResolution, git_bash_root_from_exe, list_host_shell_options,
    list_shell_options, probe_git_bash, probe_pwsh, probe_unix_shell, probe_windows_powershell,
    resolve_auto_shell, resolve_auto_shell_with, resolve_host_shell, resolve_shell,
    resolve_shell_from_options, shell_syntax, windows_join,
};
pub use types::{
    BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL, CreateSessionOptions, DEFAULT_PTY_COLS,
    DEFAULT_PTY_ROWS, EphemeralCommandOptions, EphemeralCommandOutcome,
    MAX_EPHEMERAL_COMMAND_UTF16_UNITS, MAX_INPUT_WRITE_BYTES, PtyError, TerminalRegistryEvent,
    TerminalSessionMeta, TerminalSnapshot, TerminalStreamEvent,
};
