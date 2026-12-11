//! PTY 后台读线程、16ms/8KiB 合批泵、白名单动作分发与进程退出收口。

use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc as std_mpsc};
use std::thread;
use std::time::Instant;

use agent_core::{ignore_cleanup_err, lock_unpoisoned};

use super::{CommandCompletion, SessionState, TerminalSession};
use crate::filter::{
    MAX_DSR_REPLIES_PER_CHUNK, OutputSanitizer, SanitizedAction, SanitizerConfig,
    format_dsr_cursor_reply,
};
use crate::osc633::{CommandState, Osc633Event, Osc633Transition};
use crate::process::is_foreground_idle;
use crate::types::{
    BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL, TerminalRegistryEvent, TerminalSessionMeta,
    TerminalStreamEvent,
};

impl TerminalSession {
    pub(super) fn start_io_threads(
        self: &Arc<Self>,
        mut reader: Box<dyn Read + Send>,
        mut child: Box<dyn portable_pty::Child + Send + Sync>,
        shell_pid: Option<u32>,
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
            let mut sanitizer = OutputSanitizer::new(sanitizer_config);
            let mut batch = Vec::with_capacity(BATCH_FLUSH_BYTES);

            while let Ok(first) = raw_rx.recv() {
                if sess.closing.load(Ordering::Relaxed) {
                    continue;
                }
                batch.extend_from_slice(&first);
                let deadline = Instant::now() + BATCH_FLUSH_INTERVAL;
                while batch.len() < BATCH_FLUSH_BYTES && !sess.closing.load(Ordering::Relaxed) {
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
                if !batch.is_empty() && !sess.closing.load(Ordering::Relaxed) {
                    sess.process_raw_batch(&mut sanitizer, &batch, shell_pid);
                }
                batch.clear();
            }

            let exit_code = exit_rx.recv().unwrap_or(-1);
            sess.handle_process_exit(exit_code);
        });

        let mut threads = lock_unpoisoned(&self.threads);
        threads.push(waiter_handle);
        threads.push(reader_handle);
        threads.push(pump_handle);
    }

    fn process_raw_batch(
        &self,
        sanitizer: &mut OutputSanitizer,
        raw: &[u8],
        shell_pid: Option<u32>,
    ) {
        let actions = sanitizer.feed(raw);
        if actions.is_empty() {
            return;
        }

        let fg_idle = {
            let master_guard = lock_unpoisoned(&self.master);
            master_guard
                .as_deref()
                .is_none_or(|m| is_foreground_idle(m, shell_pid))
        };

        let mut dsr_replies: Vec<Vec<u8>> = Vec::new();
        let mut deferred_ctrl_c = false;
        let mut notify_ready = false;
        let mut registry_update: Option<TerminalSessionMeta> = None;

        {
            let mut st = lock_unpoisoned(&self.state);
            let mut emit_display = Vec::new();

            for action in actions {
                match action {
                    SanitizedAction::Display(bytes) => {
                        Self::apply_display_bytes(&mut st, &bytes, &mut emit_display);
                    }
                    SanitizedAction::DsrCursorQuery => {
                        if dsr_replies.len() < MAX_DSR_REPLIES_PER_CHUNK {
                            let (r, c) = st.screen.cursor_position_1based();
                            dsr_replies.push(format_dsr_cursor_reply(r, c));
                        }
                    }
                    SanitizedAction::Osc633(ev) => {
                        let (updated, need_ctrl_c) =
                            self.apply_osc633_action(&mut st, &ev, fg_idle, &mut emit_display);
                        if matches!(ev, Osc633Event::PromptEnd)
                            && matches!(st.tracker.command_state(), CommandState::Idle)
                            && !st.prompt_ready
                        {
                            st.prompt_ready = true;
                            notify_ready = true;
                        }
                        if updated {
                            registry_update = Some(self.meta_locked(&st));
                        }
                        if need_ctrl_c {
                            deferred_ctrl_c = true;
                        }
                    }
                }
            }

            if !emit_display.is_empty() {
                st.seq = st.seq.saturating_add(1);
                let seq = st.seq;
                let data = String::from_utf8_lossy(&emit_display).into_owned();
                st.subscribers.retain(|tx| {
                    tx.send(TerminalStreamEvent::Data {
                        seq,
                        data: data.clone(),
                    })
                    .is_ok()
                });
            }
        }

        self.write_dsr_replies(&dsr_replies);
        if deferred_ctrl_c {
            ignore_cleanup_err(self.write_raw_bytes(b"\x03"));
        }
        if notify_ready {
            self.ready_notify.notify_waiters();
        }
        if let Some(meta) = registry_update {
            ignore_cleanup_err(
                self.registry_tx
                    .send(TerminalRegistryEvent::Updated { session: meta }),
            );
        }
    }

    fn apply_display_bytes(st: &mut SessionState, bytes: &[u8], emit_display: &mut Vec<u8>) {
        if st.tracker.dispatch_gate_active() {
            return;
        }
        let SessionState {
            screen,
            tracker,
            active_command,
            last_output_at,
            ..
        } = st;
        screen.process(bytes);
        let alt = screen.alternate_screen();
        tracker.set_alternate_screen(alt);
        emit_display.extend_from_slice(bytes);
        if let Some(run) = active_command.as_mut() {
            run.cmd_screen.process(bytes);
            if let Some(tx) = &run.delta_tx {
                let raw = String::from_utf8_lossy(bytes);
                let scrubbed = tracker.scrub_nonces(&raw);
                if !scrubbed.is_empty() {
                    ignore_cleanup_err(tx.send(scrubbed));
                }
            }
        }
        *last_output_at = Instant::now();
    }

    fn apply_osc633_action(
        &self,
        st: &mut SessionState,
        ev: &Osc633Event,
        fg_idle: bool,
        emit_display: &mut Vec<u8>,
    ) -> (bool, bool) {
        match st.tracker.apply_event(ev, fg_idle) {
            Osc633Transition::AgentDispatchConfirmed { .. } => {
                if let Some(run) = st.active_command.as_ref() {
                    let echo = format!("{}\r\n", run.display_command);
                    let b = echo.as_bytes();
                    st.screen.process(b);
                    emit_display.extend_from_slice(b);
                }
                let need_ctrl_c = st.tracker.take_pending_cancel();
                (false, need_ctrl_c)
            }
            Osc633Transition::AgentCommandFinished { exit_code, .. } => {
                if let Some(mut run) = st.active_command.take() {
                    let output = run
                        .cmd_screen
                        .read_sanitized_plain_text(None, |s| st.tracker.scrub_nonces(s));
                    if let Some(tx) = run.done_tx.take() {
                        ignore_cleanup_err(tx.send(CommandCompletion {
                            exit_code,
                            output,
                            cwd: st.tracker.cwd().to_path_buf(),
                            cwd_trust: st.tracker.cwd_trust(),
                            process_exited: false,
                        }));
                    }
                }
                (true, false)
            }
            Osc633Transition::CwdChanged { .. } | Osc633Transition::StateChanged => (true, false),
            Osc633Transition::None => (false, false),
        }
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
                st.seq = st.seq.saturating_add(1);
                let seq = st.seq;
                // 终态 Exited 送达后排空订阅者，使上层转发任务及时退出零泄漏。
                for tx in st.subscribers.drain(..) {
                    ignore_cleanup_err(tx.send(TerminalStreamEvent::Exited { seq, exit_code }));
                }
                if let Some(mut run) = st.active_command.take() {
                    let output = run
                        .cmd_screen
                        .read_sanitized_plain_text(None, |s| st.tracker.scrub_nonces(s));
                    if let Some(tx) = run.done_tx.take() {
                        ignore_cleanup_err(tx.send(CommandCompletion {
                            exit_code,
                            output,
                            cwd: st.tracker.cwd().to_path_buf(),
                            cwd_trust: st.tracker.cwd_trust(),
                            process_exited: true,
                        }));
                    }
                }
                !st.closed
            }
        };
        self.ready_notify.notify_waiters();
        if should_emit {
            ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Exited {
                terminal_id: self.terminal_id.clone(),
                exit_code,
            }));
        }
    }
}
