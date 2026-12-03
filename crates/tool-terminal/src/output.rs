//! 有界并发流采集与 64 KiB UTF-8 安全合并截断。

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt};

/// 单流（`stdout` 或 `stderr`）内存捕获上限（128 KiB）。
pub const MAX_STREAM_CAPTURE_BYTES: usize = 128 * 1024;
/// 合并格式化后的最终输出上限（64 KiB）。
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

const STREAM_CHUNK_BYTES: usize = 8 * 1024;

/// 单流有界读取结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CapturedStream {
    pub bytes: Vec<u8>,
    pub discarded_bytes: usize,
}

/// 并发有界读取异步流：最多缓存 `max_bytes` 字节，超限后持续排空管道直至 EOF 并累计丢弃字节数，
/// 防止子进程写满操作系统管道缓冲区引发死锁。
pub(crate) async fn read_stream_bounded<R>(
    mut reader: R,
    max_bytes: usize,
) -> io::Result<CapturedStream>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Vec::new();
    let mut discarded_bytes: usize = 0;
    let mut chunk = [0u8; STREAM_CHUNK_BYTES];

    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(captured.len());
        if remaining > 0 {
            let take = remaining.min(n);
            captured.extend_from_slice(&chunk[..take]);
            discarded_bytes = discarded_bytes.saturating_add(n - take);
        } else {
            discarded_bytes = discarded_bytes.saturating_add(n);
        }
    }

    Ok(CapturedStream {
        bytes: captured,
        discarded_bytes,
    })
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
    use super::{
        CapturedStream, MAX_OUTPUT_BYTES, format_and_truncate_output, read_stream_bounded,
    };

    #[tokio::test]
    async fn bounded_stream_reader_caps_memory_and_drains_remainder() {
        let payload = vec![b'X'; 40_000];
        let captured = read_stream_bounded(payload.as_slice(), 1024)
            .await
            .expect("读取内存切片不应失败");
        assert_eq!(captured.bytes.len(), 1024);
        assert_eq!(captured.discarded_bytes, 40_000 - 1024);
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
