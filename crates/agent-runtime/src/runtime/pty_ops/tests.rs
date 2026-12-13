use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{CancelSource, lock_unpoisoned};
#[cfg(windows)]
use runtime_dto::TerminalShellPreferenceDto;
use runtime_dto::{
    TerminalAttachInput, TerminalCreateInput, TerminalRegistryEventDto, TerminalResizeInput,
    TerminalStreamEventDto, TerminalWriteInput,
};
use terminal_pty::{
    CommandState, CreateSessionOptions, CwdTrust, HostShellProbe, PtyManager, SanitizerConfig,
    ShellKind, ShellPreference, ShellProbe, TerminalRegistryEvent, TerminalSessionMeta,
    TerminalStreamEvent, resolve_host_shell,
};
use tokio::sync::{Notify, broadcast, mpsc};

use super::forward::{
    apply_registry_event_state, compute_resync_events, run_attach_forwarder, run_registry_watcher,
};
use super::{TerminalOrchestrator, TerminalRegistrySink, TerminalStreamSink};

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

#[derive(Default)]
struct RecordingRegistrySink {
    events: Mutex<Vec<TerminalRegistryEventDto>>,
    notify: Notify,
}

impl RecordingRegistrySink {
    fn snapshot(&self) -> Vec<TerminalRegistryEventDto> {
        lock_unpoisoned(&self.events).clone()
    }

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
                "等待终端注册表事件超时，已收到：{:?}",
                lock_unpoisoned(&self.events)
            );
            let _ = tokio::time::timeout(remain, notified.as_mut()).await;
        }
    }
}

impl TerminalRegistrySink for RecordingRegistrySink {
    fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String> {
        lock_unpoisoned(&self.events).push(event);
        self.notify.notify_waiters();
        Ok(())
    }
}

#[derive(Default)]
struct RecordingStreamSink {
    events: Mutex<Vec<TerminalStreamEventDto>>,
    notify: Notify,
}

impl RecordingStreamSink {
    async fn wait_for<F: Fn(&[TerminalStreamEventDto]) -> bool>(&self, timeout: Duration, pred: F) {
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
                "等待终端流事件超时，已收到：{:?}",
                lock_unpoisoned(&self.events)
            );
            let _ = tokio::time::timeout(remain, notified.as_mut()).await;
        }
    }
}

impl TerminalStreamSink for RecordingStreamSink {
    fn send(&self, event: TerminalStreamEventDto) -> Result<(), String> {
        lock_unpoisoned(&self.events).push(event);
        self.notify.notify_waiters();
        Ok(())
    }
}

async fn wait_arc_exclusive<T>(arc: &Arc<T>, timeout: Duration, label: &str) {
    let deadline = tokio::time::Instant::now() + timeout;
    while Arc::strong_count(arc) > 1 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label} 未在限定时间内退出释放引用，当前 strong_count={}",
            Arc::strong_count(arc)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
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

    // 模拟 Lagged：term_1 仍存活且进入 awaiting_input，term_gone 已关闭，term_2 新建。
    known.insert("term_gone".to_owned());
    let current = vec![
        sample_meta(
            "term_1",
            CommandState::Running {
                command_id: "cmd_1".into(),
                started_at_ms: 100,
            },
            true,
        ),
        sample_meta("term_2", CommandState::Idle, false),
    ];
    let resync = compute_resync_events(&known, &current);
    assert_eq!(resync.len(), 3);
    assert!(
        matches!(&resync[0], TerminalRegistryEventDto::Closed { terminal_id } if terminal_id == "term_gone")
    );
    assert!(
        matches!(&resync[1], TerminalRegistryEventDto::Updated { session } if session.terminal_id == "term_1" && session.awaiting_input)
    );
    assert!(
        matches!(&resync[2], TerminalRegistryEventDto::Created { session } if session.terminal_id == "term_2")
    );
}

#[tokio::test]
async fn run_attach_forwarder_stops_immediately_on_shutdown_cancel() {
    let (tx, rx) = mpsc::channel::<TerminalStreamEvent>(8);
    let sink = Arc::new(RecordingStreamSink::default());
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
    sink.wait_for(Duration::from_secs(2), |events| !events.is_empty())
        .await;
    assert_eq!(lock_unpoisoned(&sink.events).len(), 1);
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

    let sink = Arc::new(RecordingRegistrySink::default());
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

#[tokio::test]
async fn standalone_terminal_orchestrator_manages_lifecycle_awaiting_input_and_shutdown() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "zach-agent-standalone-term-orch-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir).expect("创建临时测试目录失败");

    // 脱离完整 ChatRuntime，直接注入 ShellProbe 与 PtyManager 构造独立 TerminalOrchestrator；
    // 生产默认 3s 静默阈值已由 terminal-pty 单测覆盖，此处注入 250ms 避免每次真实时钟硬等 3s。
    let probe: Arc<dyn ShellProbe> = Arc::new(HostShellProbe);
    let pty = Arc::new(PtyManager::with_awaiting_input_threshold(
        Duration::from_millis(250),
    ));
    let orchestrator = TerminalOrchestrator::new(probe, Arc::clone(&pty));

    // 1. 连续两次订阅状态：第一代 watcher 被替换取消并释放 Arc。
    let old_sink = Arc::new(RecordingRegistrySink::default());
    let initial = orchestrator
        .watch_status(Arc::clone(&old_sink) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("首次 watch_status 应成功");
    assert!(initial.is_empty());

    let sink = Arc::new(RecordingRegistrySink::default());
    let initial_second = orchestrator
        .watch_status(Arc::clone(&sink) as Arc<dyn TerminalRegistrySink>)
        .await
        .expect("二次 watch_status 应成功");
    assert!(initial_second.is_empty());
    wait_arc_exclusive(&old_sink, Duration::from_secs(5), "第一代 watcher").await;

    // 2. 独立创建终端会话、attach 订阅输出流与调整尺寸。
    #[cfg(windows)]
    let pref = Some(TerminalShellPreferenceDto::WindowsPowerShell);
    #[cfg(not(windows))]
    let pref = None;

    let session = orchestrator
        .create_session(
            TerminalCreateInput {
                cwd: Some(tmp_dir.to_string_lossy().into_owned()),
                cols: Some(80),
                rows: Some(24),
            },
            pref,
        )
        .await
        .expect("独立 TerminalOrchestrator 创建终端会话应成功");
    let term_id = session.terminal_id.clone();

    sink.wait_for(Duration::from_secs(5), |events| {
        events.iter().any(|ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Created { session } if session.terminal_id == term_id
            )
        })
    })
    .await;
    assert!(
        old_sink.snapshot().is_empty(),
        "被替换的第一代 watcher 不得收到后续事件"
    );

    let stream_sink = Arc::new(RecordingStreamSink::default());
    let snapshot = orchestrator
        .attach(
            TerminalAttachInput {
                terminal_id: term_id.clone(),
            },
            Arc::clone(&stream_sink) as Arc<dyn TerminalStreamSink>,
        )
        .await
        .expect("独立 attach 应成功");
    assert_eq!(snapshot.terminal_id, term_id);

    orchestrator
        .resize(TerminalResizeInput {
            terminal_id: term_id.clone(),
            cols: 100,
            rows: 30,
        })
        .await
        .expect("独立 resize 应成功");
    assert_eq!(orchestrator.list_sessions().unwrap().len(), 1);

    // 3. 等待交互 shell 完成启动并可执行命令（避免 Windows ConPTY / PSReadLine 冷启动吞掉早期输入），
    //    再触发真 PTY 输出 OSC 633;C 进入 Running 并静默超过注入阈值，验证 awaiting_input=true 事件推送。
    let ready_cmd = if cfg!(windows) {
        "Write-Output ('READY_' + 'OK')\r"
    } else {
        "printf 'READY_%s\\n' OK\r"
    };
    if snapshot.replay_ansi.is_empty() {
        stream_sink
            .wait_for(Duration::from_secs(10), |events| !events.is_empty())
            .await;
    }
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    let mut next_probe_at = tokio::time::Instant::now();
    loop {
        let screen = pty
            .read_plain_text(&term_id, Some(40))
            .expect("读取终端纯文本屏应成功");
        if screen.contains("READY_OK") {
            break;
        }
        let now = tokio::time::Instant::now();
        assert!(
            now < ready_deadline,
            "等待交互 shell 提示符就绪超时，当前屏：{screen:?}"
        );
        if now >= next_probe_at {
            orchestrator
                .write_input(TerminalWriteInput {
                    terminal_id: term_id.clone(),
                    data: ready_cmd.to_owned(),
                })
                .await
                .expect("写入就绪探针命令应成功");
            next_probe_at = now + Duration::from_secs(2);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let idle_cmd = if cfg!(windows) {
        "[Console]::Write(([char]27) + ']633;C' + ([char]7)); Start-Sleep -Seconds 5\r"
    } else {
        "printf '\\033]633;C\\007'; sleep 5\r"
    };
    orchestrator
        .write_input(TerminalWriteInput {
            terminal_id: term_id.clone(),
            data: idle_cmd.to_owned(),
        })
        .await
        .expect("写入等待命令应成功");

    sink.wait_for(Duration::from_secs(15), |events| {
        events.iter().any(|ev| {
            matches!(
                ev,
                TerminalRegistryEventDto::Updated { session }
                    if session.terminal_id == term_id && session.awaiting_input
            )
        })
    })
    .await;

    // 4. shutdown 一次性回收会话并取消 attach 转发任务与状态 watcher。
    orchestrator.shutdown();
    wait_arc_exclusive(&stream_sink, Duration::from_secs(5), "attach 转发任务").await;
    wait_arc_exclusive(&sink, Duration::from_secs(5), "状态 watcher").await;
    assert!(orchestrator.list_sessions().unwrap().is_empty());
    assert!(pty.list_sessions().is_empty());

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
