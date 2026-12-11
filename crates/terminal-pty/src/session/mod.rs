//! 单终端 PTY 会话：生命周期管理、同锁 `seq` 原子快照、抗伪造命令执行与无死锁 ConPTY 关闭。

mod io;

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agent_core::{CancelToken, ignore_cleanup_err, lock_unpoisoned};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{Notify, broadcast, mpsc, oneshot};

use crate::env::{TerminalRole, build_pty_env};
use crate::filter::{SanitizerConfig, sanitize_echo_command};
use crate::integration::{TempInitDir, build_launch_plan, format_agent_dispatch_line};
use crate::osc633::{CommandState, CwdTrust, Osc633Tracker, generate_nonce};
use crate::process::{PtyProcessHandle, now_unix_ms};
use crate::screen::VirtualScreen;
use crate::shell::ResolvedShell;
use crate::types::{
    AgentCommandOutcome, CreateSessionOptions, DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS,
    MAX_INPUT_WRITE_BYTES, PtyError, TerminalRegistryEvent, TerminalSessionMeta, TerminalSnapshot,
    TerminalStreamEvent,
};

const MIN_PTY_COLS: u16 = 20;
const MAX_PTY_COLS: u16 = 500;
const MIN_PTY_ROWS: u16 = 5;
const MAX_PTY_ROWS: u16 = 200;
const AWAITING_INPUT_IDLE_THRESHOLD: Duration = Duration::from_secs(3);
const AGENT_PROMPT_READY_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct CommandCompletion {
    pub(super) exit_code: i32,
    pub(super) output: String,
    pub(super) cwd: PathBuf,
    pub(super) cwd_trust: CwdTrust,
    pub(super) process_exited: bool,
}

pub(super) struct ActiveCommandRun {
    pub(super) display_command: String,
    pub(super) cmd_screen: VirtualScreen,
    pub(super) delta_tx: Option<mpsc::UnboundedSender<String>>,
    pub(super) done_tx: Option<oneshot::Sender<CommandCompletion>>,
}

pub(super) struct SessionState {
    pub(super) session_id: Option<String>,
    pub(super) seq: u64,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) screen: VirtualScreen,
    pub(super) tracker: Osc633Tracker,
    pub(super) sanitizer_config: SanitizerConfig,
    pub(super) subscribers: Vec<mpsc::UnboundedSender<TerminalStreamEvent>>,
    pub(super) active_command: Option<ActiveCommandRun>,
    pub(super) prompt_ready: bool,
    pub(super) last_output_at: Instant,
    pub(super) closed: bool,
}

pub(crate) struct TerminalSession {
    pub(super) terminal_id: String,
    pub(super) role: TerminalRole,
    pub(super) shell: ResolvedShell,
    pub(super) state: Arc<Mutex<SessionState>>,
    pub(super) writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pub(super) master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    process: Mutex<Option<PtyProcessHandle>>,
    pub(super) closing: Arc<AtomicBool>,
    pub(super) ready_notify: Arc<Notify>,
    pub(super) registry_tx: broadcast::Sender<TerminalRegistryEvent>,
    pub(super) threads: Mutex<Vec<JoinHandle<()>>>,
    _temp_dir: Mutex<Option<TempInitDir>>,
}

impl fmt::Debug for TerminalSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalSession")
            .field("terminal_id", &self.terminal_id)
            .field("role", &self.role)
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

struct AgentCommandCancelGuard<'a> {
    session: &'a TerminalSession,
    armed: bool,
}

impl<'a> AgentCommandCancelGuard<'a> {
    fn new(session: &'a TerminalSession) -> Self {
        Self {
            session,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }

    fn cancel_now(&mut self) {
        if self.armed {
            self.armed = false;
            self.session.cancel_armed_command();
        }
    }
}

impl Drop for AgentCommandCancelGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.session.cancel_armed_command();
        }
    }
}

impl TerminalSession {
    pub(crate) fn spawn(
        terminal_id: String,
        opts: CreateSessionOptions,
        registry_tx: broadcast::Sender<TerminalRegistryEvent>,
    ) -> Result<Arc<Self>, PtyError> {
        let (cols, rows) = clamp_dimensions(opts.cols, opts.rows);
        let plan = build_launch_plan(opts.role, &opts.shell)
            .map_err(|err| PtyError::Io(format!("构造 shell 初始化脚本失败: {err}")))?;

        let raw_env: Vec<_> = opts
            .base_env
            .unwrap_or_else(|| std::env::vars_os().collect());
        let mut clean_env = build_pty_env(opts.role, &opts.shell, raw_env);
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

        let proc_handle = PtyProcessHandle::from_child(child.as_ref());
        let shell_pid = proc_handle.pid();
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| PtyError::Io(format!("克隆 PTY 读句柄失败: {err}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| PtyError::Io(format!("获取 PTY 写句柄失败: {err}")))?;

        let state = Arc::new(Mutex::new(SessionState {
            session_id: opts.session_id,
            seq: 0,
            cols,
            rows,
            screen: VirtualScreen::new(cols, rows),
            tracker: Osc633Tracker::new_with_prompt_nonce(
                opts.role,
                opts.cwd,
                plan.osc633_supported,
                plan.prompt_nonce,
            ),
            sanitizer_config: opts.sanitizer,
            subscribers: Vec::new(),
            active_command: None,
            prompt_ready: !plan.osc633_supported,
            last_output_at: Instant::now(),
            closed: false,
        }));

        let session = Arc::new(Self {
            terminal_id,
            role: opts.role,
            shell: opts.shell,
            state,
            writer: Arc::new(Mutex::new(Some(writer))),
            master: Arc::new(Mutex::new(Some(pair.master))),
            process: Mutex::new(Some(proc_handle)),
            closing: Arc::new(AtomicBool::new(false)),
            ready_notify: Arc::new(Notify::new()),
            registry_tx,
            threads: Mutex::new(Vec::new()),
            _temp_dir: Mutex::new(plan.temp_dir),
        });

        session.start_io_threads(reader, child, shell_pid, opts.sanitizer);
        Ok(session)
    }

    pub(super) fn meta_locked(&self, st: &SessionState) -> TerminalSessionMeta {
        let state = st.tracker.command_state().clone();
        let awaiting_input = matches!(state, CommandState::Running { .. })
            && st.last_output_at.elapsed() >= AWAITING_INPUT_IDLE_THRESHOLD;
        TerminalSessionMeta {
            terminal_id: self.terminal_id.clone(),
            session_id: st.session_id.clone(),
            role: self.role,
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

    #[must_use]
    pub(crate) fn role(&self) -> TerminalRole {
        self.role
    }

    #[must_use]
    pub(crate) fn matches_session(&self, target_session_id: &str) -> bool {
        lock_unpoisoned(&self.state).session_id.as_deref() == Some(target_session_id)
    }

    #[must_use]
    pub(crate) fn is_alive(&self) -> bool {
        let st = lock_unpoisoned(&self.state);
        !st.closed && !matches!(st.tracker.command_state(), CommandState::Exited { .. })
    }

    pub(crate) fn unbind_session(&self) -> Option<TerminalSessionMeta> {
        let mut st = lock_unpoisoned(&self.state);
        st.session_id.take().map(|_| self.meta_locked(&st))
    }

    /// 同锁内登记订阅者并截取 `seq` 原子快照，确保所有后续增量事件均严格满足 `event.seq > snapshot.seq`。
    /// 若会话已退出或关闭，不再滞留空闲订阅通道，仅返回终态快照。
    pub(crate) fn attach(
        &self,
    ) -> (
        TerminalSnapshot,
        mpsc::UnboundedReceiver<TerminalStreamEvent>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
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

    /// 原始字节写入 PTY master（人类交互输入，绝不落盘、不写日志，单次上限 16 KiB）。
    pub(crate) fn write_input(&self, data: &[u8]) -> Result<(), PtyError> {
        if data.len() > MAX_INPUT_WRITE_BYTES {
            return Err(PtyError::InvalidInput(format!(
                "单次终端输入超过上限 {MAX_INPUT_WRITE_BYTES} 字节"
            )));
        }
        self.write_raw_bytes(data)
    }

    pub(super) fn write_raw_bytes(&self, data: &[u8]) -> Result<(), PtyError> {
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
            if let Some(run) = st.active_command.as_mut() {
                run.cmd_screen.resize(c, r);
            }
            self.meta_locked(&st)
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
        let SessionState {
            screen, tracker, ..
        } = &mut *st;
        screen.read_sanitized_plain_text(max_lines, |s| tracker.scrub_nonces(s))
    }

    /// 在 `Agent` 托管终端上执行单条命令，基于单次 `nonce` 认证 OSC 633 完成边界，支持超时保活与安全取消。
    pub(crate) async fn run_agent_command(
        &self,
        command: &str,
        timeout: Duration,
        cancel: CancelToken,
        delta_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> Result<AgentCommandOutcome, PtyError> {
        self.validate_agent_command(command)?;
        if cancel.is_cancelled() || !self.wait_until_prompt_ready(&cancel).await? {
            let (output, cwd, cwd_trust) = self.snapshot_active_command();
            return Ok(AgentCommandOutcome::Cancelled {
                output,
                cwd,
                cwd_trust,
            });
        }

        let nonce =
            generate_nonce().map_err(|err| PtyError::Io(format!("生成命令 nonce 失败: {err}")))?;
        let command_id = format!("cmd_{}", &nonce[..12]);
        let (done_tx, done_rx) = oneshot::channel();
        let meta_after_start =
            self.arm_agent_command(command, command_id, nonce.clone(), delta_tx, done_tx)?;
        ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Updated {
            session: meta_after_start,
        }));

        let dispatch = format_agent_dispatch_line(self.shell.kind, command, &nonce);
        if let Err(err) = self.write_raw_bytes(dispatch.as_bytes()) {
            let mut st = lock_unpoisoned(&self.state);
            st.active_command = None;
            st.tracker.abort_dispatch();
            return Err(err);
        }

        // RAII 取消守卫：兼容 `AgentRuntime` `ToolDrive::abort()` 直接 Drop Future 的取消路径，
        // 确保即使 `select!` 未再被轮询，仍必发 `\x03`（或登记 `pending_cancel`）并释放 `delta_tx`。
        let mut cancel_guard = AgentCommandCancelGuard::new(self);

        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                cancel_guard.cancel_now();
                let (output, cwd, cwd_trust) = self.detach_and_snapshot_active_command();
                AgentCommandOutcome::Cancelled { output, cwd, cwd_trust }
            }
            () = tokio::time::sleep(timeout) => {
                cancel_guard.disarm();
                let (output, cwd, cwd_trust) = self.detach_and_snapshot_active_command();
                AgentCommandOutcome::TimedOut { output, cwd, cwd_trust }
            }
            res = done_rx => {
                cancel_guard.disarm();
                match res {
                    Ok(done) if done.process_exited => AgentCommandOutcome::Exited {
                        exit_code: done.exit_code,
                        output: done.output,
                    },
                    Ok(done) => AgentCommandOutcome::Completed {
                        exit_code: done.exit_code,
                        output: done.output,
                        cwd: done.cwd,
                        cwd_trust: done.cwd_trust,
                    },
                    Err(_) => {
                        let (output, _, _) = self.detach_and_snapshot_active_command();
                        AgentCommandOutcome::Exited { exit_code: -1, output }
                    }
                }
            }
        };
        Ok(outcome)
    }

    fn cancel_armed_command(&self) {
        // 若仍处于 dispatch_gate_active（shell 尚未写入 nonce 并进入 __zach_exec），禁止提前发 \x03 掐断命令行；
        // 改为登记 pending_cancel，待 633;C;<nonce> 到达瞬间立即补发 \x03 保证会话干净回到 Idle。
        let send_now = {
            let mut st = lock_unpoisoned(&self.state);
            if let Some(run) = st.active_command.as_mut() {
                run.delta_tx = None;
            }
            if st.tracker.dispatch_gate_active() {
                st.tracker.mark_cancel_pending();
                false
            } else {
                matches!(st.tracker.command_state(), CommandState::Running { .. })
            }
        };
        if send_now {
            ignore_cleanup_err(self.write_raw_bytes(b"\x03"));
        }
    }

    fn validate_agent_command(&self, command: &str) -> Result<(), PtyError> {
        if self.role != TerminalRole::Agent {
            return Err(PtyError::RoleMismatch(
                "严禁向用户交互终端派发 Agent 受控命令".to_owned(),
            ));
        }
        if command.trim().is_empty() || command.contains('\0') {
            return Err(PtyError::InvalidInput(
                "命令为空或包含非法空字符".to_owned(),
            ));
        }
        if command.encode_utf16().count() > 8_192 {
            return Err(PtyError::InvalidInput(
                "命令过长（超过 8192 个 UTF-16 码元），请拆分后执行".to_owned(),
            ));
        }
        Ok(())
    }

    fn arm_agent_command(
        &self,
        command: &str,
        command_id: String,
        nonce: String,
        delta_tx: Option<mpsc::UnboundedSender<String>>,
        done_tx: oneshot::Sender<CommandCompletion>,
    ) -> Result<TerminalSessionMeta, PtyError> {
        let mut st = lock_unpoisoned(&self.state);
        if let Err(msg) = st
            .tracker
            .begin_agent_command(command_id, nonce, now_unix_ms())
        {
            return match st.tracker.command_state() {
                CommandState::Running { .. } => Err(PtyError::Busy(msg)),
                CommandState::Exited { .. } => Err(PtyError::Exited(msg)),
                CommandState::Idle => Err(PtyError::InvalidInput(msg)),
            };
        }
        let (c, r) = (st.cols, st.rows);
        if self.shell.kind.supports_osc633_integration() {
            st.prompt_ready = false;
        }
        st.active_command = Some(ActiveCommandRun {
            display_command: sanitize_echo_command(command),
            cmd_screen: VirtualScreen::new(c, r),
            delta_tx,
            done_tx: Some(done_tx),
        });
        st.last_output_at = Instant::now();
        Ok(self.meta_locked(&st))
    }

    async fn wait_until_prompt_ready(&self, cancel: &CancelToken) -> Result<bool, PtyError> {
        let deadline = tokio::time::Instant::now() + AGENT_PROMPT_READY_TIMEOUT;
        loop {
            let notified = self.ready_notify.notified();
            tokio::pin!(notified);
            // 先显式注册 waiter 再加锁检查状态，消除 notify_waiters() 丢唤醒竞态。
            notified.as_mut().enable();
            {
                let st = lock_unpoisoned(&self.state);
                match st.tracker.command_state() {
                    CommandState::Running { .. } => {
                        return Err(PtyError::Busy(
                            "目标终端正在运行命令，严禁并发写入新命令".to_owned(),
                        ));
                    }
                    CommandState::Exited { exit_code } => {
                        return Err(PtyError::Exited(format!(
                            "目标终端已退出（exit_code={exit_code}）"
                        )));
                    }
                    CommandState::Idle => {}
                }
                if st.prompt_ready {
                    return Ok(true);
                }
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(false),
                () = tokio::time::sleep_until(deadline) => return Ok(true),
                () = notified.as_mut() => {}
            }
        }
    }

    fn detach_and_snapshot_active_command(&self) -> (String, PathBuf, CwdTrust) {
        let mut st = lock_unpoisoned(&self.state);
        if let Some(run) = st.active_command.as_mut() {
            run.delta_tx = None;
        }
        let cwd = st.tracker.cwd().to_path_buf();
        let trust = st.tracker.cwd_trust();
        let SessionState {
            active_command,
            tracker,
            ..
        } = &mut *st;
        let output = active_command
            .as_mut()
            .map(|run| {
                run.cmd_screen
                    .read_sanitized_plain_text(None, |s| tracker.scrub_nonces(s))
            })
            .unwrap_or_default();
        (output, cwd, trust)
    }

    fn snapshot_active_command(&self) -> (String, PathBuf, CwdTrust) {
        let mut st = lock_unpoisoned(&self.state);
        let cwd = st.tracker.cwd().to_path_buf();
        let trust = st.tracker.cwd_trust();
        let SessionState {
            active_command,
            tracker,
            ..
        } = &mut *st;
        let output = active_command
            .as_mut()
            .map(|run| {
                run.cmd_screen
                    .read_sanitized_plain_text(None, |s| tracker.scrub_nonces(s))
            })
            .unwrap_or_default();
        (output, cwd, trust)
    }

    pub(crate) fn interrupt(&self, force: bool) -> Result<(), PtyError> {
        if force {
            self.close();
            return Ok(());
        }
        self.write_input(b"\x03")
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
        self.ready_notify.notify_waiters();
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
