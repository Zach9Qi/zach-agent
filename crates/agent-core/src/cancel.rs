//! 零运行时依赖的协作式取消原语。
//!
//! 基于 `AtomicBool` 与 `Mutex` 槽位表实现，不引入任何 `unsafe` 代码或异步运行时。

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[derive(Debug, Default)]
struct WaiterSlab {
    entries: Vec<Option<Waker>>,
    free_slots: Vec<usize>,
}

impl WaiterSlab {
    fn insert(&mut self, waker: Waker) -> usize {
        if let Some(idx) = self.free_slots.pop()
            && let Some(slot) = self.entries.get_mut(idx)
        {
            *slot = Some(waker);
            return idx;
        }
        let idx = self.entries.len();
        self.entries.push(Some(waker));
        idx
    }

    fn remove(&mut self, idx: usize) {
        if let Some(slot) = self.entries.get_mut(idx)
            && slot.take().is_some()
        {
            self.free_slots.push(idx);
        }
    }
}

#[derive(Debug, Default)]
struct Shared {
    cancelled: AtomicBool,
    waiters: Mutex<WaiterSlab>,
}

/// 取消信号发起端，与一个或多个 `CancelToken` 共享取消状态。
#[derive(Debug, Clone, Default)]
pub struct CancelSource {
    shared: Arc<Shared>,
}

impl CancelSource {
    /// 创建未取消的 `CancelSource`。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 派生只读观察端 `CancelToken`。
    #[must_use]
    pub fn token(&self) -> CancelToken {
        CancelToken {
            shared: Arc::clone(&self.shared),
        }
    }

    /// 触发取消并唤醒全部已挂起的等待者（幂等）。
    pub fn cancel(&self) {
        if self.shared.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        let wakers: Vec<Waker> = {
            let mut guard = self
                .shared
                .waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.free_slots.clear();
            std::mem::take(&mut guard.entries)
                .into_iter()
                .flatten()
                .collect()
        };
        // 在锁外逐个唤醒，防止自定义 `Wake` 同步回查或 drop `CancelFuture` 引发重入死锁。
        for waker in wakers {
            waker.wake();
        }
    }

    /// 查询是否已经触发取消。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.shared.cancelled.load(Ordering::Acquire)
    }
}

/// 取消信号观察端，可克隆后分发给模型流、工具与审批等待。
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    shared: Arc<Shared>,
}

impl CancelToken {
    /// 查询是否已经触发取消。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.shared.cancelled.load(Ordering::Acquire)
    }

    /// 返回在取消触发时就绪的 `Future`。
    #[must_use]
    pub fn cancelled(&self) -> CancelFuture {
        CancelFuture {
            shared: Arc::clone(&self.shared),
            slot: None,
        }
    }

    /// 返回内部等待槽位表长度，用于验证高频创建/丢弃不发生槽位泄漏。
    #[must_use]
    pub fn waiter_slots(&self) -> usize {
        let guard = self
            .shared
            .waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.entries.len()
    }
}

/// 等待 `CancelToken` 触发的 `Future`。
#[derive(Debug)]
pub struct CancelFuture {
    shared: Arc<Shared>,
    slot: Option<usize>,
}

impl Future for CancelFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.shared.cancelled.load(Ordering::Acquire) {
            this.slot = None;
            return Poll::Ready(());
        }

        let mut guard = this
            .shared
            .waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 持锁后二次复查：与 `cancel()` 的 `swap(true)` + 锁内取走 Waker 互斥，杜绝丢失唤醒。
        if this.shared.cancelled.load(Ordering::Acquire) {
            if let Some(idx) = this.slot.take() {
                guard.remove(idx);
            }
            return Poll::Ready(());
        }

        match this.slot {
            Some(idx) => {
                if let Some(entry) = guard.entries.get_mut(idx) {
                    let needs_replace = entry
                        .as_ref()
                        .is_none_or(|existing| !existing.will_wake(cx.waker()));
                    if needs_replace {
                        *entry = Some(cx.waker().clone());
                    }
                } else {
                    this.slot = Some(guard.insert(cx.waker().clone()));
                }
            }
            None => {
                this.slot = Some(guard.insert(cx.waker().clone()));
            }
        }
        Poll::Pending
    }
}

impl Drop for CancelFuture {
    fn drop(&mut self) {
        let Some(idx) = self.slot.take() else {
            return;
        };
        if self.shared.cancelled.load(Ordering::Acquire) {
            return;
        }
        let mut guard = self
            .shared
            .waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(idx);
    }
}
