//! 人类交互 PTY 后台读线程、16ms/8KiB 合批泵、白名单动作分发与进程退出收口。

use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use agent_core::{ignore_cleanup_err, lock_unpoisoned};

use super::{SessionState, TerminalSession};
use crate::filter::{
    MAX_DSR_REPLIES_PER_CHUNK, OutputSanitizer, SanitizedAction, SanitizerConfig,
    format_dsr_cursor_reply,
};
use crate::osc633::{CommandState, Osc633Transition};
use crate::types::{
    BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL, TerminalRegistryEvent, TerminalSessionMeta,
    TerminalStreamEvent,
};

impl TerminalSession {
    pub(super) fn start_io_threads(
        self: &Arc<Self>,
        mut reader: Box<dyn Read + Send>,
        mut child: Box<dyn portable_pty::Child + Send + Sync>,
        sanitizer_config: SanitizerConfig,
    ) {
        let (raw_tx, raw_rx) = std_mpsc::sync_channel::<Vec<u8>>(64);
        let closing_reader = Arc::clone(&self.closing);
        let reader_handle = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if closing_reader.load(Ordering::Relaxed) {
                            continue;
                        }
                        if raw_tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let (exit_tx, exit_rx) = std_mpsc::sync_channel::<i32>(1);
        let waiter_sess = Arc::clone(self);
        let waiter_handle = thread::spawn(move || {
            let exit_code = child
                .wait()
                .ok()
                .and_then(|st| i32::try_from(st.exit_code()).ok())
                .unwrap_or(-1);
            ignore_cleanup_err(exit_tx.send(exit_code));
            // Windows ConPTY 在子进程自然退出后仍由 conhost 保持输出管道打开，须在 reader 持续排空期间
            // 释放 writer/master（ClosePseudoConsole）触发残余输出刷出并让 reader 收到 EOF；先释锁再 drop 防互阻。
            let writer = lock_unpoisoned(&waiter_sess.writer).take();
            drop(writer);
            let master = lock_unpoisoned(&waiter_sess.master).take();
            drop(master);
        });

        let sess = Arc::clone(self);
        let pump_handle = thread::spawn(move || {
            sess.run_pump_loop(raw_rx, exit_rx, sanitizer_config);
        });

        let mut threads = lock_unpoisoned(&self.threads);
        threads.push(waiter_handle);
        threads.push(reader_handle);
        threads.push(pump_handle);
    }

    pub(crate) fn run_pump_loop(
        &self,
        raw_rx: std_mpsc::Receiver<Vec<u8>>,
        exit_rx: std_mpsc::Receiver<i32>,
        sanitizer_config: SanitizerConfig,
    ) {
        let mut sanitizer = OutputSanitizer::new(sanitizer_config);
        let mut batch = Vec::with_capacity(BATCH_FLUSH_BYTES);

        while let Some(first) = self.recv_next_chunk_or_notify_awaiting(&raw_rx) {
            if self.closing.load(Ordering::Relaxed) {
                continue;
            }
            batch.extend_from_slice(&first);
            let deadline = Instant::now() + BATCH_FLUSH_INTERVAL;
            while batch.len() < BATCH_FLUSH_BYTES && !self.closing.load(Ordering::Relaxed) {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match raw_rx.recv_timeout(rem) {
                    Ok(chunk) => batch.extend_from_slice(&chunk),
                    Err(
                        std_mpsc::RecvTimeoutError::Timeout
                        | std_mpsc::RecvTimeoutError::Disconnected,
                    ) => break,
                }
            }
            if !batch.is_empty() && !self.closing.load(Ordering::Relaxed) {
                self.process_raw_batch(&mut sanitizer, &batch);
            }
            batch.clear();
        }

        let exit_code = exit_rx.recv().unwrap_or(-1);
        self.handle_process_exit(exit_code);
    }

    fn recv_next_chunk_or_notify_awaiting(
        &self,
        raw_rx: &std_mpsc::Receiver<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        loop {
            if self.closing.load(Ordering::Acquire) {
                return raw_rx.recv().ok();
            }
            let Some(wait) = self.awaiting_input_wait_duration() else {
                return raw_rx.recv().ok();
            };
            if wait.is_zero() {
                self.emit_awaiting_input_if_due();
                continue;
            }
            match raw_rx.recv_timeout(wait) {
                Ok(chunk) => return Some(chunk),
                Err(std_mpsc::RecvTimeoutError::Timeout) => {
                    self.emit_awaiting_input_if_due();
                }
                Err(std_mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn awaiting_input_wait_duration(&self) -> Option<Duration> {
        let st = lock_unpoisoned(&self.state);
        if st.closed
            || st.awaiting_input_notified
            || !matches!(st.tracker.command_state(), CommandState::Running { .. })
        {
            return None;
        }
        Some(
            self.awaiting_input_threshold
                .saturating_sub(st.last_output_at.elapsed()),
        )
    }

    fn emit_awaiting_input_if_due(&self) {
        let meta = {
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            let mut st = lock_unpoisoned(&self.state);
            if st.closed
                || st.awaiting_input_notified
                || !matches!(st.tracker.command_state(), CommandState::Running { .. })
            {
                return;
            }
            if st.last_output_at.elapsed() < self.awaiting_input_threshold {
                return;
            }
            st.awaiting_input_notified = true;
            self.meta_locked(&st)
        };
        ignore_cleanup_err(
            self.registry_tx
                .send(TerminalRegistryEvent::Updated { session: meta }),
        );
    }

    pub(super) fn process_raw_batch(&self, sanitizer: &mut OutputSanitizer, raw: &[u8]) {
        let actions = sanitizer.feed(raw);
        if actions.is_empty() {
            return;
        }

        let mut dsr_replies: Vec<Vec<u8>> = Vec::new();
        let mut registry_update: Option<TerminalSessionMeta> = None;

        {
            let mut st = lock_unpoisoned(&self.state);
            let mut emit_display = Vec::new();
            let mut cleared_awaiting_input = false;

            for action in actions {
                match action {
                    SanitizedAction::Display(bytes) => {
                        if Self::apply_display_bytes(
                            &mut st,
                            &bytes,
                            &mut emit_display,
                            self.awaiting_input_threshold,
                        ) {
                            cleared_awaiting_input = true;
                        }
                    }
                    SanitizedAction::DsrCursorQuery => {
                        if dsr_replies.len() < MAX_DSR_REPLIES_PER_CHUNK {
                            let (r, c) = st.screen.cursor_position_1based();
                            dsr_replies.push(format_dsr_cursor_reply(r, c));
                        }
                    }
                    SanitizedAction::Osc633(ev) => {
                        let transition = st.tracker.apply_event(&ev);
                        if matches!(transition, Osc633Transition::StateChanged) {
                            if matches!(st.tracker.command_state(), CommandState::Running { .. }) {
                                // 命令刚进入运行态时刷新最近输出时间戳，避免沿用空闲期旧时间瞬间误判 awaiting_input。
                                st.last_output_at = Instant::now();
                            }
                            st.awaiting_input_notified = false;
                        }
                        if matches!(
                            transition,
                            Osc633Transition::CwdChanged { .. } | Osc633Transition::StateChanged
                        ) {
                            let meta = self.meta_locked(&st);
                            if meta.awaiting_input {
                                st.awaiting_input_notified = true;
                            }
                            registry_update = Some(meta);
                        }
                    }
                }
            }

            if cleared_awaiting_input {
                // 新输出到来后立刻事件驱动将 awaiting_input 翻回 false，避免上层依赖 1s 周期轮询感知恢复。
                registry_update = Some(self.meta_locked(&st));
            }

            if !emit_display.is_empty() {
                st.seq = st.seq.saturating_add(1);
                let seq = st.seq;
                let data = String::from_utf8_lossy(&emit_display).into_owned();
                // 使用有界 try_send：已断开或严重积压满缓冲的僵死订阅者会被及时剔除，防止无界堆积内存。
                st.subscribers.retain(|tx| {
                    tx.try_send(TerminalStreamEvent::Data {
                        seq,
                        data: data.clone(),
                    })
                    .is_ok()
                });
            }
        }

        self.write_dsr_replies(&dsr_replies);
        if let Some(meta) = registry_update {
            ignore_cleanup_err(
                self.registry_tx
                    .send(TerminalRegistryEvent::Updated { session: meta }),
            );
        }
    }

    fn apply_display_bytes(
        st: &mut SessionState,
        bytes: &[u8],
        emit_display: &mut Vec<u8>,
        threshold: Duration,
    ) -> bool {
        let was_awaiting_input = st.awaiting_input_notified
            || (matches!(st.tracker.command_state(), CommandState::Running { .. })
                && st.last_output_at.elapsed() >= threshold);
        st.screen.process(bytes);
        let alt = st.screen.alternate_screen();
        st.tracker.set_alternate_screen(alt);
        emit_display.extend_from_slice(bytes);
        st.last_output_at = Instant::now();
        st.awaiting_input_notified = false;
        was_awaiting_input
    }

    fn write_dsr_replies(&self, replies: &[Vec<u8>]) {
        if replies.is_empty() {
            return;
        }
        let mut writer_guard = lock_unpoisoned(&self.writer);
        if let Some(writer) = writer_guard.as_mut() {
            for reply in replies {
                ignore_cleanup_err(writer.write_all(reply));
            }
            ignore_cleanup_err(writer.flush());
        }
    }

    fn handle_process_exit(&self, exit_code: i32) {
        let should_emit = {
            let mut st = lock_unpoisoned(&self.state);
            if matches!(st.tracker.command_state(), CommandState::Exited { .. }) {
                false
            } else {
                st.tracker.mark_exited(exit_code);
                st.awaiting_input_notified = false;
                st.seq = st.seq.saturating_add(1);
                let seq = st.seq;
                // 终态 Exited 送达后排空订阅者，使上层转发任务及时退出零泄漏。
                for tx in st.subscribers.drain(..) {
                    ignore_cleanup_err(tx.try_send(TerminalStreamEvent::Exited { seq, exit_code }));
                }
                !st.closed
            }
        };
        if should_emit {
            ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Exited {
                terminal_id: self.terminal_id.clone(),
                exit_code,
            }));
        }
    }
}
