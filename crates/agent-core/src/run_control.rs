//! 纯 `std` 的运行控制原语 `RunControl` / `RunControlToken`（ADR-0034 第 3、6 节）。
//!
//! 统一承载取消信号（`CancelSource`/`CancelToken`）与分代重试等待跳过信号（`skip_retry_wait`），
//! 通过 RAII 守卫 [`RetryWaitGuard`] 与单调递增代号避免跳过信号跨重试轮次泄漏。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use crate::cancel::{CancelFuture, CancelSource, CancelToken};
use crate::sync::lock_unpoisoned;

#[derive(Debug, Default)]
struct SkipWaitState {
    active_generation: Option<u64>,
    skipped_generation: Option<u64>,
    next_generation: u64,
    waiters: Vec<Option<(u64, Waker)>>,
    free_slots: Vec<usize>,
}

impl SkipWaitState {
    fn insert_waiter(&mut self, generation: u64, waker: Waker) -> usize {
        while let Some(idx) = self.free_slots.pop() {
            if let Some(slot) = self.waiters.get_mut(idx)
                && slot.is_none()
            {
                *slot = Some((generation, waker));
                return idx;
            }
        }
        let idx = self.waiters.len();
        self.waiters.push(Some((generation, waker)));
        idx
    }

    fn remove_waiter(&mut self, idx: usize, generation: u64) {
        if let Some(slot) = self.waiters.get_mut(idx)
            && slot
                .as_ref()
                .is_some_and(|(entry_gen, _)| *entry_gen == generation)
        {
            *slot = None;
            self.free_slots.push(idx);
        }
    }

    fn take_waiters_for_generation(&mut self, generation: u64) -> Vec<Waker> {
        let mut woken = Vec::new();
        for (idx, slot) in self.waiters.iter_mut().enumerate() {
            let matches_gen = slot
                .as_ref()
                .is_some_and(|(entry_gen, _)| *entry_gen == generation);
            if matches_gen && let Some((_, waker)) = slot.take() {
                self.free_slots.push(idx);
                woken.push(waker);
            }
        }
        woken
    }

    fn clear_waiters_for_generation(&mut self, generation: u64) {
        for (idx, slot) in self.waiters.iter_mut().enumerate() {
            if slot
                .as_ref()
                .is_some_and(|(entry_gen, _)| *entry_gen == generation)
            {
                *slot = None;
                self.free_slots.push(idx);
            }
        }
    }
}

#[derive(Debug, Default)]
struct SkipWaitShared {
    state: Mutex<SkipWaitState>,
}

/// 单轮运行的控制发起端，统一承载 `cancel` 与分代 `skip_retry_wait`。
#[derive(Debug, Clone)]
pub struct RunControl {
    cancel: CancelSource,
    skip: Arc<SkipWaitShared>,
}

impl Default for RunControl {
    fn default() -> Self {
        Self::new()
    }
}

impl RunControl {
    /// 创建全新的运行控制句柄。
    #[must_use]
    pub fn new() -> Self {
        Self::from_cancel_source(CancelSource::new())
    }

    /// 基于已有 `CancelSource` 构造运行控制句柄（便于与既有取消链路平滑衔接）。
    #[must_use]
    pub fn from_cancel_source(cancel: CancelSource) -> Self {
        Self {
            cancel,
            skip: Arc::new(SkipWaitShared::default()),
        }
    }

    /// 派生供 `AgentRuntime::run_turn_with_control` 消费的只读观察端。
    #[must_use]
    pub fn token(&self) -> RunControlToken {
        RunControlToken {
            cancel: self.cancel.token(),
            skip: Some(Arc::clone(&self.skip)),
        }
    }

    /// 派生底层只读取消观察端。
    #[must_use]
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.token()
    }

    /// 触发取消并唤醒全部挂起的流、工具、审批与退避等待者（幂等）。
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// 查询是否已经触发取消。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// 查询当前是否正处于活跃的重试退避等待期。
    #[must_use]
    pub fn is_waiting_retry(&self) -> bool {
        let guard = lock_unpoisoned(&self.skip.state);
        guard.active_generation.is_some()
    }

    /// 跳过当前活跃轮次的重试退避等待并立即唤醒重试循环。
    ///
    /// - 仅当存在活跃重试等待且该代尚未被跳过时生效并返回 `true`；
    /// - 非等待期或同代重复调用返回 `false`，绝不把信号泄漏给后续重试轮次。
    pub fn skip_retry_wait(&self) -> bool {
        let wakers = {
            let mut guard = lock_unpoisoned(&self.skip.state);
            let Some(generation) = guard.active_generation else {
                return false;
            };
            if guard.skipped_generation == Some(generation) {
                return false;
            }
            guard.skipped_generation = Some(generation);
            guard.take_waiters_for_generation(generation)
        };
        for waker in wakers {
            waker.wake();
        }
        true
    }
}

/// 传给执行循环的控制观察端，兼容纯 `CancelToken` 无跳过通道的降级构造。
#[derive(Debug, Clone, Default)]
pub struct RunControlToken {
    cancel: CancelToken,
    skip: Option<Arc<SkipWaitShared>>,
}

impl RunControlToken {
    /// 由纯 `CancelToken` 构造无跳过信号通道的控制观察端。
    #[must_use]
    pub fn from_cancel(cancel: CancelToken) -> Self {
        Self { cancel, skip: None }
    }

    /// 返回底层 `CancelToken` 引用。
    #[must_use]
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// 查询是否已经触发取消。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// 返回在取消触发时就绪的 `Future`。
    #[must_use]
    pub fn cancelled(&self) -> CancelFuture {
        self.cancel.cancelled()
    }

    /// 进入新一轮分代重试退避等待，返回在离开本轮等待时自动清理活跃代号的 RAII 守卫。
    #[must_use]
    pub fn begin_retry_wait(&self) -> RetryWaitGuard {
        let inner = self.skip.as_ref().map(|shared| {
            let mut guard = lock_unpoisoned(&shared.state);
            let generation = guard.next_generation.wrapping_add(1).max(1);
            guard.next_generation = generation;
            if let Some(prev) = guard.active_generation.replace(generation) {
                guard.clear_waiters_for_generation(prev);
            }
            if guard.skipped_generation == Some(generation) {
                guard.skipped_generation = None;
            }
            (Arc::clone(shared), generation)
        });
        RetryWaitGuard { inner }
    }
}

impl From<CancelToken> for RunControlToken {
    fn from(cancel: CancelToken) -> Self {
        Self::from_cancel(cancel)
    }
}

/// 单次重试退避等待的分代 RAII 守卫；Drop 时撤销当前活跃代号并清理残留等待槽位。
#[derive(Debug)]
pub struct RetryWaitGuard {
    inner: Option<(Arc<SkipWaitShared>, u64)>,
}

impl RetryWaitGuard {
    /// 返回仅在当前代收到 `skip_retry_wait()` 时就绪的 `Future`。
    #[must_use]
    pub fn skipped(&self) -> SkipWaitFuture {
        SkipWaitFuture {
            inner: self
                .inner
                .as_ref()
                .map(|(shared, generation)| (Arc::clone(shared), *generation)),
            slot: None,
        }
    }
}

impl Drop for RetryWaitGuard {
    fn drop(&mut self) {
        let Some((shared, generation)) = self.inner.take() else {
            return;
        };
        let mut guard = lock_unpoisoned(&shared.state);
        if guard.active_generation == Some(generation) {
            guard.active_generation = None;
        }
        guard.clear_waiters_for_generation(generation);
    }
}

/// 等待当前代 `skip_retry_wait()` 触发的 `Future`。
#[derive(Debug)]
pub struct SkipWaitFuture {
    inner: Option<(Arc<SkipWaitShared>, u64)>,
    slot: Option<usize>,
}

impl Future for SkipWaitFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let Some((shared, generation)) = this.inner.as_ref() else {
            return Poll::Pending;
        };
        let mut guard = lock_unpoisoned(&shared.state);
        if guard.skipped_generation == Some(*generation) {
            if let Some(idx) = this.slot.take() {
                guard.remove_waiter(idx, *generation);
            }
            return Poll::Ready(());
        }
        if guard.active_generation != Some(*generation) {
            if let Some(idx) = this.slot.take() {
                guard.remove_waiter(idx, *generation);
            }
            return Poll::Pending;
        }
        match this.slot {
            Some(idx) => {
                let updated_in_place = if let Some(Some((entry_gen, existing))) =
                    guard.waiters.get_mut(idx)
                    && *entry_gen == *generation
                {
                    if !existing.will_wake(cx.waker()) {
                        *existing = cx.waker().clone();
                    }
                    true
                } else {
                    false
                };
                if !updated_in_place {
                    this.slot = Some(guard.insert_waiter(*generation, cx.waker().clone()));
                }
            }
            None => {
                this.slot = Some(guard.insert_waiter(*generation, cx.waker().clone()));
            }
        }
        Poll::Pending
    }
}

impl Drop for SkipWaitFuture {
    fn drop(&mut self) {
        let Some(idx) = self.slot.take() else {
            return;
        };
        if let Some((shared, generation)) = self.inner.as_ref() {
            let mut guard = lock_unpoisoned(&shared.state);
            guard.remove_waiter(idx, *generation);
        }
    }
}
