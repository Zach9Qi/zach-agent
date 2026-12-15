//! 统一 SSE 字节切行（[`SseLineFramer`]）与流式后台驱动（[`spawn_sse_stream`] / [`ChannelEventStream`]）。

use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll};

use agent_core::{
    CancelToken, CoreError, ModelStreamEvent, ProviderRecoveryAction, SecretString,
    ignore_cleanup_err,
};
use bytes::Bytes;
use futures_core::Stream;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::DEFAULT_STREAM_CHANNEL_CAPACITY;
use crate::error::{map_transport_error, stream_idle_timeout_error};
use crate::http::StreamTimeoutConfig;

/// 单帧已组装完成的 SSE 事件（不含帧尾空行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// 完整行内检测到非法 UTF-8 字节序列的错误标记。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidUtf8Error;

/// 协议无关的 SSE 字节流切行与事件帧组装器。
///
/// 语义约束：
/// - 完整行（已收到 `\n`，剥离可选 `\r`）含非法 UTF-8 时返回 [`InvalidUtf8Error`]；
/// - 到达 EOF（[`Self::finish_eof`]）时若无换行尾部含半截多字节 UTF-8 字节，
///   丢弃该未完成帧并返回 `None`，交由上层协议统一归类为可重试 `stream_disconnected`。
#[derive(Debug, Default)]
pub struct SseLineFramer {
    raw_buf: Vec<u8>,
    read_pos: usize,
    event_type: Option<String>,
    data_buf: String,
    has_data: bool,
}

impl SseLineFramer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入任意边界切分的原始字节块到内部缓冲，随后循环调用 [`Self::next_frame`] 读取完整帧。
    pub fn push_chunk(&mut self, chunk: &[u8]) {
        if !chunk.is_empty() {
            self.raw_buf.extend_from_slice(chunk);
        }
    }

    /// 从内部缓冲按 `\n` 切行并尝试组装下一帧完整 SSE 事件。
    ///
    /// 返回 `Ok(None)` 表示当前缓冲不足以组成新帧；仅当完整行（已收到 `\n`）含非法 UTF-8 时返回 `Err(InvalidUtf8Error)`。
    pub fn next_frame(&mut self) -> Result<Option<SseFrame>, InvalidUtf8Error> {
        loop {
            let unread = &self.raw_buf[self.read_pos..];
            let Some(rel_nl) = unread.iter().position(|&b| b == b'\n') else {
                self.compact();
                return Ok(None);
            };
            let line_end = self.read_pos + rel_nl;
            let mut slice = &self.raw_buf[self.read_pos..line_end];
            if slice.last() == Some(&b'\r') {
                slice = &slice[..slice.len() - 1];
            }
            let line = match std::str::from_utf8(slice) {
                Ok(s) => s.to_owned(),
                Err(_) => {
                    self.raw_buf.clear();
                    self.read_pos = 0;
                    self.reset_pending_frame();
                    return Err(InvalidUtf8Error);
                }
            };
            self.read_pos = line_end + 1;
            if let Some(frame) = self.apply_line(&line) {
                self.compact();
                return Ok(Some(frame));
            }
        }
    }

    fn compact(&mut self) {
        if self.read_pos == self.raw_buf.len() {
            self.raw_buf.clear();
            self.read_pos = 0;
        } else if self.read_pos >= 4096 {
            self.raw_buf.drain(..self.read_pos);
            self.read_pos = 0;
        }
    }

    /// 底层字节流到达 EOF 时冲洗尾部无换行缓冲与尚未遇空行的待派发帧。
    ///
    /// 若无换行尾部含半截多字节 UTF-8 字节，说明 TCP 连接在字符中途被切断，
    /// 直接丢弃当前未完成帧并返回 `None`，让调用方统一归类为可重试 `stream_disconnected`。
    pub fn finish_eof(&mut self) -> Option<SseFrame> {
        if self.read_pos < self.raw_buf.len() {
            let mut tail = &self.raw_buf[self.read_pos..];
            if tail.last() == Some(&b'\r') {
                tail = &tail[..tail.len() - 1];
            }
            let tail_bytes = tail.to_vec();
            self.raw_buf.clear();
            self.read_pos = 0;
            let Ok(line) = std::str::from_utf8(&tail_bytes) else {
                self.reset_pending_frame();
                return None;
            };
            if let Some(frame) = self.apply_line(line) {
                return Some(frame);
            }
        }
        if self.has_data {
            return Some(self.take_pending_frame());
        }
        self.event_type = None;
        None
    }

    fn apply_line(&mut self, line: &str) -> Option<SseFrame> {
        if line.is_empty() {
            if self.has_data {
                return Some(self.take_pending_frame());
            }
            self.event_type = None;
            return None;
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, raw_value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => {
                self.event_type = Some(raw_value.to_owned());
            }
            "data" => {
                if self.has_data {
                    self.data_buf.push('\n');
                }
                self.data_buf.push_str(raw_value);
                self.has_data = true;
            }
            _ => {}
        }
        None
    }

    fn take_pending_frame(&mut self) -> SseFrame {
        let event = self.event_type.take();
        let data = std::mem::take(&mut self.data_buf);
        self.has_data = false;
        SseFrame { event, data }
    }

    fn reset_pending_frame(&mut self) {
        self.event_type = None;
        self.data_buf.clear();
        self.has_data = false;
    }
}

/// 构造完整 SSE 行非法 UTF-8 错误（不可重试）。
#[must_use]
pub fn invalid_utf8_error(provider_label: &str) -> CoreError {
    CoreError::Provider {
        code: Some("invalid_utf8".into()),
        message: format!("{provider_label} SSE 帧包含非法 UTF-8 字节"),
        recovery: ProviderRecoveryAction::Fatal,
        retry_after_ms: None,
        status_code: None,
    }
}

/// 构造完整 SSE 帧 JSON 畸形错误（不可重试）。
#[must_use]
pub fn invalid_sse_json_error(provider_label: &str, err: &serde_json::Error) -> CoreError {
    CoreError::Provider {
        code: Some("invalid_sse_json".into()),
        message: format!("解析 {provider_label} SSE JSON 负载失败: {err}"),
        recovery: ProviderRecoveryAction::Fatal,
        retry_after_ms: None,
        status_code: None,
    }
}

/// 构造 SSE 未收到终止信号即断流错误（瞬态传输可重试）。
#[must_use]
pub fn stream_disconnected_error(message: impl Into<String>) -> CoreError {
    CoreError::Provider {
        code: Some("stream_disconnected".into()),
        message: message.into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: None,
    }
}

/// 协议专有 SSE 事件解码器契约，供 [`spawn_sse_stream`] 统一驱动。
pub trait SseEventDecoder: Send + 'static {
    /// 推入任意切分边界的原始字节块；`active_secret` 供 SSE 业务错误帧精确擦除活跃密钥。
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    );

    /// 字节流到达 EOF 时冲洗尾部缓冲并收敛终止状态。
    fn finish_eof(
        &mut self,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    );
}

/// 启动后台 SSE 读取任务并返回带 `Drop` 任务中止、三阶段超时与 `active_secret` 透传擦除的事件流。
#[must_use]
pub fn spawn_sse_stream<D: SseEventDecoder>(
    response: reqwest::Response,
    timeouts: StreamTimeoutConfig,
    cancel: CancelToken,
    active_secret: Option<SecretString>,
    decoder: D,
) -> ChannelEventStream {
    spawn_sse_byte_stream(
        response.bytes_stream(),
        timeouts,
        cancel,
        active_secret,
        decoder,
        map_transport_error,
    )
}

fn spawn_sse_byte_stream<D, S, E>(
    byte_stream: S,
    timeouts: StreamTimeoutConfig,
    cancel: CancelToken,
    active_secret: Option<SecretString>,
    mut decoder: D,
    map_err: fn(&E, ProviderRecoveryAction, Option<&SecretString>) -> CoreError,
) -> ChannelEventStream
where
    D: SseEventDecoder,
    S: Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: Send + 'static,
{
    let (tx, rx) = mpsc::channel(DEFAULT_STREAM_CHANNEL_CAPACITY);
    let cancel_task = cancel.clone();

    let handle = tokio::spawn(async move {
        let mut byte_stream = Box::pin(byte_stream);
        let mut queue = VecDeque::new();
        let mut received_first_event = false;
        let mut current_deadline = tokio::time::Instant::now() + timeouts.first_event;

        loop {
            let next_chunk = tokio::select! {
                biased;
                () = cancel_task.cancelled() => {
                    drop(byte_stream);
                    ignore_cleanup_err(tx.try_send(Err(CoreError::Cancelled)));
                    return;
                }
                () = tx.closed() => {
                    drop(byte_stream);
                    return;
                }
                () = tokio::time::sleep_until(current_deadline) => {
                    drop(byte_stream);
                    let msg = if received_first_event {
                        format!(
                            "上游 SSE 响应流空闲超过 {} ms",
                            timeouts.idle.as_millis()
                        )
                    } else {
                        format!(
                            "等待上游首个 SSE 事件（TTFB）超过 {} ms",
                            timeouts.first_event.as_millis()
                        )
                    };
                    let _ = send_event(&tx, &cancel_task, Err(stream_idle_timeout_error(msg))).await;
                    return;
                }
                chunk = poll_fn(|cx| byte_stream.as_mut().poll_next(cx)) => chunk,
            };

            match next_chunk {
                Some(Ok(chunk)) => {
                    decoder.push_bytes(&chunk, active_secret.as_ref(), &mut queue);
                    let produced_event = !queue.is_empty();
                    while let Some(item) = queue.pop_front() {
                        let stop_after =
                            item.is_err() || matches!(item, Ok(ModelStreamEvent::MessageStop));
                        if !send_event(&tx, &cancel_task, item).await {
                            drop(byte_stream);
                            return;
                        }
                        if stop_after {
                            drop(byte_stream);
                            return;
                        }
                    }
                    if produced_event {
                        received_first_event = true;
                        current_deadline = tokio::time::Instant::now() + timeouts.idle;
                    } else if received_first_event && !chunk.is_empty() {
                        // 首事件到达后收到心跳注释或大帧分片字节时顺延空闲窗口；首事件前仅在真实解码出事件后离开 TTFB 阶段。
                        current_deadline = tokio::time::Instant::now() + timeouts.idle;
                    }
                }
                Some(Err(err)) => {
                    drop(byte_stream);
                    let mapped = if cancel_task.is_cancelled() {
                        CoreError::Cancelled
                    } else {
                        map_err(
                            &err,
                            ProviderRecoveryAction::TransientTransport,
                            active_secret.as_ref(),
                        )
                    };
                    let _ = send_event(&tx, &cancel_task, Err(mapped)).await;
                    return;
                }
                None => {
                    drop(byte_stream);
                    decoder.finish_eof(active_secret.as_ref(), &mut queue);
                    while let Some(item) = queue.pop_front() {
                        if !send_event(&tx, &cancel_task, item).await {
                            return;
                        }
                    }
                    return;
                }
            }
        }
    });

    ChannelEventStream {
        rx,
        cancel,
        abort_handle: handle.abort_handle(),
        terminated: false,
    }
}

async fn send_event(
    tx: &mpsc::Sender<Result<ModelStreamEvent, CoreError>>,
    cancel: &CancelToken,
    item: Result<ModelStreamEvent, CoreError>,
) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => {
            ignore_cleanup_err(tx.try_send(Err(CoreError::Cancelled)));
            false
        }
        res = tx.send(item) => res.is_ok(),
    }
}

/// 基于有界通道与后台任务中止句柄的统一模型流实现。
pub struct ChannelEventStream {
    rx: mpsc::Receiver<Result<ModelStreamEvent, CoreError>>,
    cancel: CancelToken,
    abort_handle: AbortHandle,
    terminated: bool,
}

impl fmt::Debug for ChannelEventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelEventStream")
            .field("terminated", &self.terminated)
            .finish_non_exhaustive()
    }
}

impl Stream for ChannelEventStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.terminated {
            return Poll::Ready(None);
        }
        if self.cancel.is_cancelled() {
            self.terminated = true;
            self.rx.close();
            self.abort_handle.abort();
            return Poll::Ready(Some(Err(CoreError::Cancelled)));
        }

        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(item)) => {
                if item.is_err() || matches!(item, Ok(ModelStreamEvent::MessageStop)) {
                    self.terminated = true;
                }
                Poll::Ready(Some(item))
            }
            Poll::Ready(None) => {
                self.terminated = true;
                if self.cancel.is_cancelled() {
                    Poll::Ready(Some(Err(CoreError::Cancelled)))
                } else {
                    Poll::Ready(None)
                }
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for ChannelEventStream {
    fn drop(&mut self) {
        self.abort_handle.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::poll_fn;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use agent_core::{
        CancelSource, CoreError, ModelStreamEvent, ProviderRecoveryAction, SecretString,
    };
    use bytes::Bytes;
    use futures_core::Stream;

    use super::{
        InvalidUtf8Error, SseEventDecoder, SseFrame, SseLineFramer, spawn_sse_byte_stream,
    };
    use crate::error::redact_message;
    use crate::http::StreamTimeoutConfig;

    #[test]
    fn framer_splits_crlf_multibyte_utf8_and_drops_truncated_utf8_at_eof() {
        let mut framer = SseLineFramer::new();
        let raw = b": keepalive\r\nevent: msg\r\ndata: {\"t\":\"\xE4\xB8\xAD\xE6\x96\x87\"}\r\n\r\ndata: line1\ndata: line2";
        let mut frames = Vec::new();
        for b in raw.chunks(1) {
            framer.push_chunk(b);
            while let Some(f) = framer.next_frame().expect("合法 UTF-8 不应失败") {
                frames.push(f);
            }
        }
        assert_eq!(
            frames,
            vec![SseFrame {
                event: Some("msg".into()),
                data: "{\"t\":\"中文\"}".into(),
            }]
        );
        assert_eq!(
            framer.finish_eof(),
            Some(SseFrame {
                event: None,
                data: "line1\nline2".into(),
            })
        );

        // 完整行含非法 UTF-8 必须立即返回 InvalidUtf8Error
        let mut bad_framer = SseLineFramer::new();
        bad_framer.push_chunk(b"data: \xFF\xFE\n\n");
        assert_eq!(bad_framer.next_frame(), Err(InvalidUtf8Error));

        // 多行 data 中途在半个多字节 UTF-8 处断流 EOF：丢弃半截帧返回 None
        let mut cut_framer = SseLineFramer::new();
        cut_framer.push_chunk(b"event: delta\ndata: {\"a\":1,\ndata: \"b\":\"\xE4\xB8");
        assert_eq!(
            cut_framer
                .next_frame()
                .expect("未遇换行前不应误报 invalid_utf8"),
            None
        );
        assert_eq!(cut_framer.finish_eof(), None);
    }

    struct StubErr(String);

    struct StubStream {
        items: VecDeque<Result<Bytes, StubErr>>,
    }

    impl Stream for StubStream {
        type Item = Result<Bytes, StubErr>;

        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.items.pop_front())
        }
    }

    struct NoopDecoder;

    impl SseEventDecoder for NoopDecoder {
        fn push_bytes(
            &mut self,
            _chunk: &[u8],
            _active_secret: Option<&SecretString>,
            out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
        ) {
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id: Some("r1".into()),
                model: None,
                usage: None,
            }));
        }

        fn finish_eof(
            &mut self,
            _active_secret: Option<&SecretString>,
            _out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
        ) {
        }
    }

    fn map_stub_err(
        err: &StubErr,
        recovery: ProviderRecoveryAction,
        active_secret: Option<&SecretString>,
    ) -> CoreError {
        CoreError::Provider {
            code: Some("transport_error".into()),
            message: redact_message(&err.0, active_secret),
            recovery,
            retry_after_ms: None,
            status_code: None,
        }
    }

    #[tokio::test]
    async fn spawn_sse_stream_redacts_active_secret_on_post_200_transport_error() {
        let secret = "gw-opaque-stream-secret-42";
        let stub = StubStream {
            items: VecDeque::from([
                Ok(Bytes::from_static(b"data: ok\n\n")),
                Err(StubErr(format!(
                    "connection reset while proxying key {secret} during stream"
                ))),
            ]),
        };

        let mut stream = Box::pin(spawn_sse_byte_stream(
            stub,
            StreamTimeoutConfig::default(),
            CancelSource::new().token(),
            Some(SecretString::new(secret)),
            NoopDecoder,
            map_stub_err,
        ));

        let first = poll_fn(|cx| stream.as_mut().poll_next(cx)).await;
        assert!(matches!(
            first,
            Some(Ok(ModelStreamEvent::MessageStart { .. }))
        ));

        let second = poll_fn(|cx| stream.as_mut().poll_next(cx))
            .await
            .expect("必须收到传输错误");
        let err = second.expect_err("应为 Err");
        let text = format!("{err}");
        assert!(!text.contains(secret), "流传输错误泄漏活跃密钥：{text}");
        assert!(text.contains("[REDACTED]"));
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                recovery: ProviderRecoveryAction::TransientTransport,
                ..
            } if c == "transport_error"
        ));
    }
}
