//! 终端编排校验、路径解析与异步流/状态转发循环。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::CancelToken;
use runtime_dto::{IpcError, TerminalRegistryEventDto};
use terminal_pty::{
    PtyError, PtyManager, TerminalRegistryEvent, TerminalSessionMeta, TerminalStreamEvent,
};
use tokio::sync::{broadcast, mpsc};
use workspace_sandbox::{SandboxError, canonicalize_workspace_root};

use crate::dto_convert::{
    terminal_registry_event_to_dto, terminal_session_to_dto, terminal_stream_event_to_dto,
};

use super::super::{TerminalRegistrySink, TerminalStreamSink};

pub(super) fn validate_terminal_id(raw: &str) -> Result<(), IpcError> {
    if raw.trim().is_empty() {
        return Err(IpcError::invalid_input("terminalId 不能为空"));
    }
    Ok(())
}

fn validate_terminal_cwd(raw: &str) -> Result<PathBuf, IpcError> {
    canonicalize_workspace_root(raw)
        .map(PathBuf::from)
        .map_err(|err| match err {
            SandboxError::InvalidWorkspaceRoot { reason, .. } => IpcError::invalid_input(reason),
        })
}

pub(super) fn resolve_create_cwd(explicit_cwd: Option<&str>) -> Result<PathBuf, IpcError> {
    if let Some(raw) = explicit_cwd {
        return validate_terminal_cwd(raw);
    }
    resolve_default_host_cwd()
}

fn resolve_default_host_cwd() -> Result<PathBuf, IpcError> {
    let mut candidates: Vec<String> = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            candidates.push(profile);
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            candidates.push(format!("{drive}{path}"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(home);
    }
    if let Ok(cur) = std::env::current_dir()
        && let Some(text) = cur.to_str()
    {
        candidates.push(text.to_owned());
    }
    for candidate in candidates {
        if let Ok(canonical) = validate_terminal_cwd(&candidate) {
            return Ok(canonical);
        }
    }
    Err(IpcError::internal_error(
        "无法解析默认终端工作目录，请显式指定有效目录",
    ))
}

pub(super) fn map_pty_error(err: PtyError) -> IpcError {
    match err {
        PtyError::NotFound(msg) | PtyError::InvalidInput(msg) | PtyError::Exited(msg) => {
            IpcError::invalid_input(msg)
        }
        PtyError::Io(msg) => IpcError::internal_error(msg),
    }
}

pub(super) async fn run_attach_forwarder(
    mut rx: mpsc::Receiver<TerminalStreamEvent>,
    snapshot_seq: u64,
    sink: Arc<dyn TerminalStreamSink>,
    shutdown: CancelToken,
) {
    loop {
        let event = tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            ev = rx.recv() => match ev {
                Some(ev) => ev,
                None => break,
            },
        };
        let seq = match &event {
            TerminalStreamEvent::Data { seq, .. } | TerminalStreamEvent::Exited { seq, .. } => *seq,
        };
        if seq <= snapshot_seq {
            continue;
        }
        if sink.send(terminal_stream_event_to_dto(event)).is_err() {
            break;
        }
    }
}

pub(super) async fn run_registry_watcher(
    pty: Arc<PtyManager>,
    mut rx: broadcast::Receiver<TerminalRegistryEvent>,
    initial_metas: Vec<TerminalSessionMeta>,
    sink: Arc<dyn TerminalRegistrySink>,
    watcher_cancel: CancelToken,
    shutdown_cancel: CancelToken,
) {
    let mut known_ids: HashSet<String> = initial_metas
        .into_iter()
        .map(|meta| meta.terminal_id)
        .collect();

    loop {
        tokio::select! {
            biased;
            () = watcher_cancel.cancelled() => break,
            () = shutdown_cancel.cancelled() => break,
            recv = rx.recv() => match recv {
                Ok(event) => {
                    apply_registry_event_state(&mut known_ids, &event);
                    if sink.send(terminal_registry_event_to_dto(event)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !resync_watcher_state(&pty, &mut known_ids, sink.as_ref()) {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
}

pub(super) fn apply_registry_event_state(
    known_ids: &mut HashSet<String>,
    event: &TerminalRegistryEvent,
) {
    match event {
        TerminalRegistryEvent::Created { session } | TerminalRegistryEvent::Updated { session } => {
            known_ids.insert(session.terminal_id.clone());
        }
        TerminalRegistryEvent::Exited { terminal_id, .. } => {
            known_ids.insert(terminal_id.clone());
        }
        TerminalRegistryEvent::Closed { terminal_id } => {
            known_ids.remove(terminal_id);
        }
    }
}

pub(super) fn compute_resync_events(
    known_ids: &HashSet<String>,
    current: &[TerminalSessionMeta],
) -> Vec<TerminalRegistryEventDto> {
    let current_ids: HashSet<&str> = current.iter().map(|m| m.terminal_id.as_str()).collect();
    let mut closed: Vec<String> = known_ids
        .iter()
        .filter(|id| !current_ids.contains(id.as_str()))
        .cloned()
        .collect();
    closed.sort();

    let mut events = Vec::with_capacity(closed.len() + current.len());
    for terminal_id in closed {
        events.push(TerminalRegistryEventDto::Closed { terminal_id });
    }
    for meta in current {
        let dto = terminal_session_to_dto(meta.clone());
        if known_ids.contains(&meta.terminal_id) {
            events.push(TerminalRegistryEventDto::Updated { session: dto });
        } else {
            events.push(TerminalRegistryEventDto::Created { session: dto });
        }
    }
    events
}

fn resync_watcher_state(
    pty: &PtyManager,
    known_ids: &mut HashSet<String>,
    sink: &dyn TerminalRegistrySink,
) -> bool {
    let current = pty.list_sessions();
    let events = compute_resync_events(known_ids, &current);

    known_ids.clear();
    for meta in current {
        known_ids.insert(meta.terminal_id);
    }

    for event in events {
        if sink.send(event).is_err() {
            return false;
        }
    }
    true
}
