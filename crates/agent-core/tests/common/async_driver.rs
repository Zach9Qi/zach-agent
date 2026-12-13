//! 零外部运行时的纯 `std::task::Wake` 异步测试驱动夹具。

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

pub struct CountingWake {
    wakes: AtomicUsize,
}

impl CountingWake {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            wakes: AtomicUsize::new(0),
        })
    }

    pub fn count(&self) -> usize {
        self.wakes.load(Ordering::SeqCst)
    }
}

impl Wake for CountingWake {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct ThreadUnparkWake {
    pub thread: thread::Thread,
}

impl Wake for ThreadUnparkWake {
    fn wake(self: Arc<Self>) {
        self.thread.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.thread.unpark();
    }
}

/// 在给定超时内同步轮询驱动 Future 至就绪；仅用于内存就绪或靠线程 `unpark` 唤醒的场景。
pub fn block_on_with_timeout<F: Future>(fut: F, timeout: Duration) -> F::Output {
    let mut fut = Box::pin(fut);
    let wake = Arc::new(ThreadUnparkWake {
        thread: thread::current(),
    });
    let waker = Waker::from(wake);
    let mut cx = TaskContext::from_waker(&waker);
    let deadline = Instant::now() + timeout;

    loop {
        if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
            return value;
        }
        let now = Instant::now();
        assert!(now < deadline, "等待 Future 就绪超时（可能丢失唤醒或死锁）");
        thread::park_timeout(deadline - now);
    }
}

/// 默认 3 秒超时的同步轮询辅助。
pub fn block_on_timeout<F: Future>(fut: F) -> F::Output {
    block_on_with_timeout(fut, Duration::from_secs(3))
}
