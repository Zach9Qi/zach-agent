//! 内置真 PTY 终端无头编排：7 项用户态命令、状态/输出通道转发与 `awaiting_input` 推送（ADR-0026 第 3～4 节）。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::CancelToken;
use terminal_pty::{
    CreateSessionOptions, MAX_INPUT_WRITE_BYTES, PtyError, PtyManager, SanitizerConfig,
    TerminalRegistryEvent, TerminalSessionMeta, TerminalStreamEvent,
};
use tokio::sync::{broadcast, mpsc};
use workspace_sandbox::{SandboxError, canonicalize_workspace_root};

use crate::dto::{
    IpcError, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput,
    TerminalRegistryEventDto, TerminalResizeInput, TerminalSessionDto, TerminalSnapshotDto,
    TerminalStreamEventDto, TerminalWriteInput,
};

use super::{ChatRuntime, TerminalRegistrySink, TerminalStreamSink};

impl ChatRuntime {
    /// 创建全局人类交互终端：严检 `cwd` 有效性并规范化路径，默认优先落到调用方传入目录或用户主目录（ADR-0026 第 3 节）。
    pub async fn terminal_create(
        &self,
        input: TerminalCreateInput,
    ) -> Result<TerminalSessionDto, IpcError> {
        if input.cols == Some(0) || input.rows == Some(0) {
            return Err(IpcError::invalid_input("终端列数与行数必须大于 0"));
        }

        let explicit_cwd = input.cwd;
        let resolved_cwd =
            tokio::task::spawn_blocking(move || resolve_create_cwd(explicit_cwd.as_deref()))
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
            shell,
            cwd: resolved_cwd,
            cols: input.cols,
            rows: input.rows,
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        };
        let meta = tokio::task::spawn_blocking(move || pty.create_session(opts))
            .await
            .map_err(|err| IpcError::internal_error(format!("启动终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)?;

        Ok(TerminalSessionDto::from(meta))
    }

    /// 原子登记终端输出订阅并截取 `seq` 快照，随后后台严格仅转发 `event.seq > snapshot.seq` 的有序事件，
    /// 并监听运行时全局关闭取消令牌，确保退出时转发任务立即干净中止。
    pub async fn terminal_attach(
        &self,
        input: TerminalAttachInput,
        sink: Arc<dyn TerminalStreamSink>,
    ) -> Result<TerminalSnapshotDto, IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        let shutdown = self.orchestrator.terminal_watch_cancel_token();
        let (snapshot, rx) = self
            .orchestrator
            .pty()
            .attach(&input.terminal_id)
            .map_err(map_pty_error)?;
        let snapshot_seq = snapshot.seq;

        tokio::task::spawn(run_attach_forwarder(rx, snapshot_seq, sink, shutdown));

        Ok(TerminalSnapshotDto::from(snapshot))
    }

    /// 订阅终端注册表状态推送流（先订后拍防漏事件），新订阅先取消上一代 watcher，
    /// 转发 `terminal-pty` 事件驱动广播（含 `awaiting_input`）并在 `Lagged` 时自动全量对齐。
    pub async fn terminal_watch_status(
        &self,
        sink: Arc<dyn TerminalRegistrySink>,
    ) -> Result<Vec<TerminalSessionDto>, IpcError> {
        let pty = Arc::clone(self.orchestrator.pty());
        let (watcher_cancel, shutdown_cancel) = self.orchestrator.begin_terminal_status_watch();
        let rx = pty.subscribe_registry();
        let initial_metas = pty.list_sessions();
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
            watcher_cancel,
            shutdown_cancel,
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

    /// 列举全部全局用户终端会话元数据。
    pub fn terminal_list_sessions(&self) -> Result<Vec<TerminalSessionDto>, IpcError> {
        Ok(self
            .orchestrator
            .pty()
            .list_sessions()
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

fn resolve_create_cwd(explicit_cwd: Option<&str>) -> Result<PathBuf, IpcError> {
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

fn map_pty_error(err: PtyError) -> IpcError {
    match err {
        PtyError::NotFound(msg) | PtyError::InvalidInput(msg) | PtyError::Exited(msg) => {
            IpcError::invalid_input(msg)
        }
        PtyError::Io(msg) => IpcError::internal_error(msg),
    }
}

async fn run_attach_forwarder(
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
        if sink.send(TerminalStreamEventDto::from(event)).is_err() {
            break;
        }
    }
}

async fn run_registry_watcher(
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
                    if sink.send(TerminalRegistryEventDto::from(event)).is_err() {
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

fn apply_registry_event_state(known_ids: &mut HashSet<String>, event: &TerminalRegistryEvent) {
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use agent_core::{CancelSource, lock_unpoisoned};
    use terminal_pty::{
        CommandState, CreateSessionOptions, CwdTrust, PtyManager, SanitizerConfig, ShellKind,
        ShellPreference, TerminalRegistryEvent, TerminalSessionMeta, TerminalStreamEvent,
        resolve_host_shell,
    };
    use tokio::sync::{Notify, broadcast, mpsc};

    use crate::dto::{TerminalRegistryEventDto, TerminalStreamEventDto};

    use super::{
        TerminalRegistrySink, TerminalStreamSink, apply_registry_event_state,
        compute_resync_events, run_attach_forwarder, run_registry_watcher,
    };

    fn sample_meta(id: &str, state: CommandState, awaiting_input: bool) -> TerminalSessionMeta {
        TerminalSessionMeta {
            terminal_id: id.to_owned(),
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
    fn watcher_state_tracks_known_ids_and_resync_emits_closed_created_updated() {
        let mut known = HashSet::new();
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
        apply_registry_event_state(&mut known, &created);
        assert!(known.contains("term_1"));

        // 模拟 Lagged：term_1 仍存活，term_gone 已关闭，term_2 新建。
        known.insert("term_gone".to_owned());
        let current = vec![
            sample_meta("term_1", CommandState::Idle, false),
            sample_meta("term_2", CommandState::Idle, false),
        ];
        let resync = compute_resync_events(&known, &current);
        assert_eq!(resync.len(), 3);
        assert!(
            matches!(&resync[0], TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_gone")
        );
        assert!(
            matches!(&resync[1], TerminalRegistryEventDto::Updated { session } if session.terminal_id == "term_1")
        );
        assert!(
            matches!(&resync[2], TerminalRegistryEventDto::Created { session } if session.terminal_id == "term_2")
        );
    }

    #[tokio::test]
    async fn run_attach_forwarder_stops_immediately_on_shutdown_cancel() {
        #[derive(Default)]
        struct CaptureSink(Mutex<Vec<TerminalStreamEventDto>>);
        impl TerminalStreamSink for CaptureSink {
            fn send(&self, event: TerminalStreamEventDto) -> Result<(), String> {
                lock_unpoisoned(&self.0).push(event);
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel::<TerminalStreamEvent>(8);
        let sink = Arc::new(CaptureSink::default());
        let shutdown = CancelSource::new();
        let handle = tokio::task::spawn(run_attach_forwarder(
            rx,
            5,
            Arc::clone(&sink) as Arc<dyn TerminalStreamSink>,
            shutdown.token(),
        ));
        let _ = tx
            .send(TerminalStreamEvent::Data {
                seq: 5,
                data: "stale".into(),
            })
            .await;
        let _ = tx
            .send(TerminalStreamEvent::Data {
                seq: 6,
                data: "fresh".into(),
            })
            .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while lock_unpoisoned(&sink.0).is_empty() {
            assert!(tokio::time::Instant::now() < deadline, "等待首条增量超时");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(lock_unpoisoned(&sink.0).len(), 1);
        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("shutdown 后 attach 转发任务必须立即退出")
            .expect("attach 转发任务不得 panic");
        assert_eq!(Arc::strong_count(&sink), 1);
        drop(tx);
    }

    #[tokio::test]
    async fn run_registry_watcher_recovers_from_broadcast_lagged_and_stops_on_cancel() {
        #[derive(Default)]
        struct RecordingSink {
            events: Mutex<Vec<TerminalRegistryEventDto>>,
            notify: Notify,
        }
        impl RecordingSink {
            async fn wait_for<F: Fn(&[TerminalRegistryEventDto]) -> bool>(
                &self,
                timeout: Duration,
                pred: F,
            ) {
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

        let shell = resolve_host_shell(if cfg!(windows) {
            ShellPreference::WindowsPowerShell
        } else {
            ShellPreference::Auto
        })
        .resolved
        .expect("宿主必须有可用 shell");
        let pty = Arc::new(PtyManager::new());
        let make_opts = || CreateSessionOptions {
            shell: shell.clone(),
            cwd: tmp_dir.clone(),
            cols: Some(80),
            rows: Some(24),
            sanitizer: SanitizerConfig::default(),
            base_env: None,
        };
        let (keep_meta, new_meta) = std::thread::scope(|scope| {
            let h1 = scope.spawn(|| pty.create_session(make_opts()).expect("创建保留终端失败"));
            let h2 = scope.spawn(|| pty.create_session(make_opts()).expect("创建新增终端失败"));
            (h1.join().expect("线程 1"), h2.join().expect("线程 2"))
        });

        let (lag_tx, lag_rx) = broadcast::channel::<TerminalRegistryEvent>(2);
        for idx in 0..4 {
            let _ = lag_tx.send(TerminalRegistryEvent::Closed {
                terminal_id: format!("noise_{idx}"),
            });
        }

        let sink = Arc::new(RecordingSink::default());
        let cancel = CancelSource::new();
        let shutdown_cancel = CancelSource::new();
        let handle = tokio::task::spawn(run_registry_watcher(
            Arc::clone(&pty),
            lag_rx,
            vec![
                keep_meta.clone(),
                sample_meta("term_gone", CommandState::Idle, false),
            ],
            Arc::clone(&sink) as Arc<dyn TerminalRegistrySink>,
            cancel.token(),
            shutdown_cancel.token(),
        ));

        let (keep_id, new_id) = (keep_meta.terminal_id.clone(), new_meta.terminal_id.clone());
        sink.wait_for(Duration::from_secs(5), |events| {
            events.iter().any(|ev| matches!(ev, TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_gone"))
                && events.iter().any(|ev| matches!(ev, TerminalRegistryEventDto::Updated { session } if session.terminal_id == keep_id))
                && events.iter().any(|ev| matches!(ev, TerminalRegistryEventDto::Created { session } if session.terminal_id == new_id))
        })
        .await;

        let _ = lag_tx.send(TerminalRegistryEvent::Closed {
            terminal_id: "term_live_after_lag".into(),
        });
        sink.wait_for(Duration::from_secs(5), |events| {
            events.iter().any(|ev| matches!(ev, TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_live_after_lag"))
        })
        .await;

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("取消后 watcher 必须及时退出")
            .expect("watcher 任务不得 panic");
        assert_eq!(Arc::strong_count(&sink), 1);

        pty.shutdown_all();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
