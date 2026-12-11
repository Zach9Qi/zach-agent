//! 内置真 PTY 终端无头编排：7 项用户态命令、状态/输出通道转发与 `awaiting_input` 推送（ADR-0026 第 3～4 节）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use agent_core::CancelToken;
use terminal_pty::{
    CommandState, CreateSessionOptions, MAX_INPUT_WRITE_BYTES, PtyError, PtyManager,
    SanitizerConfig, TerminalRegistryEvent, TerminalRole, TerminalSessionMeta, TerminalStreamEvent,
};
use tokio::sync::broadcast;
use tokio::time::{Instant, MissedTickBehavior};
use workspace_sandbox::{SandboxError, canonicalize_workspace_root};

use crate::dto::{
    IpcError, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput, TerminalListInput,
    TerminalRegistryEventDto, TerminalResizeInput, TerminalSessionDto, TerminalSnapshotDto,
    TerminalStreamEventDto, TerminalWriteInput, to_ipc_error,
};

use super::{ChatRuntime, TerminalRegistrySink, TerminalStreamSink};

const AWAITING_INPUT_POLL_INTERVAL: Duration = Duration::from_secs(1);

impl ChatRuntime {
    /// 创建人类交互终端：强制固定 `role: User`，严检 `cwd` 有效性并规范化路径（ADR-0026 第 4 节）。
    pub async fn terminal_create(
        &self,
        input: TerminalCreateInput,
    ) -> Result<TerminalSessionDto, IpcError> {
        if input.cols == Some(0) || input.rows == Some(0) {
            return Err(IpcError::invalid_input("终端列数与行数必须大于 0"));
        }

        let (session_id, session_workspace) = match input.session_id {
            Some(raw) => {
                if raw.trim().is_empty() {
                    return Err(IpcError::invalid_input("sessionId 不能为空白"));
                }
                let Some(record) = self
                    .sessions
                    .storage()
                    .get_session(&raw)
                    .await
                    .map_err(|err| to_ipc_error(&err))?
                else {
                    return Err(IpcError::invalid_input(format!("会话 `{raw}` 不存在")));
                };
                (Some(raw), record.workspace_root)
            }
            None => (None, None),
        };

        let explicit_cwd = input.cwd;
        let resolved_cwd = tokio::task::spawn_blocking(move || {
            resolve_create_cwd(explicit_cwd.as_deref(), session_workspace.as_deref())
        })
        .await
        .map_err(|err| {
            IpcError::internal_error(format!("校验终端工作目录后台任务异常中止: {err}"))
        })??;

        let terminal_shell_pref = self.config.settings_snapshot().terminal_shell;
        let Some(shell) = self
            .orchestrator
            .resolve_turn_shell_snapshot(terminal_shell_pref)
            .await?
        else {
            return Err(IpcError::internal_error("当前系统未检测到可用的终端 shell"));
        };

        let pty = Arc::clone(self.orchestrator.pty());
        let opts = CreateSessionOptions {
            session_id: session_id.clone(),
            role: TerminalRole::User,
            shell,
            cwd: resolved_cwd,
            cols: input.cols,
            rows: input.rows,
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        };
        let mut meta = tokio::task::spawn_blocking(move || pty.create_session(opts))
            .await
            .map_err(|err| IpcError::internal_error(format!("启动终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)?;

        // 若创建期间绑定会话被并发删除，立即解绑为全局 User 终端，避免滞留无效 sessionId 引用。
        if let Some(ref sid) = session_id
            && self
                .sessions
                .storage()
                .get_session(sid)
                .await
                .map_err(|err| to_ipc_error(&err))?
                .is_none()
        {
            let pty_unbind = Arc::clone(self.orchestrator.pty());
            let sid_owned = sid.clone();
            let tid_owned = meta.terminal_id.clone();
            let refreshed = tokio::task::spawn_blocking(move || {
                pty_unbind.unbind_user_sessions_for(&sid_owned);
                pty_unbind.get_session_meta(&tid_owned).ok()
            })
            .await
            .map_err(|err| {
                IpcError::internal_error(format!("刷新终端状态后台任务异常中止: {err}"))
            })?;
            if let Some(updated) = refreshed {
                meta = updated;
            }
        }

        Ok(TerminalSessionDto::from(meta))
    }

    /// 原子登记终端输出订阅并截取 `seq` 快照，随后后台严格仅转发 `event.seq > snapshot.seq` 的有序事件。
    pub async fn terminal_attach(
        &self,
        input: TerminalAttachInput,
        sink: Arc<dyn TerminalStreamSink>,
    ) -> Result<TerminalSnapshotDto, IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        let (snapshot, mut rx) = self
            .orchestrator
            .pty()
            .attach(&input.terminal_id)
            .map_err(map_pty_error)?;
        let snapshot_seq = snapshot.seq;

        tokio::task::spawn(async move {
            while let Some(event) = rx.recv().await {
                let seq = match &event {
                    TerminalStreamEvent::Data { seq, .. }
                    | TerminalStreamEvent::Exited { seq, .. } => *seq,
                };
                if seq <= snapshot_seq {
                    continue;
                }
                if sink.send(TerminalStreamEventDto::from(event)).is_err() {
                    break;
                }
            }
        });

        Ok(TerminalSnapshotDto::from(snapshot))
    }

    /// 订阅终端注册表状态推送流（先订后拍防漏事件），支持 `awaiting_input` 推送与 `Lagged` 自愈。
    pub async fn terminal_watch_status(
        &self,
        sink: Arc<dyn TerminalRegistrySink>,
    ) -> Result<Vec<TerminalSessionDto>, IpcError> {
        let pty = Arc::clone(self.orchestrator.pty());
        let cancel = self.orchestrator.terminal_watch_cancel_token();
        let rx = pty.subscribe_registry();
        let initial_metas = pty.list_sessions(None);
        let initial_dtos: Vec<TerminalSessionDto> = initial_metas
            .iter()
            .cloned()
            .map(TerminalSessionDto::from)
            .collect();

        tokio::task::spawn(run_registry_watcher(
            pty,
            rx,
            initial_metas,
            sink,
            cancel,
            AWAITING_INPUT_POLL_INTERVAL,
        ));

        Ok(initial_dtos)
    }

    /// 人类 UI 独占原始击键写入（上限 16 KiB，直写 PTY master，严禁落盘或写日志）。
    pub async fn terminal_write_input(&self, input: TerminalWriteInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        if input.data.len() > MAX_INPUT_WRITE_BYTES {
            return Err(IpcError::invalid_input(format!(
                "单次终端输入超过上限 {MAX_INPUT_WRITE_BYTES} 字节"
            )));
        }
        let pty = Arc::clone(self.orchestrator.pty());
        let terminal_id = input.terminal_id;
        let bytes = input.data.into_bytes();
        tokio::task::spawn_blocking(move || pty.write_input(&terminal_id, &bytes))
            .await
            .map_err(|err| IpcError::internal_error(format!("写入终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)
    }

    /// 同步调整终端 PTY 与 `vt100` 虚拟屏行列尺寸（拒绝 0 行/列）。
    pub async fn terminal_resize(&self, input: TerminalResizeInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        if input.cols == 0 || input.rows == 0 {
            return Err(IpcError::invalid_input("终端列数与行数必须大于 0"));
        }
        let pty = Arc::clone(self.orchestrator.pty());
        let terminal_id = input.terminal_id;
        let cols = input.cols;
        let rows = input.rows;
        tokio::task::spawn_blocking(move || pty.resize(&terminal_id, cols, rows))
            .await
            .map_err(|err| {
                IpcError::internal_error(format!("调整终端尺寸后台任务异常中止: {err}"))
            })?
            .map_err(map_pty_error)
    }

    /// 关闭单个终端会话并回收其完整子进程树。
    pub async fn terminal_close(&self, input: TerminalCloseInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        let pty = Arc::clone(self.orchestrator.pty());
        let terminal_id = input.terminal_id;
        tokio::task::spawn_blocking(move || pty.close_session(&terminal_id))
            .await
            .map_err(|err| IpcError::internal_error(format!("关闭终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)
    }

    /// 列举终端会话：传入 `sessionId` 时仅返回本会话终端与全局 `User` 终端，严格隔离其他会话。
    pub fn terminal_list_sessions(
        &self,
        input: TerminalListInput,
    ) -> Result<Vec<TerminalSessionDto>, IpcError> {
        if input
            .session_id
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err(IpcError::invalid_input("sessionId 不能为空白"));
        }
        Ok(self
            .orchestrator
            .pty()
            .list_sessions(input.session_id.as_deref())
            .into_iter()
            .map(TerminalSessionDto::from)
            .collect())
    }
}

fn validate_terminal_id(raw: &str) -> Result<(), IpcError> {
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

fn resolve_create_cwd(
    explicit_cwd: Option<&str>,
    session_workspace: Option<&str>,
) -> Result<PathBuf, IpcError> {
    if let Some(raw) = explicit_cwd {
        return validate_terminal_cwd(raw);
    }
    if let Some(ws) = session_workspace
        && let Ok(valid) = validate_terminal_cwd(ws)
    {
        return Ok(valid);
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

fn map_pty_error(err: PtyError) -> IpcError {
    match err {
        PtyError::NotFound(msg)
        | PtyError::InvalidInput(msg)
        | PtyError::RoleMismatch(msg)
        | PtyError::Busy(msg)
        | PtyError::Exited(msg)
        | PtyError::LimitExceeded(msg) => IpcError::invalid_input(msg),
        PtyError::Io(msg) => IpcError::internal_error(msg),
    }
}

async fn run_registry_watcher(
    pty: Arc<PtyManager>,
    mut rx: broadcast::Receiver<TerminalRegistryEvent>,
    initial_metas: Vec<TerminalSessionMeta>,
    sink: Arc<dyn TerminalRegistrySink>,
    cancel: CancelToken,
    poll_interval: Duration,
) {
    let mut known_ids: HashSet<String> = HashSet::new();
    let mut running_awaiting: HashMap<String, bool> = HashMap::new();
    for meta in initial_metas {
        known_ids.insert(meta.terminal_id.clone());
        if matches!(meta.command_state, CommandState::Running { .. }) {
            running_awaiting.insert(meta.terminal_id, meta.awaiting_input);
        }
    }

    let mut poll_tick = tokio::time::interval_at(Instant::now() + poll_interval, poll_interval);
    poll_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        let poll_enabled = !running_awaiting.is_empty();
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            recv = rx.recv() => match recv {
                Ok(event) => {
                    let was_empty = running_awaiting.is_empty();
                    apply_registry_event_state(&mut known_ids, &mut running_awaiting, &event);
                    if was_empty && !running_awaiting.is_empty() {
                        poll_tick.reset();
                    }
                    if sink.send(TerminalRegistryEventDto::from(event)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !resync_watcher_state(&pty, &mut known_ids, &mut running_awaiting, sink.as_ref()) {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            _ = poll_tick.tick(), if poll_enabled => {
                if !poll_awaiting_input_transitions(&pty, &mut running_awaiting, sink.as_ref()) {
                    break;
                }
            }
        }
    }
}

fn apply_registry_event_state(
    known_ids: &mut HashSet<String>,
    running_awaiting: &mut HashMap<String, bool>,
    event: &TerminalRegistryEvent,
) {
    match event {
        TerminalRegistryEvent::Created { session } | TerminalRegistryEvent::Updated { session } => {
            known_ids.insert(session.terminal_id.clone());
            if matches!(session.command_state, CommandState::Running { .. }) {
                running_awaiting.insert(session.terminal_id.clone(), session.awaiting_input);
            } else {
                running_awaiting.remove(&session.terminal_id);
            }
        }
        TerminalRegistryEvent::Exited { terminal_id, .. } => {
            known_ids.insert(terminal_id.clone());
            running_awaiting.remove(terminal_id);
        }
        TerminalRegistryEvent::Closed { terminal_id } => {
            known_ids.remove(terminal_id);
            running_awaiting.remove(terminal_id);
        }
    }
}

fn compute_resync_events(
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
        let dto = TerminalSessionDto::from(meta.clone());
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
    running_awaiting: &mut HashMap<String, bool>,
    sink: &dyn TerminalRegistrySink,
) -> bool {
    let current = pty.list_sessions(None);
    let events = compute_resync_events(known_ids, &current);

    known_ids.clear();
    running_awaiting.clear();
    for meta in current {
        known_ids.insert(meta.terminal_id.clone());
        if matches!(meta.command_state, CommandState::Running { .. }) {
            running_awaiting.insert(meta.terminal_id, meta.awaiting_input);
        }
    }

    for event in events {
        if sink.send(event).is_err() {
            return false;
        }
    }
    true
}

fn poll_awaiting_input_transitions(
    pty: &PtyManager,
    running_awaiting: &mut HashMap<String, bool>,
    sink: &dyn TerminalRegistrySink,
) -> bool {
    let tracked: Vec<(String, bool)> = running_awaiting
        .iter()
        .map(|(id, awaiting)| (id.clone(), *awaiting))
        .collect();
    for (terminal_id, prev_awaiting) in tracked {
        match pty.get_session_meta(&terminal_id) {
            Ok(meta) if matches!(meta.command_state, CommandState::Running { .. }) => {
                if meta.awaiting_input != prev_awaiting {
                    running_awaiting.insert(terminal_id, meta.awaiting_input);
                    if sink
                        .send(TerminalRegistryEventDto::Updated {
                            session: TerminalSessionDto::from(meta),
                        })
                        .is_err()
                    {
                        return false;
                    }
                }
            }
            _ => {
                running_awaiting.remove(&terminal_id);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use terminal_pty::{
        CommandState, CwdTrust, ShellKind, TerminalRegistryEvent, TerminalRole, TerminalSessionMeta,
    };

    use crate::dto::TerminalRegistryEventDto;

    use super::{apply_registry_event_state, compute_resync_events};

    fn sample_meta(id: &str, state: CommandState, awaiting_input: bool) -> TerminalSessionMeta {
        TerminalSessionMeta {
            terminal_id: id.to_owned(),
            session_id: Some("sess-1".to_owned()),
            role: TerminalRole::Agent,
            shell_kind: ShellKind::Bash,
            cwd: PathBuf::from("/repo"),
            cwd_trust: CwdTrust::Verified,
            cols: 100,
            rows: 30,
            command_state: state,
            alternate_screen: false,
            awaiting_input,
        }
    }

    #[test]
    fn watcher_state_tracks_running_awaiting_and_resync_emits_closed_created_updated() {
        let mut known = HashSet::new();
        let mut running = HashMap::new();

        let created = TerminalRegistryEvent::Created {
            session: sample_meta(
                "term_1",
                CommandState::Running {
                    command_id: "cmd_1".into(),
                    started_at_ms: 100,
                },
                false,
            ),
        };
        apply_registry_event_state(&mut known, &mut running, &created);
        assert!(known.contains("term_1"));
        assert_eq!(running.get("term_1"), Some(&false));

        let updated_idle = TerminalRegistryEvent::Updated {
            session: sample_meta("term_1", CommandState::Idle, false),
        };
        apply_registry_event_state(&mut known, &mut running, &updated_idle);
        assert!(known.contains("term_1"));
        assert!(!running.contains_key("term_1"));

        // 模拟 Lagged：term_1 仍存活，term_gone 已关闭，term_2 新建。
        known.insert("term_gone".to_owned());
        let current = vec![
            sample_meta("term_1", CommandState::Idle, false),
            sample_meta("term_2", CommandState::Idle, false),
        ];
        let resync = compute_resync_events(&known, &current);
        assert_eq!(resync.len(), 3);
        assert!(matches!(
            &resync[0],
            TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_gone"
        ));
        assert!(matches!(
            &resync[1],
            TerminalRegistryEventDto::Updated { session } if session.terminal_id == "term_1"
        ));
        assert!(matches!(
            &resync[2],
            TerminalRegistryEventDto::Created { session } if session.terminal_id == "term_2"
        ));
    }

    #[tokio::test]
    async fn run_registry_watcher_recovers_from_broadcast_lagged_and_stops_on_cancel() {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use agent_core::{CancelSource, lock_unpoisoned};
        use terminal_pty::{
            CreateSessionOptions, PtyManager, SanitizerConfig, ShellPreference, resolve_host_shell,
        };
        use tokio::sync::{Notify, broadcast};

        use super::{TerminalRegistrySink, run_registry_watcher};

        struct RecordingSink {
            events: Mutex<Vec<TerminalRegistryEventDto>>,
            notify: Notify,
        }
        impl RecordingSink {
            fn new() -> Self {
                Self {
                    events: Mutex::new(Vec::new()),
                    notify: Notify::new(),
                }
            }
            async fn wait_for<F>(&self, timeout: Duration, pred: F)
            where
                F: Fn(&[TerminalRegistryEventDto]) -> bool,
            {
                let deadline = tokio::time::Instant::now() + timeout;
                loop {
                    let notified = self.notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if pred(&lock_unpoisoned(&self.events)) {
                        return;
                    }
                    let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
                    assert!(
                        !remain.is_zero(),
                        "等待 Lagged 自愈事件超时，已收到：{:?}",
                        lock_unpoisoned(&self.events)
                    );
                    let _ = tokio::time::timeout(remain, notified.as_mut()).await;
                }
            }
        }
        impl TerminalRegistrySink for RecordingSink {
            fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String> {
                lock_unpoisoned(&self.events).push(event);
                self.notify.notify_waiters();
                Ok(())
            }
        }

        let tmp_dir = std::env::temp_dir().join(format!(
            "zach-agent-pty-lag-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp_dir).expect("创建临时测试目录失败");

        let shell = resolve_host_shell(ShellPreference::Auto)
            .resolved
            .expect("宿主必须有可用 shell");
        let pty = Arc::new(PtyManager::new());
        let make_opts = || CreateSessionOptions {
            role: TerminalRole::User,
            session_id: None,
            shell: shell.clone(),
            cwd: tmp_dir.clone(),
            cols: Some(80),
            rows: Some(24),
            sanitizer: SanitizerConfig::default(),
            base_env: None,
        };
        let keep_meta = pty.create_session(make_opts()).expect("创建保留终端失败");
        let new_meta = pty.create_session(make_opts()).expect("创建新增终端失败");

        // 容量 2 的广播通道预先写入 4 条事件，确保 watcher 首次 recv 必然命中 RecvError::Lagged。
        let (lag_tx, lag_rx) = broadcast::channel::<TerminalRegistryEvent>(2);
        for idx in 0..4 {
            let _ = lag_tx.send(TerminalRegistryEvent::Closed {
                terminal_id: format!("noise_{idx}"),
            });
        }

        let sink = Arc::new(RecordingSink::new());
        let cancel = CancelSource::new();
        let initial_metas = vec![
            keep_meta.clone(),
            sample_meta("term_gone", CommandState::Idle, false),
        ];

        let handle = tokio::task::spawn(run_registry_watcher(
            Arc::clone(&pty),
            lag_rx,
            initial_metas,
            Arc::clone(&sink) as Arc<dyn TerminalRegistrySink>,
            cancel.token(),
            Duration::from_secs(60),
        ));

        let keep_id = keep_meta.terminal_id.clone();
        let new_id = new_meta.terminal_id.clone();
        sink.wait_for(Duration::from_secs(5), |events| {
            let saw_closed = events.iter().any(|ev| {
                matches!(ev, TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_gone")
            });
            let saw_updated = events.iter().any(|ev| {
                matches!(ev, TerminalRegistryEventDto::Updated { session } if session.terminal_id == keep_id)
            });
            let saw_created = events.iter().any(|ev| {
                matches!(ev, TerminalRegistryEventDto::Created { session } if session.terminal_id == new_id)
            });
            saw_closed && saw_updated && saw_created
        })
        .await;

        // Lagged 自愈后 watcher 应保持存活并继续转发后续实时事件。
        let _ = lag_tx.send(TerminalRegistryEvent::Closed {
            terminal_id: "term_live_after_lag".into(),
        });
        sink.wait_for(Duration::from_secs(5), |events| {
            events.iter().any(|ev| {
                matches!(ev, TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_live_after_lag")
            })
        })
        .await;

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("取消后 watcher 必须及时退出")
            .expect("watcher 任务不得 panic");
        assert_eq!(
            Arc::strong_count(&sink),
            1,
            "watcher 退出后必须释放 TerminalRegistrySink 引用"
        );

        pty.shutdown_all();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
