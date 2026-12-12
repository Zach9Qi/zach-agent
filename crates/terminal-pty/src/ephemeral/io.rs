//! 一次性 PTY 后台读/等/泵线程、输出清洗批处理、UTF-8 边界拼接与 DSR 代答。

use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc as std_mpsc};
use std::thread;
use std::time::Instant;

use agent_core::{ignore_cleanup_err, lock_unpoisoned};
use tokio::sync::{mpsc, oneshot};

use crate::filter::{
    MAX_DSR_REPLIES_PER_CHUNK, OutputSanitizer, SanitizedAction, SanitizerConfig,
    format_dsr_cursor_reply,
};
use crate::types::{BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL};

use super::guard::EphemeralRuntime;

pub(super) fn start_ephemeral_io_threads(
    rt: &Arc<EphemeralRuntime>,
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    sanitizer_config: SanitizerConfig,
    delta_tx: Option<mpsc::Sender<String>>,
    done_tx: oneshot::Sender<i32>,
) {
    let (raw_tx, raw_rx) = std_mpsc::sync_channel::<Vec<u8>>(64);
    let rt_reader = Arc::clone(rt);
    let reader_handle = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if rt_reader.closing.load(Ordering::Relaxed) {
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
    let rt_waiter = Arc::clone(rt);
    let waiter_handle = thread::spawn(move || {
        let exit_code = child
            .wait()
            .ok()
            .and_then(|st| i32::try_from(st.exit_code()).ok())
            .unwrap_or(-1);
        ignore_cleanup_err(exit_tx.send(exit_code));
        // 子进程主进程退出后先清扫可能逃逸的后台孙进程，再关闭 writer/master 触发 ConPTY 排空与 reader EOF，
        // 防止 `sleep 30 &` 等后台子进程继续持有 ConPTY 管道导致命令卡住不返回。
        if let Some(mut proc_handle) = lock_unpoisoned(&rt_waiter.process).take() {
            proc_handle.terminate_after_child_exit();
        }
        rt_waiter.close_handles();
    });

    let rt_pump = Arc::clone(rt);
    let pump_handle = thread::spawn(move || {
        let mut sanitizer = OutputSanitizer::new(sanitizer_config);
        let mut batch = Vec::with_capacity(BATCH_FLUSH_BYTES);
        let mut utf8_tail: Vec<u8> = Vec::with_capacity(4);
        let mut delta_tx = delta_tx;

        while let Ok(first) = raw_rx.recv() {
            if rt_pump.closing.load(Ordering::Relaxed) {
                continue;
            }
            batch.extend_from_slice(&first);
            let deadline = Instant::now() + BATCH_FLUSH_INTERVAL;
            while batch.len() < BATCH_FLUSH_BYTES && !rt_pump.closing.load(Ordering::Relaxed) {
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
            if !batch.is_empty() && !rt_pump.closing.load(Ordering::Relaxed) {
                process_ephemeral_batch(
                    &rt_pump,
                    &mut sanitizer,
                    &batch,
                    &mut utf8_tail,
                    &mut delta_tx,
                );
            }
            batch.clear();
        }
        if !utf8_tail.is_empty()
            && !rt_pump.closing.load(Ordering::Relaxed)
            && let Some(tx) = delta_tx.as_ref()
        {
            let tail_text = String::from_utf8_lossy(&utf8_tail);
            let safe = security_redact::sanitize_sgr_only(&tail_text);
            if !safe.is_empty() {
                ignore_cleanup_err(tx.try_send(safe));
            }
        }

        let exit_code = exit_rx.recv().unwrap_or(-1);
        drop(delta_tx);
        ignore_cleanup_err(done_tx.send(exit_code));
    });

    let mut threads = lock_unpoisoned(&rt.threads);
    threads.push(waiter_handle);
    threads.push(reader_handle);
    threads.push(pump_handle);
}

fn trim_incomplete_utf8_tail(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = bytes.len();
    let check_start = len.saturating_sub(3);
    for start in check_start..len {
        let b = bytes[start];
        if (b & 0b1100_0000) == 0b1000_0000 {
            continue;
        }
        let expected_len = if b < 0x80 {
            1
        } else if (b & 0b1110_0000) == 0b1100_0000 {
            2
        } else if (b & 0b1111_0000) == 0b1110_0000 {
            3
        } else if (b & 0b1111_1000) == 0b1111_0000 {
            4
        } else {
            continue;
        };
        let actual_len = len - start;
        if actual_len < expected_len
            && bytes[start + 1..]
                .iter()
                .all(|&c| (c & 0b1100_0000) == 0b1000_0000)
        {
            return (&bytes[..start], &bytes[start..]);
        }
    }
    (bytes, &[])
}

fn process_ephemeral_batch(
    rt: &EphemeralRuntime,
    sanitizer: &mut OutputSanitizer,
    raw: &[u8],
    utf8_tail: &mut Vec<u8>,
    delta_tx: &mut Option<mpsc::Sender<String>>,
) {
    let actions = sanitizer.feed(raw);
    if actions.is_empty() {
        return;
    }
    let mut dsr_replies: Vec<Vec<u8>> = Vec::new();
    let collect_delta = delta_tx.is_some();
    let mut display_bytes = Vec::new();

    {
        let mut screen = lock_unpoisoned(&rt.screen);
        for action in actions {
            match action {
                SanitizedAction::Display(bytes) => {
                    screen.process(&bytes);
                    if collect_delta {
                        display_bytes.extend_from_slice(&bytes);
                    }
                }
                SanitizedAction::DsrCursorQuery => {
                    if dsr_replies.len() < MAX_DSR_REPLIES_PER_CHUNK {
                        let (r, c) = screen.cursor_position_1based();
                        dsr_replies.push(format_dsr_cursor_reply(r, c));
                    }
                }
                SanitizedAction::Osc633(_) => {}
            }
        }
    }

    rt.write_dsr_replies(&dsr_replies);
    if !display_bytes.is_empty()
        && let Some(tx) = delta_tx.as_ref()
    {
        let combined;
        let slice = if utf8_tail.is_empty() {
            display_bytes.as_slice()
        } else {
            let mut merged = std::mem::take(utf8_tail);
            merged.extend_from_slice(&display_bytes);
            combined = merged;
            combined.as_slice()
        };
        let (head, tail) = trim_incomplete_utf8_tail(slice);
        if !tail.is_empty() {
            utf8_tail.extend_from_slice(tail);
        }
        if !head.is_empty() {
            let raw_text = String::from_utf8_lossy(head);
            let safe_sgr = security_redact::sanitize_sgr_only(&raw_text);
            if !safe_sgr.is_empty()
                && matches!(
                    tx.try_send(safe_sgr),
                    Err(mpsc::error::TrySendError::Closed(_))
                )
            {
                // 消费端已达流式上限或提前关闭，停止后续流式脱敏与缓冲分配。
                *delta_tx = None;
                utf8_tail.clear();
            }
        }
    }
}
