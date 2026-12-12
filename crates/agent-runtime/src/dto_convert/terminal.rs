//! `command-guard` / `terminal-pty` 领域类型与 `runtime-dto` 终端 DTO 之间的显式转换辅助。

use command_guard::ShellSyntax;
use runtime_dto::{
    TerminalCommandStateDto, TerminalCwdTrustDto, TerminalRegistryEventDto, TerminalSessionDto,
    TerminalShellKindDto, TerminalShellOptionDto, TerminalShellPreferenceDto,
    TerminalShellSyntaxDto, TerminalSnapshotDto, TerminalStreamEventDto,
};
use terminal_pty::{
    CommandState, CwdTrust, ResolvedShell, ShellKindSyntax as _, ShellOption, ShellPreference,
    TerminalRegistryEvent, TerminalSessionMeta, TerminalSnapshot, TerminalStreamEvent,
};

#[must_use]
pub(crate) const fn shell_preference_from_dto(
    value: TerminalShellPreferenceDto,
) -> ShellPreference {
    match value {
        TerminalShellPreferenceDto::Pwsh => ShellPreference::Pwsh,
        TerminalShellPreferenceDto::WindowsPowerShell => ShellPreference::WindowsPowerShell,
        TerminalShellPreferenceDto::GitBash => ShellPreference::GitBash,
        TerminalShellPreferenceDto::Bash => ShellPreference::Bash,
        TerminalShellPreferenceDto::Zsh => ShellPreference::Zsh,
    }
}

#[must_use]
pub(crate) const fn shell_syntax_to_dto(value: ShellSyntax) -> TerminalShellSyntaxDto {
    match value {
        ShellSyntax::PowerShell => TerminalShellSyntaxDto::PowerShell,
        ShellSyntax::Posix => TerminalShellSyntaxDto::Posix,
    }
}

#[must_use]
pub(crate) fn shell_option_to_dto(option: &ShellOption) -> TerminalShellOptionDto {
    TerminalShellOptionDto {
        id: TerminalShellKindDto::from(option.kind),
        label: option.kind.display_name().to_owned(),
        syntax: shell_syntax_to_dto(option.kind.syntax()),
        available: option.available,
        path: option
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    }
}

#[must_use]
pub(crate) fn resolved_shell_to_dto(resolved: &ResolvedShell) -> TerminalShellOptionDto {
    TerminalShellOptionDto {
        id: TerminalShellKindDto::from(resolved.kind),
        label: resolved.kind.display_name().to_owned(),
        syntax: shell_syntax_to_dto(resolved.kind.syntax()),
        available: true,
        path: Some(resolved.path.to_string_lossy().into_owned()),
    }
}

#[must_use]
pub(crate) const fn cwd_trust_to_dto(value: CwdTrust) -> TerminalCwdTrustDto {
    match value {
        CwdTrust::Verified => TerminalCwdTrustDto::Verified,
        CwdTrust::Untrusted => TerminalCwdTrustDto::Untrusted,
    }
}

#[must_use]
pub(crate) fn command_state_to_dto(value: CommandState) -> TerminalCommandStateDto {
    match value {
        CommandState::Idle => TerminalCommandStateDto::Idle,
        CommandState::Running {
            command_id,
            started_at_ms,
        } => TerminalCommandStateDto::Running {
            command_id,
            started_at_ms,
        },
        CommandState::Exited { exit_code } => TerminalCommandStateDto::Exited { exit_code },
    }
}

#[must_use]
pub(crate) fn terminal_session_to_dto(meta: TerminalSessionMeta) -> TerminalSessionDto {
    TerminalSessionDto {
        terminal_id: meta.terminal_id,
        shell_kind: TerminalShellKindDto::from(meta.shell_kind),
        cwd: meta.cwd.to_string_lossy().into_owned(),
        cwd_trust: cwd_trust_to_dto(meta.cwd_trust),
        cols: meta.cols,
        rows: meta.rows,
        command_state: command_state_to_dto(meta.command_state),
        alternate_screen: meta.alternate_screen,
        awaiting_input: meta.awaiting_input,
    }
}

#[must_use]
pub(crate) fn terminal_snapshot_to_dto(snapshot: TerminalSnapshot) -> TerminalSnapshotDto {
    TerminalSnapshotDto {
        terminal_id: snapshot.terminal_id,
        seq: snapshot.seq,
        cols: snapshot.cols,
        rows: snapshot.rows,
        replay_ansi: snapshot.replay_ansi,
    }
}

#[must_use]
pub(crate) fn terminal_stream_event_to_dto(event: TerminalStreamEvent) -> TerminalStreamEventDto {
    match event {
        TerminalStreamEvent::Data { seq, data } => TerminalStreamEventDto::Data { seq, data },
        TerminalStreamEvent::Exited { seq, exit_code } => {
            TerminalStreamEventDto::Exited { seq, exit_code }
        }
    }
}

#[must_use]
pub(crate) fn terminal_registry_event_to_dto(
    event: TerminalRegistryEvent,
) -> TerminalRegistryEventDto {
    match event {
        TerminalRegistryEvent::Created { session } => TerminalRegistryEventDto::Created {
            session: terminal_session_to_dto(session),
        },
        TerminalRegistryEvent::Updated { session } => TerminalRegistryEventDto::Updated {
            session: terminal_session_to_dto(session),
        },
        TerminalRegistryEvent::Exited {
            terminal_id,
            exit_code,
        } => TerminalRegistryEventDto::Exited {
            terminal_id,
            exit_code,
        },
        TerminalRegistryEvent::Closed { terminal_id } => {
            TerminalRegistryEventDto::Closed { terminal_id }
        }
    }
}
