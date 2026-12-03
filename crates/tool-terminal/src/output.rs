//! 有界并发流采集与 64 KiB UTF-8 安全合并截断。

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// 单流（`stdout` 或 `stderr`）内存捕获上限（128 KiB）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;
/// 合并格式化后的最终输出上限（64 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// 子进程退出或被终止后等待管道排空 EOF 的短宽限期（500 ms）。
pub(crate) const POST_EXIT_STREAM_GRACE: Duration = Duration::from_millis(500);

const STREAM_CHUNK_BYTES: usize = 8 * 1024;
const STOP_ACK_GRACE: Duration = Duration::from_millis(100);

/// 单流有界读取结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CapturedStream {
    pub bytes: Vec<u8>,
    pub discarded_bytes: usize,
}

/// 并发有界读取异步流：最多缓存 `max_bytes` 字节，超限后持续排空管道直至 EOF 并累计丢弃字节数；
/// 当 `stop` 信号触发（如子进程已退出但未关闭管道宽限到期）时立即跳出循环并保留已采集数据。
pub(crate) async fn read_stream_bounded_with_stop<R>(
    mut reader: R,
    max_bytes: usize,
    mut stop: oneshot::Receiver<()>,
) -> io::Result<CapturedStream>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Vec::new();
    let mut discarded_bytes: usize = 0;
    let mut chunk = [0u8; STREAM_CHUNK_BYTES];

    loop {
        let read_res = tokio::select! {
            biased;
            _ = &mut stop => break,
            res = reader.read(&mut chunk) => res,
        };
        match read_res {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(captured.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    captured.extend_from_slice(&chunk[..take]);
                    discarded_bytes = discarded_bytes.saturating_add(n - take);
                } else {
                    discarded_bytes = discarded_bytes.saturating_add(n);
                }
            }
            Err(err) => {
                if captured.is_empty() && discarded_bytes == 0 {
                    return Err(err);
                }
                break;
            }
        }
    }

    Ok(CapturedStream {
        bytes: captured,
        discarded_bytes,
    })
}

/// 托管后台有界流读取任务的 RAII 采集器：
/// - `collect(grace)` 先在 `grace` 内等待自然 EOF；若管道仍未关闭则发送停止信号优雅收口，
///   保留超时前已采集的全部输出而非丢弃为空；
/// - 随 Future 丢弃（如 `race_cancel`）自动中止后台读取任务。
#[derive(Debug)]
pub(crate) struct StreamCollector {
    stop_tx: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<io::Result<CapturedStream>>>,
}

impl StreamCollector {
    /// 启动后台有界流采集任务。
    #[must_use]
    pub(crate) fn spawn<R>(reader: R, max_bytes: usize) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (stop_tx, stop_rx) = oneshot::channel();
        let handle = tokio::spawn(read_stream_bounded_with_stop(reader, max_bytes, stop_rx));
        Self {
            stop_tx: Some(stop_tx),
            handle: Some(handle),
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
    use std::time::{Duration, Instant};

    use tokio::io::AsyncWriteExt;
    use tokio::sync::oneshot;

    use super::{
        CapturedStream, MAX_OUTPUT_BYTES, MAX_STREAM_CAPTURE_BYTES, StreamCollector,
        format_and_truncate_output, read_stream_bounded_with_stop,
    };

    #[tokio::test]
    async fn bounded_stream_reader_caps_memory_and_drains_remainder() {
        let payload = vec![b'X'; 40_000];
        let (_tx, rx) = oneshot::channel();
        let captured = read_stream_bounded_with_stop(payload.as_slice(), 1024, rx)
            .await
            .expect("读取内存切片不应失败");
        assert_eq!(captured.bytes.len(), 1024);
        assert_eq!(captured.discarded_bytes, 40_000 - 1024);
    }

    #[tokio::test]
    async fn unclosed_pipe_returns_within_short_grace_and_preserves_captured_output() {
        let (mut writer, reader) = tokio::io::duplex(4096);
        let collector = StreamCollector::spawn(reader, MAX_STREAM_CAPTURE_BYTES);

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
