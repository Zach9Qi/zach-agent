//! 有界并发流采集、执行期增量推送与 64 KiB UTF-8 安全合并截断。

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use agent_core::{ToolOutputChannel, ToolOutputDelta, ToolProgress};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::clixml::ClixmlFilter;

/// 单流（`stdout` 或 `stderr`）内存捕获上限（128 KiB），同时是单流累计增量推送上限（ADR-0015 第 4 节）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;
/// 合并格式化后的最终输出上限（64 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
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
        let gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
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
            let _ = tx.send(());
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
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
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

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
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

    if stream_discarded == 0 && raw_merged.len() <= max_output_bytes {
        return raw_merged;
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
        let prefix = truncate_utf8(&raw_merged, budget);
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use agent_core::{ToolOutputChannel, ToolOutputDelta, ToolProgress};
    use tokio::io::AsyncWriteExt;
    use tokio::sync::oneshot;

    use super::{
        CapturedStream, DELTA_FLUSH_BYTES, DELTA_FLUSH_INTERVAL, DeltaEncoder, MAX_OUTPUT_BYTES,
        MAX_STREAM_CAPTURE_BYTES, StreamCollector, format_and_truncate_output,
        read_stream_bounded_with_stop,
    };

    type Recorded = Arc<Mutex<Vec<ToolOutputDelta>>>;

    fn recording_encoder(channel: ToolOutputChannel) -> (DeltaEncoder, Recorded) {
        let recorded: Recorded = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&recorded);
        let progress = ToolProgress::from_fn(move |delta| {
            sink.lock().expect("增量记录锁").push(delta);
        });
        (DeltaEncoder::new(progress, channel), recorded)
    }

    fn texts(recorded: &Recorded) -> Vec<String> {
        recorded
            .lock()
            .expect("增量记录锁")
            .iter()
            .map(|delta| delta.text.clone())
            .collect()
    }

    #[test]
    fn delta_encoder_keeps_incomplete_utf8_tail_until_next_chunk() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let t0 = Instant::now();
        // "中" = E4 B8 AD；"𠀀" = F0 A0 80 80。第一块在两个字符中间各切一刀。
        let raw = "a中𠀀b".as_bytes();
        encoder.push(&raw[..3], t0);
        encoder.flush_due(t0 + DELTA_FLUSH_INTERVAL);
        assert_eq!(
            texts(&recorded),
            vec!["a".to_owned()],
            "残缺的 `中` 留到下一块"
        );
        encoder.push(&raw[3..6], t0 + DELTA_FLUSH_INTERVAL);
        encoder.flush_due(t0 + DELTA_FLUSH_INTERVAL * 2);
        assert_eq!(texts(&recorded), vec!["a".to_owned(), "中".to_owned()]);
        encoder.push(&raw[6..], t0 + DELTA_FLUSH_INTERVAL * 2);
        encoder.finish();
        let all = texts(&recorded);
        assert_eq!(all.concat(), "a中𠀀b");
        assert!(all.iter().all(|text| !text.contains('\u{FFFD}')));
        assert!(
            recorded
                .lock()
                .expect("增量记录锁")
                .iter()
                .all(|delta| delta.channel == ToolOutputChannel::Stdout)
        );
    }

    #[test]
    fn delta_encoder_finish_emits_truncated_tail_lossily() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stderr);
        let raw = "x中".as_bytes();
        encoder.push(&raw[..2], Instant::now());
        encoder.finish();
        assert_eq!(texts(&recorded), vec!["x\u{FFFD}".to_owned()]);
    }

    #[test]
    fn delta_encoder_merges_within_50ms_window() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let t0 = Instant::now();
        for i in 0..10u32 {
            encoder.push(b"ab", t0 + Duration::from_millis(u64::from(i) * 4));
        }
        assert!(texts(&recorded).is_empty(), "50 ms 窗口内不推送");
        assert_eq!(encoder.deadline(), Some(t0 + DELTA_FLUSH_INTERVAL));
        encoder.flush_due(t0 + DELTA_FLUSH_INTERVAL - Duration::from_millis(1));
        assert!(texts(&recorded).is_empty(), "截止前不推送");
        encoder.flush_due(t0 + DELTA_FLUSH_INTERVAL);
        assert_eq!(texts(&recorded), vec!["ab".repeat(10)]);
        assert_eq!(encoder.deadline(), None, "推送后没有待发窗口");
        // 窗口到期后的下一次读取直接触发推送，不再等新窗口。
        encoder.push(b"c", t0 + DELTA_FLUSH_INTERVAL * 3);
        encoder.push(b"d", t0 + DELTA_FLUSH_INTERVAL * 4);
        assert_eq!(texts(&recorded), vec!["ab".repeat(10), "cd".to_owned()]);
    }

    #[test]
    fn delta_encoder_flushes_immediately_at_8kib() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let t0 = Instant::now();
        encoder.push(&vec![b'x'; DELTA_FLUSH_BYTES - 1], t0);
        assert!(texts(&recorded).is_empty());
        encoder.push(b"y", t0);
        let all = texts(&recorded);
        assert_eq!(all.len(), 1, "达到 8 KiB 不等窗口立即推送");
        assert_eq!(all[0].len(), DELTA_FLUSH_BYTES);
        assert!(all[0].ends_with('y'));
    }

    #[test]
    fn delta_encoder_stops_at_stream_capture_cap() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let t0 = Instant::now();
        let block = vec![b'z'; DELTA_FLUSH_BYTES];
        for _ in 0..(MAX_STREAM_CAPTURE_BYTES / DELTA_FLUSH_BYTES + 4) {
            encoder.push(&block, t0);
        }
        encoder.push(b"tail", t0);
        encoder.finish();
        let total: usize = texts(&recorded).iter().map(String::len).sum();
        assert_eq!(total, MAX_STREAM_CAPTURE_BYTES);
    }

    #[test]
    fn delta_encoder_replaces_invalid_utf8_and_latches_multibyte_cap() {
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let t0 = Instant::now();
        encoder.push(b"ok\xFF\xFEend", t0);
        encoder.flush_due(t0 + DELTA_FLUSH_INTERVAL);
        assert_eq!(texts(&recorded), vec!["ok\u{FFFD}\u{FFFD}end".to_owned()]);

        // 推到剩余 1 字节预算，再塞入 3 字节中文字符和后续 ASCII：字符放不下应锁死上限，后续 ASCII 亦不再发出。
        let (mut capped, capped_rec) = recording_encoder(ToolOutputChannel::Stdout);
        let prefix = vec![b'a'; MAX_STREAM_CAPTURE_BYTES - 1];
        capped.push(&prefix, t0);
        capped.push("中".as_bytes(), t0 + DELTA_FLUSH_INTERVAL);
        capped.push(b"x", t0 + DELTA_FLUSH_INTERVAL * 2);
        capped.finish();
        let joined: String = texts(&capped_rec).concat();
        assert_eq!(joined.len(), MAX_STREAM_CAPTURE_BYTES - 1);
        assert!(!joined.ends_with('x'));
    }

    #[tokio::test]
    async fn bounded_stream_reader_caps_memory_and_drains_remainder() {
        let payload = vec![b'X'; 40_000];
        let (_tx, rx) = oneshot::channel();
        let (mut encoder, recorded) = recording_encoder(ToolOutputChannel::Stdout);
        let captured =
            read_stream_bounded_with_stop(payload.as_slice(), 1024, rx, &mut encoder, None)
                .await
                .expect("读取内存切片不应失败");
        assert_eq!(captured.bytes.len(), 1024);
        assert_eq!(captured.discarded_bytes, 40_000 - 1024);
        let total: usize = texts(&recorded).iter().map(String::len).sum();
        assert_eq!(
            total, 40_000,
            "增量推送不受捕获上限 1024 影响，受单流推送上限约束"
        );
    }

    #[tokio::test]
    async fn unclosed_pipe_returns_within_short_grace_and_preserves_captured_output() {
        let (mut writer, reader) = tokio::io::duplex(4096);
        let collector = StreamCollector::spawn(
            reader,
            MAX_STREAM_CAPTURE_BYTES,
            ToolProgress::noop(),
            ToolOutputChannel::Stdout,
            false,
        );

        writer
            .write_all(b"partial-output-before-open-pipe\n")
            .await
            .expect("写入内存管道失败");
        writer.flush().await.expect("刷新内存管道失败");

        // 刻意保持 writer 打开不发 EOF，验证宽限到期后及时收敛且完整保留已读内容
        let started = Instant::now();
        let captured = collector.collect(Duration::from_millis(80)).await;
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(2),
            "未闭合管道必须在短宽限内返回，实际耗时 {elapsed:?}"
        );
        assert_eq!(captured.bytes, b"partial-output-before-open-pipe\n");
        assert_eq!(captured.discarded_bytes, 0);

        drop(writer);
    }

    #[test]
    fn formatting_without_truncation_keeps_full_stdout_and_stderr() {
        let out = CapturedStream {
            bytes: b"hello stdout\n".to_vec(),
            discarded_bytes: 0,
        };
        let err = CapturedStream {
            bytes: b"warn stderr\n".to_vec(),
            discarded_bytes: 0,
        };
        let rendered = format_and_truncate_output("exit_code: 0", &out, &err, MAX_OUTPUT_BYTES);
        assert!(rendered.contains("exit_code: 0"));
        assert!(rendered.contains("hello stdout"));
        assert!(rendered.contains("warn stderr"));
        assert!(!rendered.contains("输出已截断"));
    }

    #[test]
    fn truncation_respects_utf8_char_boundaries_and_byte_budget() {
        // 3 字节中文字符 + 4 字节扩展汉字，制造多种截断边界
        let chunk = "中文测试内容\u{20000}";
        let repeated = chunk.repeat(400);
        let out = CapturedStream {
            bytes: repeated.into_bytes(),
            discarded_bytes: 0,
        };
        let err = CapturedStream::default();

        for budget in [120usize, 121, 122, 123, 256, 512] {
            let rendered = format_and_truncate_output("exit_code: 0", &out, &err, budget);
            assert!(
                rendered.len() <= budget,
                "输出长度 {} 超过预算 {budget}",
                rendered.len()
            );
            assert!(
                rendered.contains("[输出已截断：丢弃了 "),
                "超限时必须携带截断提示: {rendered}"
            );
            assert!(rendered.ends_with(" 字节]"));
        }
    }

    #[test]
    fn stream_level_discard_always_attaches_notice_within_64kib_cap() {
        let out = CapturedStream {
            bytes: b"short head".to_vec(),
            discarded_bytes: 999_999,
        };
        let err = CapturedStream::default();
        let rendered = format_and_truncate_output("exit_code: 0", &out, &err, MAX_OUTPUT_BYTES);
        assert!(rendered.len() <= MAX_OUTPUT_BYTES);
        assert!(rendered.contains("[输出已截断：丢弃了 999999 字节]"));
    }

    #[test]
    fn split_multibyte_utf8_at_stream_cap_is_trimmed_cleanly_without_replacement_char() {
        // "中文" 占 6 字节，截断到 5 字节时末尾残留 2 字节不完整 UTF-8 前缀
        let raw = "中文测试".as_bytes();
        let out = CapturedStream {
            bytes: raw[..5].to_vec(),
            discarded_bytes: raw.len() - 5,
        };
        let err = CapturedStream::default();
        let rendered = format_and_truncate_output("exit_code: 0", &out, &err, MAX_OUTPUT_BYTES);
        assert!(rendered.contains("中"));
        assert!(
            !rendered.contains('\u{FFFD}'),
            "单流边界处的残缺多字节 UTF-8 不应产出替换字符: {rendered}"
        );
        // 原丢弃 7 字节 + 剥离尾部 2 字节 = 共丢弃 9 字节
        assert!(
            rendered.contains("[输出已截断：丢弃了 9 字节]"),
            "实际输出: {rendered}"
        );
    }
}
