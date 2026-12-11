//! 有界并发流采集、执行期增量推送与 64 KiB UTF-8 安全合并截断。

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::{
    ToolOutputChannel, ToolOutputDelta, ToolProgress, ignore_cleanup_err, lock_unpoisoned,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::clixml::ClixmlFilter;

/// 单流（`stdout` 或 `stderr`）内存捕获上限（128 KiB），同时是单流累计增量推送上限（ADR-0015 第 4 节）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;
/// 合并格式化后的最终输出上限（64 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// `terminal_exec` 后台或超时保活运行态文本头前缀（ADR-0026 第 4 节）。
pub const TERMINAL_RUNNING_HEADER_PREFIX: &str = "running: terminal_id=";
/// 子进程退出或被终止后等待管道排空 EOF 的短宽限期（500 ms）。
pub(crate) const POST_EXIT_STREAM_GRACE: Duration = Duration::from_millis(500);
/// 单流增量合并窗口：自首个待发字节起最多攒 50 ms 再推送。
pub(crate) const DELTA_FLUSH_INTERVAL: Duration = Duration::from_millis(50);
/// 单流待发内容达到 8 KiB 时不等窗口到期立即推送。
pub(crate) const DELTA_FLUSH_BYTES: usize = 8 * 1024;

const STREAM_CHUNK_BYTES: usize = 8 * 1024;
const STOP_ACK_GRACE: Duration = Duration::from_millis(100);

/// 采集器与读协程共享的推送闸门：采集器丢弃时置空，之后读协程不再推送。
///
/// `emit` 在锁内调用，因此置空返回后不会再有进行中的推送；`emit` 本身不阻塞，持锁时间很短。
type DeltaGate = Arc<Mutex<Option<ToolProgress>>>;

/// 单流增量编码器：按 UTF-8 边界切分、按 50 ms / 8 KiB 合并、累计达单流上限后停推。
pub(crate) struct DeltaEncoder {
    gate: DeltaGate,
    channel: ToolOutputChannel,
    pending: Vec<u8>,
    /// 当前待发窗口内首个字节的到达时刻；只剩残缺 UTF-8 尾部时为 `None`，不触发定时推送。
    pending_since: Option<Instant>,
    emitted_bytes: usize,
}

impl DeltaEncoder {
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new(progress: ToolProgress, channel: ToolOutputChannel) -> Self {
        Self::with_gate(Arc::new(Mutex::new(Some(progress))), channel)
    }

    fn with_gate(gate: DeltaGate, channel: ToolOutputChannel) -> Self {
        Self {
            gate,
            channel,
            pending: Vec::new(),
            pending_since: None,
            emitted_bytes: 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.emitted_bytes >= MAX_STREAM_CAPTURE_BYTES
    }

    /// 读到新字节：攒入待发缓冲，满 8 KiB 或窗口到期即推送。
    pub(crate) fn push(&mut self, bytes: &[u8], now: Instant) {
        if self.exhausted() || bytes.is_empty() {
            return;
        }
        self.pending.extend_from_slice(bytes);
        let since = *self.pending_since.get_or_insert(now);
        if self.pending.len() >= DELTA_FLUSH_BYTES
            || now.saturating_duration_since(since) >= DELTA_FLUSH_INTERVAL
        {
            self.flush(false);
        }
    }

    /// 下一次定时推送的截止时刻；没有待发窗口时为 `None`。
    #[must_use]
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending_since.map(|since| since + DELTA_FLUSH_INTERVAL)
    }

    /// 截止时刻到达：推送窗口内已完整的字符。
    pub(crate) fn flush_due(&mut self, now: Instant) {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.flush(false);
        }
    }

    /// 流结束（EOF、停止信号或读错误）：剩余内容一次发完，残缺尾部按替换符发出。
    pub(crate) fn finish(&mut self) {
        self.flush(true);
    }

    fn flush(&mut self, is_final: bool) {
        self.pending_since = None;
        if self.exhausted() {
            self.pending.clear();
            return;
        }
        let keep = if is_final {
            0
        } else {
            incomplete_utf8_tail_len(&self.pending)
        };
        let tail = self.pending.split_off(self.pending.len() - keep);
        let head = std::mem::replace(&mut self.pending, tail);
        if head.is_empty() {
            return;
        }
        let decoded = String::from_utf8_lossy(&head);
        let budget = MAX_STREAM_CAPTURE_BYTES - self.emitted_bytes;
        let text = truncate_utf8(&decoded, budget);
        if text.len() < decoded.len() {
            // 达到单流推送上限：此后只采集不推送，管道照常排空。
            self.emitted_bytes = MAX_STREAM_CAPTURE_BYTES;
            self.pending.clear();
        } else {
            self.emitted_bytes += text.len();
        }
        if text.is_empty() {
            return;
        }
        let gate = lock_unpoisoned(&self.gate);
        if let Some(progress) = gate.as_ref() {
            progress.emit(ToolOutputDelta {
                channel: self.channel,
                text: text.to_owned(),
            });
        }
    }
}

/// 末尾未完结的合法 UTF-8 前缀字节数（0..=3），这部分留到下一块再解码。
fn incomplete_utf8_tail_len(bytes: &[u8]) -> usize {
    trim_incomplete_utf8_tail(bytes).1
}

/// 单流有界读取结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CapturedStream {
    pub bytes: Vec<u8>,
    pub discarded_bytes: usize,
}

/// 并发有界读取异步流：最多缓存 `max_bytes` 字节，超限后持续排空管道直至 EOF 并累计丢弃字节数；
/// 当 `stop` 信号触发（如子进程已退出但未关闭管道宽限到期）时立即跳出循环并保留已采集数据。
/// 读到的字节先经可选的 CLIXML 过滤（PowerShell stderr），再写入捕获缓冲并交给 `encoder`；
/// 读协程不等待消费方，推送不阻塞读取。
pub(crate) async fn read_stream_bounded_with_stop<R>(
    mut reader: R,
    max_bytes: usize,
    mut stop: oneshot::Receiver<()>,
    encoder: &mut DeltaEncoder,
    mut clixml: Option<ClixmlFilter>,
) -> io::Result<CapturedStream>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Vec::new();
    let mut discarded_bytes: usize = 0;
    let mut chunk = [0u8; STREAM_CHUNK_BYTES];
    let mut accept = |data: &[u8], encoder: &mut DeltaEncoder| {
        let remaining = max_bytes.saturating_sub(captured.len());
        let take = remaining.min(data.len());
        captured.extend_from_slice(&data[..take]);
        discarded_bytes = discarded_bytes.saturating_add(data.len() - take);
        encoder.push(data, Instant::now());
    };

    let read_err = loop {
        let deadline = encoder.deadline();
        let flush_at = tokio::time::Instant::from_std(deadline.unwrap_or_else(Instant::now));
        let read_res = tokio::select! {
            biased;
            _ = &mut stop => break None,
            () = tokio::time::sleep_until(flush_at), if deadline.is_some() => {
                // `sleep_until` 唤醒后 `Instant::now()` 在极少数时钟粒度下可能略早于 `deadline`，
                // 取两者最大值确保到期分支必定触发推送，避免空转。
                let now = deadline.map_or_else(Instant::now, |d| Instant::now().max(d));
                encoder.flush_due(now);
                continue;
            }
            res = reader.read(&mut chunk) => res,
        };
        match read_res {
            Ok(0) => break None,
            Ok(n) => match clixml.as_mut() {
                Some(filter) => accept(&filter.push(&chunk[..n]), encoder),
                None => accept(&chunk[..n], encoder),
            },
            Err(err) => break Some(err),
        }
    };
    if let Some(filter) = clixml.as_mut() {
        accept(&filter.finish(), encoder);
    }
    encoder.finish();

    if let Some(err) = read_err
        && captured.is_empty()
        && discarded_bytes == 0
    {
        return Err(err);
    }
    Ok(CapturedStream {
        bytes: captured,
        discarded_bytes,
    })
}

/// 托管后台有界流读取任务的 RAII 采集器：
/// - `collect(grace)` 先在 `grace` 内等待自然 EOF；若管道仍未关闭则发送停止信号优雅收口，
///   保留超时前已采集的全部输出而非丢弃为空；
/// - 随 Future 丢弃（如 `race_cancel`）自动中止后台读取任务，并关闭推送闸门。
#[derive(Debug)]
pub(crate) struct StreamCollector {
    stop_tx: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<io::Result<CapturedStream>>>,
    gate: DeltaGate,
}

impl StreamCollector {
    /// 启动后台有界流采集任务，执行期增量经 `progress` 以 `channel` 推送；
    /// `decode_clixml` 为真时先把 PowerShell 写进该流的 CLIXML 还原为纯文本。
    #[must_use]
    pub(crate) fn spawn<R>(
        reader: R,
        max_bytes: usize,
        progress: ToolProgress,
        channel: ToolOutputChannel,
        decode_clixml: bool,
    ) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (stop_tx, stop_rx) = oneshot::channel();
        let gate: DeltaGate = Arc::new(Mutex::new(Some(progress)));
        let mut encoder = DeltaEncoder::with_gate(Arc::clone(&gate), channel);
        let handle = tokio::spawn(async move {
            let clixml = decode_clixml.then(ClixmlFilter::default);
            read_stream_bounded_with_stop(reader, max_bytes, stop_rx, &mut encoder, clixml).await
        });
        Self {
            stop_tx: Some(stop_tx),
            handle: Some(handle),
            gate,
        }
    }

    /// 在 `grace` 内等待流自然到达 EOF；到期仍未闭合时通知采集协程优雅返回已读取内容。
    pub(crate) async fn collect(mut self, grace: Duration) -> CapturedStream {
        let Some(handle) = self.handle.as_mut() else {
            return CapturedStream::default();
        };

        if let Ok(joined) = tokio::time::timeout(grace, &mut *handle).await {
            self.handle = None;
            return match joined {
                Ok(Ok(stream)) => stream,
                _ => CapturedStream::default(),
            };
        }

        // 宽限期满但管道仍被残留句柄持有：通知读协程立即返回已采集缓冲，避免丢弃部分输出。
        if let Some(tx) = self.stop_tx.take() {
            ignore_cleanup_err(tx.send(()));
        }
        if let Ok(joined) = tokio::time::timeout(STOP_ACK_GRACE, &mut *handle).await {
            self.handle = None;
            return match joined {
                Ok(Ok(stream)) => stream,
                _ => CapturedStream::default(),
            };
        }

        // 极端兜底：未在短收口窗口响应时由 Drop 自动 abort 任务。
        CapturedStream::default()
    }
}

impl Drop for StreamCollector {
    fn drop(&mut self) {
        // 先关闭推送闸门：取消路径上 `abort` 是异步生效的，闸门保证丢弃返回后不再推送增量。
        *lock_unpoisoned(&self.gate) = None;
        if let Some(tx) = self.stop_tx.take() {
            ignore_cleanup_err(tx.send(()));
        }
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// 若单流在上限处截断了尾部多字节 UTF-8 字符，剥离不完整的末尾 1..=3 字节以免产生替换符。
fn trim_incomplete_utf8_tail(bytes: &[u8]) -> (&[u8], usize) {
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
            return (&bytes[..start], actual_len);
        }
    }
    (bytes, 0)
}

fn decode_stream(stream: &CapturedStream) -> (String, usize) {
    if stream.discarded_bytes > 0 {
        let (clean_slice, trimmed) = trim_incomplete_utf8_tail(&stream.bytes);
        (
            String::from_utf8_lossy(clean_slice).into_owned(),
            stream.discarded_bytes.saturating_add(trimmed),
        )
    } else {
        (String::from_utf8_lossy(&stream.bytes).into_owned(), 0)
    }
}

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn format_truncation_notice(discarded_bytes: usize) -> String {
    format!("\n[输出已截断：丢弃了 {discarded_bytes} 字节]")
}

pub(crate) fn truncate_formatted_text(
    raw_merged: &str,
    stream_discarded: usize,
    max_output_bytes: usize,
) -> String {
    if stream_discarded == 0 && raw_merged.len() <= max_output_bytes {
        return raw_merged.to_owned();
    }

    // 截断提示本身的字节数随 N 位数变化，迭代不动点单调收敛（通常 2~3 次）。
    let mut extra_discarded: usize = 0;
    loop {
        let total_discarded = stream_discarded.saturating_add(extra_discarded);
        let notice = format_truncation_notice(total_discarded);
        if notice.len() >= max_output_bytes {
            return truncate_utf8(&notice, max_output_bytes).to_owned();
        }
        let budget = max_output_bytes - notice.len();
        let prefix = truncate_utf8(raw_merged, budget);
        let new_extra_discarded = raw_merged.len() - prefix.len();
        if new_extra_discarded == extra_discarded {
            let mut out = String::with_capacity(prefix.len() + notice.len());
            out.push_str(prefix);
            out.push_str(&notice);
            return out;
        }
        extra_discarded = new_extra_discarded;
    }
}

/// 合并执行状态、`stdout` 与 `stderr`，并在超过 `max_output_bytes` 或单流发生丢弃时
/// 按 UTF-8 字符边界安全截断并附带 `[输出已截断：丢弃了 N 字节]` 标记（总长严格 `<= max_output_bytes`）。
#[must_use]
pub(crate) fn format_and_truncate_output(
    status_header: &str,
    stdout: &CapturedStream,
    stderr: &CapturedStream,
    max_output_bytes: usize,
) -> String {
    let (stdout_text, stdout_discarded) = decode_stream(stdout);
    let (stderr_text, stderr_discarded) = decode_stream(stderr);
    let stream_discarded = stdout_discarded.saturating_add(stderr_discarded);

    let mut raw_merged = String::from(status_header);
    if !stdout_text.is_empty() {
        raw_merged.push_str("\nstdout:\n");
        raw_merged.push_str(&stdout_text);
    }
    if !stderr_text.is_empty() {
        if !raw_merged.ends_with('\n') {
            raw_merged.push('\n');
        }
        raw_merged.push_str("stderr:\n");
        raw_merged.push_str(&stderr_text);
    }

    truncate_formatted_text(&raw_merged, stream_discarded, max_output_bytes)
}

/// 格式化 PTY 模式下已完成/已退出命令的脱敏纯文本输出（与既有 `parseTerminalOutput` 契约一致）。
#[must_use]
pub(crate) fn format_pty_completed_output(exit_code: i32, sanitized_output: &str) -> String {
    let header = format!("exit_code: {exit_code}");
    if sanitized_output.is_empty() {
        return header;
    }
    let mut raw = String::with_capacity(header.len() + 9 + sanitized_output.len());
    raw.push_str(&header);
    raw.push_str("\nstdout:\n");
    raw.push_str(sanitized_output);
    truncate_formatted_text(&raw, 0, MAX_OUTPUT_BYTES)
}

/// 按 ADR-0026 第 4 节契约格式化 `terminal_exec` 后台或超时保活运行态输出：
/// `running: terminal_id=<id>`（若有脱敏纯文本则附 `\n<文本>`，总长严格 `<= MAX_OUTPUT_BYTES`）。
#[must_use]
pub fn format_running_terminal_output(terminal_id: &str, sanitized_screen_text: &str) -> String {
    format_running_terminal_output_with_cap(terminal_id, sanitized_screen_text, MAX_OUTPUT_BYTES)
}

#[must_use]
pub(crate) fn format_running_terminal_output_with_cap(
    terminal_id: &str,
    sanitized_screen_text: &str,
    max_output_bytes: usize,
) -> String {
    let header = format!("{TERMINAL_RUNNING_HEADER_PREFIX}{terminal_id}");
    if sanitized_screen_text.is_empty() {
        return truncate_utf8(&header, max_output_bytes).to_owned();
    }
    let mut raw = String::with_capacity(header.len() + 1 + sanitized_screen_text.len());
    raw.push_str(&header);
    raw.push('\n');
    raw.push_str(sanitized_screen_text);
    truncate_formatted_text(&raw, 0, max_output_bytes)
}

/// 从 `terminal_exec` 运行态出参首行提取 `terminal_id`；非运行态文本或空白 ID 返回 `None`。
#[must_use]
pub fn parse_running_terminal_id(text: &str) -> Option<&str> {
    let first_line = text.split('\n').next()?.trim_end_matches('\r');
    let id = first_line.strip_prefix(TERMINAL_RUNNING_HEADER_PREFIX)?;
    (!id.is_empty() && !id.chars().any(char::is_whitespace)).then_some(id)
}

#[cfg(test)]
#[path = "tests/output.rs"]
mod tests;
