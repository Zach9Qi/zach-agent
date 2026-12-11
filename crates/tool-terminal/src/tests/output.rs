#![cfg(test)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::{ToolOutputChannel, ToolOutputDelta, ToolProgress};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use super::{
    CapturedStream, DELTA_FLUSH_BYTES, DELTA_FLUSH_INTERVAL, DeltaEncoder, MAX_OUTPUT_BYTES,
    MAX_STREAM_CAPTURE_BYTES, StreamCollector, TERMINAL_RUNNING_HEADER_PREFIX,
    format_and_truncate_output, format_running_terminal_output,
    format_running_terminal_output_with_cap, parse_running_terminal_id,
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
    let captured = read_stream_bounded_with_stop(payload.as_slice(), 1024, rx, &mut encoder, None)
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

#[test]
fn running_terminal_output_header_contract_formats_truncates_and_parses() {
    assert_eq!(TERMINAL_RUNNING_HEADER_PREFIX, "running: terminal_id=");
    assert_eq!(
        format_running_terminal_output("term_1", ""),
        "running: terminal_id=term_1"
    );
    let with_screen = format_running_terminal_output("term_7", "ready on :3000\nwatching...");
    assert_eq!(
        with_screen,
        "running: terminal_id=term_7\nready on :3000\nwatching..."
    );
    assert_eq!(parse_running_terminal_id(&with_screen), Some("term_7"));
    assert_eq!(
        parse_running_terminal_id("running: terminal_id=term_9\r\nok"),
        Some("term_9")
    );
    for invalid in [
        "",
        "exit_code: 0",
        "running: terminal_id=",
        "running: terminal_id=term 1",
        "running: terminal_id=term_1 extra",
    ] {
        assert_eq!(
            parse_running_terminal_id(invalid),
            None,
            "非法运行态头不应解析成功: {invalid:?}"
        );
    }

    let long_screen = "日志输出中\u{20000}".repeat(200);
    for cap in [96usize, 97, 98, 99, 128] {
        let truncated = format_running_terminal_output_with_cap("term_4", &long_screen, cap);
        assert!(
            truncated.len() <= cap,
            "超预算: {} > {cap}",
            truncated.len()
        );
        assert_eq!(parse_running_terminal_id(&truncated), Some("term_4"));
        assert!(truncated.contains("[输出已截断：丢弃了 "));
    }
}
