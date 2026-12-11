//! 工具执行期的非阻塞进度队列与句柄：增量输出（ADR-0015）与终端绑定通知（ADR-0026）。

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;

use crate::ir::ToolOutputDelta;

/// 单次工具调用中排队未发出的增量文本上限（256 KiB），超过后新增量直接丢弃（ADR-0015 第 2 节）。
const MAX_QUEUED_DELTA_BYTES: usize = 256 * 1024;
const MAX_QUEUED_TERMINAL_BINDS: usize = 16;

/// 工具执行期经 [`ToolProgress`] 排队上报的有序进度信号。
#[derive(Debug)]
pub(crate) enum ProgressSignal {
    Delta(ToolOutputDelta),
    TerminalBound(String),
}

/// 运行时与 `ToolProgress` 共享的单次调用进度队列。
#[derive(Debug, Default)]
pub(crate) struct ProgressQueue {
    items: Vec<ProgressSignal>,
    queued_bytes: usize,
    queued_binds: usize,
    /// 工具已返回或调用已取消：此后 `emit`/`bind_terminal` 为空操作。
    closed: bool,
    waker: Option<Waker>,
}

impl ProgressQueue {
    /// 入队并合并相邻同通道增量；返回需在锁外唤醒的 `Waker`。
    /// 队列未发出字节严格不超过 `MAX_QUEUED_DELTA_BYTES`（即便单条增量本身超限也会按 UTF-8 字符边界截断并锁死上限，防止后续小增量乱序插入）。
    fn push(&mut self, mut delta: ToolOutputDelta) -> Option<Waker> {
        if self.closed || delta.text.is_empty() || self.queued_bytes >= MAX_QUEUED_DELTA_BYTES {
            return None;
        }
        let remaining = MAX_QUEUED_DELTA_BYTES - self.queued_bytes;
        if delta.text.len() > remaining {
            let cut = floor_char_boundary(&delta.text, remaining);
            self.queued_bytes = MAX_QUEUED_DELTA_BYTES;
            if cut == 0 {
                return None;
            }
            delta.text.truncate(cut);
        } else {
            self.queued_bytes += delta.text.len();
        }
        match self.items.last_mut() {
            Some(ProgressSignal::Delta(last)) if last.channel == delta.channel => {
                last.text.push_str(&delta.text);
            }
            _ => self.items.push(ProgressSignal::Delta(delta)),
        }
        self.waker.take()
    }

    fn push_terminal_bound(&mut self, terminal_id: String) -> Option<Waker> {
        if self.closed
            || terminal_id.trim().is_empty()
            || self.queued_binds >= MAX_QUEUED_TERMINAL_BINDS
        {
            return None;
        }
        self.queued_binds += 1;
        self.items.push(ProgressSignal::TerminalBound(terminal_id));
        self.waker.take()
    }

    /// 取出全部排队信号；队列为空时在同一临界区内登记 `Waker`，避免与跨线程上报之间丢唤醒。
    pub(crate) fn take_or_register(&mut self, waker: &Waker) -> Vec<ProgressSignal> {
        if self.items.is_empty() {
            match &self.waker {
                Some(existing) if existing.will_wake(waker) => {}
                _ => self.waker = Some(waker.clone()),
            }
            return Vec::new();
        }
        self.queued_bytes = 0;
        self.queued_binds = 0;
        std::mem::take(&mut self.items)
    }

    /// 工具已返回：拒绝后续上报，保留已排队信号供排空。
    pub(crate) fn close(&mut self) {
        self.closed = true;
    }

    /// 调用被取消或驱动被丢弃：拒绝后续上报并丢弃未发出的信号。
    pub(crate) fn close_and_clear(&mut self) {
        self.closed = true;
        self.items.clear();
        self.queued_bytes = 0;
        self.queued_binds = 0;
        self.waker = None;
    }
}

/// 锁中毒时继续使用内部数据：队列只含纯数据，`emit` 不得因其他线程 panic 而 panic。
pub(crate) fn lock_queue(queue: &Mutex<ProgressQueue>) -> MutexGuard<'_, ProgressQueue> {
    crate::sync::lock_unpoisoned(queue)
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[derive(Clone)]
enum ProgressSink {
    Queue(Arc<Mutex<ProgressQueue>>),
    Callback {
        on_delta: Arc<dyn Fn(ToolOutputDelta) + Send + Sync>,
        on_bind: Option<Arc<dyn Fn(String) + Send + Sync>>,
    },
}

/// 工具执行期的非阻塞增量输出与终端绑定句柄（ADR-0015 第 1 节、ADR-0026 第 4 节）。
///
/// `emit` 与 `bind_terminal` 同步、不阻塞、不返回错误；`execute` 返回或调用被取消之后调用为空操作。
#[derive(Clone)]
pub struct ToolProgress {
    sink: Option<ProgressSink>,
}

impl ToolProgress {
    /// 不连接任何消费者的句柄，供工具单测与直接调用 `execute` 的地方使用。
    #[must_use]
    pub fn noop() -> Self {
        Self { sink: None }
    }

    /// 把每个增量直接交给回调，不经过队列；供工具 crate 测试记录增量内容与到达时间。
    #[must_use]
    pub fn from_fn(f: impl Fn(ToolOutputDelta) + Send + Sync + 'static) -> Self {
        Self {
            sink: Some(ProgressSink::Callback {
                on_delta: Arc::new(f),
                on_bind: None,
            }),
        }
    }

    /// 同时把增量输出与终端绑定事件交给回调，供工具 crate 测试验证 `emit` 与 `bind_terminal`。
    #[must_use]
    pub fn from_callbacks(
        on_delta: impl Fn(ToolOutputDelta) + Send + Sync + 'static,
        on_bind: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        Self {
            sink: Some(ProgressSink::Callback {
                on_delta: Arc::new(on_delta),
                on_bind: Some(Arc::new(on_bind)),
            }),
        }
    }

    pub(crate) fn from_queue(queue: Arc<Mutex<ProgressQueue>>) -> Self {
        Self {
            sink: Some(ProgressSink::Queue(queue)),
        }
    }

    /// 上报一段增量输出。
    pub fn emit(&self, delta: ToolOutputDelta) {
        match &self.sink {
            None => {}
            Some(ProgressSink::Callback { on_delta, .. }) => on_delta(delta),
            Some(ProgressSink::Queue(queue)) => {
                // 锁内入队并取出 Waker，出锁后再唤醒，避免被唤醒方立即争用同一把锁。
                let waker = lock_queue(queue).push(delta);
                if let Some(waker) = waker {
                    waker.wake();
                }
            }
        }
    }

    /// 上报当前工具调用已绑定到的托管 PTY `terminal_id`，供前端实时关联时间轴卡片（ADR-0026 第 4 节）。
    pub fn bind_terminal(&self, terminal_id: impl Into<String>) {
        let id = terminal_id.into();
        if id.trim().is_empty() {
            return;
        }
        match &self.sink {
            None => {}
            Some(ProgressSink::Callback {
                on_bind: Some(on_bind),
                ..
            }) => on_bind(id),
            Some(ProgressSink::Callback { on_bind: None, .. }) => {}
            Some(ProgressSink::Queue(queue)) => {
                let waker = lock_queue(queue).push_terminal_bound(id);
                if let Some(waker) = waker {
                    waker.wake();
                }
            }
        }
    }
}

impl fmt::Debug for ToolProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.sink {
            None => "noop",
            Some(ProgressSink::Queue(_)) => "queue",
            Some(ProgressSink::Callback { .. }) => "callback",
        };
        f.debug_struct("ToolProgress").field("sink", &kind).finish()
    }
}
