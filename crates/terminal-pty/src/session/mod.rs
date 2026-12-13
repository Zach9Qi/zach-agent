//! 单个全局人类交互 PTY 会话：生命周期管理、同锁 `seq` 原子快照与无死锁 ConPTY 关闭。

mod io;

use std::fmt;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agent_core::{ignore_cleanup_err, lock_unpoisoned};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{broadcast, mpsc};

use crate::env::{PtyEnvProfile, build_pty_env};
use crate::filter::SanitizerConfig;
use crate::integration::{TempInitDir, build_launch_plan};
use crate::osc633::{CommandState, Osc633Tracker};
use crate::process::PtyProcessHandle;
use crate::screen::VirtualScreen;
use crate::shell::ResolvedShell;
use crate::types::{
    CreateSessionOptions, DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS, MAX_INPUT_WRITE_BYTES, PtyError,
    TerminalRegistryEvent, TerminalSessionMeta, TerminalSnapshot, TerminalStreamEvent,
};

const MIN_PTY_COLS: u16 = 20;
const MAX_PTY_COLS: u16 = 500;
const MIN_PTY_ROWS: u16 = 5;
const MAX_PTY_ROWS: u16 = 200;
pub(crate) const AWAITING_INPUT_IDLE_THRESHOLD: Duration = Duration::from_secs(3);
/// 单个交互终端订阅者输出流有界缓冲容量（512 × 8 KiB ≈ 4 MiB），防止僵死消费者无界占内存。
pub(crate) const STREAM_SUBSCRIBER_CHANNEL_CAPACITY: usize = 512;

pub(super) struct SessionState {
    pub(super) seq: u64,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) screen: VirtualScreen,
    pub(super) tracker: Osc633Tracker,
    pub(super) sanitizer_config: SanitizerConfig,
    pub(super) subscribers: Vec<mpsc::Sender<TerminalStreamEvent>>,
    pub(super) last_output_at: Instant,
    pub(super) awaiting_input_notified: bool,
    pub(super) closed: bool,
}

pub(crate) struct TerminalSession {
    pub(super) terminal_id: String,
    pub(super) shell: ResolvedShell,
    pub(super) state: Arc<Mutex<SessionState>>,
    pub(super) writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pub(super) master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    process: Mutex<Option<PtyProcessHandle>>,
    pub(super) closing: Arc<AtomicBool>,
    pub(super) awaiting_input_threshold: Duration,
    pub(super) registry_tx: broadcast::Sender<TerminalRegistryEvent>,
    pub(super) threads: Mutex<Vec<JoinHandle<()>>>,
    _temp_dir: Mutex<Option<TempInitDir>>,
}

impl fmt::Debug for TerminalSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalSession")
            .field("terminal_id", &self.terminal_id)
            .field("shell", &self.shell)
            .finish()
    }
}

fn clamp_dimensions(cols: Option<u16>, rows: Option<u16>) -> (u16, u16) {
    (
        cols.unwrap_or(DEFAULT_PTY_COLS)
            .clamp(MIN_PTY_COLS, MAX_PTY_COLS),
        rows.unwrap_or(DEFAULT_PTY_ROWS)
            .clamp(MIN_PTY_ROWS, MAX_PTY_ROWS),
    )
}

impl TerminalSession {
    pub(crate) fn spawn(
        terminal_id: String,
        opts: CreateSessionOptions,
        registry_tx: broadcast::Sender<TerminalRegistryEvent>,
        awaiting_input_threshold: Duration,
    ) -> Result<Arc<Self>, PtyError> {
        let (cols, rows) = clamp_dimensions(opts.cols, opts.rows);
        let plan = build_launch_plan(&opts.shell)
            .map_err(|err| PtyError::Io(format!("构造 shell 初始化脚本失败: {err}")))?;

        let raw_env: Vec<_> = opts
            .base_env
            .unwrap_or_else(|| std::env::vars_os().collect());
        let mut clean_env = build_pty_env(PtyEnvProfile::Interactive, &opts.shell, raw_env);
        clean_env.extend(plan.extra_env);

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Io(format!("打开 PTY 失败: {err}")))?;

        let mut cmd = CommandBuilder::new(&opts.shell.path);
        cmd.args(&plan.args);
        cmd.cwd(&opts.cwd);
        // 严禁沿用 CommandBuilder 默认继承的宿主环境，避免敏感环境变量泄露进 PTY。
        cmd.env_clear();
        for (k, v) in clean_env {
            cmd.env(k, v);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| PtyError::Io(format!("启动 PTY 子进程失败: {err}")))?;
        drop(pair.slave);

        let proc_handle = PtyProcessHandle::from_child(child.as_ref(), &opts.shell.path);
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(err) => {
                crate::process::cleanup_failed_spawn(proc_handle, child, pair.master);
                return Err(PtyError::Io(format!("克隆 PTY 读句柄失败: {err}")));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(err) => {
                drop(reader);
                crate::process::cleanup_failed_spawn(proc_handle, child, pair.master);
                return Err(PtyError::Io(format!("获取 PTY 写句柄失败: {err}")));
            }
        };

        let state = Arc::new(Mutex::new(SessionState {
            seq: 0,
            cols,
            rows,
            screen: VirtualScreen::new(cols, rows),
            tracker: Osc633Tracker::new(opts.cwd, plan.osc633_supported),
            sanitizer_config: opts.sanitizer,
            subscribers: Vec::new(),
            last_output_at: Instant::now(),
            awaiting_input_notified: false,
            closed: false,
        }));

        let session = Arc::new(Self {
            terminal_id,
            shell: opts.shell,
            state,
            writer: Arc::new(Mutex::new(Some(writer))),
            master: Arc::new(Mutex::new(Some(pair.master))),
            process: Mutex::new(Some(proc_handle)),
            closing: Arc::new(AtomicBool::new(false)),
            awaiting_input_threshold,
            registry_tx,
            threads: Mutex::new(Vec::new()),
            _temp_dir: Mutex::new(plan.temp_dir),
        });

        session.start_io_threads(reader, child, opts.sanitizer);
        Ok(session)
    }

    pub(super) fn meta_locked(&self, st: &SessionState) -> TerminalSessionMeta {
        let state = st.tracker.command_state().clone();
        let awaiting_input = matches!(state, CommandState::Running { .. })
            && (st.awaiting_input_notified
                || st.last_output_at.elapsed() >= self.awaiting_input_threshold);
        TerminalSessionMeta {
            terminal_id: self.terminal_id.clone(),
            shell_kind: self.shell.kind,
            cwd: st.tracker.cwd().to_path_buf(),
            cwd_trust: st.tracker.cwd_trust(),
            cols: st.cols,
            rows: st.rows,
            command_state: state,
            alternate_screen: st.tracker.alternate_screen(),
            awaiting_input,
        }
    }

    #[must_use]
    pub(crate) fn meta(&self) -> TerminalSessionMeta {
        let st = lock_unpoisoned(&self.state);
        self.meta_locked(&st)
    }

    /// 同锁内登记订阅者并截取 `seq` 原子快照，确保所有后续增量事件均严格满足 `event.seq > snapshot.seq`。
    /// 若会话已退出或关闭，不再滞留空闲订阅通道，仅返回终态快照。
    pub(crate) fn attach(&self) -> (TerminalSnapshot, mpsc::Receiver<TerminalStreamEvent>) {
        let (tx, rx) = mpsc::channel(STREAM_SUBSCRIBER_CHANNEL_CAPACITY);
        let snapshot = {
            let mut st = lock_unpoisoned(&self.state);
            if !st.closed && !matches!(st.tracker.command_state(), CommandState::Exited { .. }) {
                st.subscribers.push(tx);
            }
            TerminalSnapshot {
                terminal_id: self.terminal_id.clone(),
                seq: st.seq,
                cols: st.cols,
                rows: st.rows,
                replay_ansi: st.screen.replay_ansi(st.sanitizer_config),
            }
        };
        (snapshot, rx)
    }

    #[cfg(test)]
    pub(crate) fn subscriber_count(&self) -> usize {
        lock_unpoisoned(&self.state).subscribers.len()
    }

    #[cfg(test)]
    pub(crate) fn new_in_memory_for_test(
        terminal_id: String,
        shell: ResolvedShell,
        cwd: std::path::PathBuf,
        registry_tx: broadcast::Sender<TerminalRegistryEvent>,
    ) -> Arc<Self> {
        Self::new_in_memory_with_threshold_for_test(
            terminal_id,
            shell,
            cwd,
            registry_tx,
            AWAITING_INPUT_IDLE_THRESHOLD,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_in_memory_with_threshold_for_test(
        terminal_id: String,
        shell: ResolvedShell,
        cwd: std::path::PathBuf,
        registry_tx: broadcast::Sender<TerminalRegistryEvent>,
        awaiting_input_threshold: Duration,
    ) -> Arc<Self> {
        let state = Arc::new(Mutex::new(SessionState {
            seq: 0,
            cols: DEFAULT_PTY_COLS,
            rows: DEFAULT_PTY_ROWS,
            screen: VirtualScreen::new(DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS),
            tracker: Osc633Tracker::new(cwd, true),
            sanitizer_config: SanitizerConfig::default(),
            subscribers: Vec::new(),
            last_output_at: Instant::now(),
            awaiting_input_notified: false,
            closed: false,
        }));
        Arc::new(Self {
            terminal_id,
            shell,
            state,
            writer: Arc::new(Mutex::new(None)),
            master: Arc::new(Mutex::new(None)),
            process: Mutex::new(None),
            closing: Arc::new(AtomicBool::new(false)),
            awaiting_input_threshold,
            registry_tx,
            threads: Mutex::new(Vec::new()),
            _temp_dir: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn simulate_running_awaiting_input_for_test(&self) {
        use crate::osc633::Osc633Event;
        let mut st = lock_unpoisoned(&self.state);
        let _transition = st.tracker.apply_event(&Osc633Event::CommandStart);
        st.last_output_at = Instant::now()
            .checked_sub(self.awaiting_input_threshold + Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        st.awaiting_input_notified = true;
    }

    #[cfg(test)]
    pub(crate) fn feed_raw_for_test(&self, raw: &[u8]) {
        let mut sanitizer = crate::filter::OutputSanitizer::new(SanitizerConfig::default());
        self.process_raw_batch(&mut sanitizer, raw);
    }

    /// 原始字节写入 PTY master（人类交互输入，绝不落盘、不写日志，单次上限 16 KiB）。
    pub(crate) fn write_input(&self, data: &[u8]) -> Result<(), PtyError> {
        if data.len() > MAX_INPUT_WRITE_BYTES {
            return Err(PtyError::InvalidInput(format!(
                "单次终端输入超过上限 {MAX_INPUT_WRITE_BYTES} 字节"
            )));
        }
        let mut writer_guard = lock_unpoisoned(&self.writer);
        let Some(writer) = writer_guard.as_mut() else {
            return Err(PtyError::Exited("终端输入通道已关闭".to_owned()));
        };
        writer
            .write_all(data)
            .and_then(|()| writer.flush())
            .map_err(|err| PtyError::Io(format!("写入 PTY 失败: {err}")))
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        let (c, r) = clamp_dimensions(Some(cols), Some(rows));
        {
            let master_guard = lock_unpoisoned(&self.master);
            let Some(master) = master_guard.as_deref() else {
                return Err(PtyError::Exited("终端已关闭".to_owned()));
            };
            master
                .resize(PtySize {
                    rows: r,
                    cols: c,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|err| PtyError::Io(format!("调整 PTY 尺寸失败: {err}")))?;
        }
        let meta = {
            let mut st = lock_unpoisoned(&self.state);
            st.cols = c;
            st.rows = r;
            st.screen.resize(c, r);
            let meta = self.meta_locked(&st);
            if meta.awaiting_input {
                st.awaiting_input_notified = true;
            }
            meta
        };
        ignore_cleanup_err(
            self.registry_tx
                .send(TerminalRegistryEvent::Updated { session: meta }),
        );
        Ok(())
    }

    #[must_use]
    pub(crate) fn read_plain_text(&self, max_lines: Option<usize>) -> String {
        let mut st = lock_unpoisoned(&self.state);
        st.screen.read_sanitized_plain_text(max_lines)
    }

    /// 显式关闭终端：严格按“标记排空 -> 杀进程树 -> 关写端 -> 关 Master/ConPTY -> 回收线程与临时目录”顺序执行。
    pub(crate) fn close(&self) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        lock_unpoisoned(&self.state).closed = true;

        if let Some(mut proc_handle) = lock_unpoisoned(&self.process).take() {
            proc_handle.terminate_tree();
        }
        let writer = lock_unpoisoned(&self.writer).take();
        drop(writer);
        let master = lock_unpoisoned(&self.master).take();
        drop(master);

        for handle in std::mem::take(&mut *lock_unpoisoned(&self.threads)) {
            ignore_cleanup_err(handle.join());
        }
        lock_unpoisoned(&self.state).subscribers.clear();
        drop(lock_unpoisoned(&self._temp_dir).take());
        ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Closed {
            terminal_id: self.terminal_id.clone(),
        }));
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}
