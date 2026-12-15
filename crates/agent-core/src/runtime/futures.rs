//! 零运行时、零 `unsafe` 的取消竞速与工具流式进度驱动 Future 组合子。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use crate::cancel::{CancelFuture, CancelToken};
use crate::error::CoreError;
use crate::ir::{ModelStreamEvent, RetryResolution, ToolOutput, ToolOutputDelta};
use crate::run_control::{RetryWaitGuard, RunControlToken, SkipWaitFuture};
use crate::spi::{ModelStream, ProgressQueue, lock_queue};

/// 在零 `unsafe` 前提下将任意 `Unpin` 异步操作与 `CancelToken` 竞速，
/// 防止未自行轮询取消信号的流、工具或审批回调阻塞循环退出。
pub(super) fn race_cancel<F, T>(cancel: &CancelToken, inner: F) -> RaceCancel<F>
where
    F: Future<Output = Result<T, CoreError>> + Unpin,
{
    RaceCancel {
        cancel: cancel.cancelled(),
        inner,
    }
}

pub(super) struct RaceCancel<F> {
    cancel: CancelFuture,
    inner: F,
}

impl<F, T> Future for RaceCancel<F>
where
    F: Future<Output = Result<T, CoreError>> + Unpin,
{
    type Output = Result<T, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if Pin::new(&mut this.cancel).poll(cx).is_ready() {
            return Poll::Ready(Err(CoreError::Cancelled));
        }
        Pin::new(&mut this.inner).poll(cx)
    }
}

/// 驱动组合子单次推进的结果。
pub(super) enum DriveStep {
    /// 队列中取出的一批增量输出，由外层逐条发出后再继续推进。
    Deltas(Vec<ToolOutputDelta>),
    /// 工具已返回且队列已排空。
    Finished(Result<ToolOutput, CoreError>),
    /// 推进时发现取消。
    Cancelled,
}

/// 一次工具调用的最终走向。
pub(super) enum DriveOutcome {
    Finished(Result<ToolOutput, CoreError>),
    /// 被取消；`Some` 表示工具已返回、在排空阶段被取消时保存的结果。
    Cancelled(Option<Result<ToolOutput, CoreError>>),
}

/// 把工具 Future 与进度队列放在同一个手写 `poll` 里推进（ADR-0015 第 2 节）。
///
/// 工具 Future 在组合子内部持有、不随每轮重建；返回后结果保存在 `result` 里，此后只排空队列。
pub(super) struct ToolDrive<F> {
    cancel: CancelFuture,
    queue: Arc<Mutex<ProgressQueue>>,
    tool: Option<F>,
    result: Option<Result<ToolOutput, CoreError>>,
    returned_at: Option<Instant>,
}

impl<F> ToolDrive<F>
where
    F: Future<Output = Result<ToolOutput, CoreError>> + Unpin,
{
    pub(super) fn new(cancel: &CancelToken, queue: Arc<Mutex<ProgressQueue>>, tool: F) -> Self {
        Self {
            cancel: cancel.cancelled(),
            queue,
            tool: Some(tool),
            result: None,
            returned_at: None,
        }
    }

    pub(super) fn poll_step(&mut self, cx: &mut TaskContext<'_>) -> Poll<DriveStep> {
        if Pin::new(&mut self.cancel).poll(cx).is_ready() {
            return Poll::Ready(DriveStep::Cancelled);
        }
        if let Some(tool) = self.tool.as_mut()
            && let Poll::Ready(result) = Pin::new(tool).poll(cx)
        {
            self.tool = None;
            self.result = Some(result);
            self.returned_at = Some(Instant::now());
            lock_queue(&self.queue).close();
        }
        let batch = lock_queue(&self.queue).take_or_register(cx.waker());
        if !batch.is_empty() {
            return Poll::Ready(DriveStep::Deltas(batch));
        }
        match self.result.take() {
            Some(result) => Poll::Ready(DriveStep::Finished(result)),
            None => Poll::Pending,
        }
    }

    /// 取消：丢弃工具 Future（保留其 `Drop` 清理语义）与未发出的增量，返回已保存的结果。
    pub(super) fn abort(&mut self) -> DriveOutcome {
        self.tool = None;
        lock_queue(&self.queue).close_and_clear();
        DriveOutcome::Cancelled(self.result.take())
    }

    /// 工具执行耗时：已返回时截止到返回时刻，不含排空阶段的 Hook 耗时。
    pub(super) fn exec_elapsed(&self, started: Instant) -> Duration {
        self.returned_at.map_or_else(
            || started.elapsed(),
            |at| at.saturating_duration_since(started),
        )
    }
}

impl<F> Drop for ToolDrive<F> {
    fn drop(&mut self) {
        // 句柄可能被工具保存到返回之后，关闭队列使后续 `emit` 成为空操作。
        lock_queue(&self.queue).close_and_clear();
    }
}

pub(super) struct NextStreamEvent<'a> {
    pub(super) stream: &'a mut ModelStream,
}

impl Future for NextStreamEvent<'_> {
    type Output = Result<Option<ModelStreamEvent>, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        match this.stream.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => Poll::Ready(Ok(Some(event))),
            Poll::Ready(Some(Err(err))) => Poll::Ready(Err(err)),
            Poll::Ready(None) => Poll::Ready(Ok(None)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// 在零 `unsafe` 前提下同时竞速退避休眠、分代跳过等待与取消信号（优先响应取消，其次跳过等待）。
pub(super) fn race_retry_wait<F>(
    control: &RunControlToken,
    wait_guard: &RetryWaitGuard,
    sleep: F,
) -> RaceRetryWait<F>
where
    F: Future<Output = ()> + Unpin,
{
    RaceRetryWait {
        cancel: control.cancelled(),
        skip: wait_guard.skipped(),
        sleep,
    }
}

pub(super) struct RaceRetryWait<F> {
    cancel: CancelFuture,
    skip: SkipWaitFuture,
    sleep: F,
}

impl<F> Future for RaceRetryWait<F>
where
    F: Future<Output = ()> + Unpin,
{
    type Output = RetryResolution;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if Pin::new(&mut this.cancel).poll(cx).is_ready() {
            return Poll::Ready(RetryResolution::Cancelled);
        }
        if Pin::new(&mut this.skip).poll(cx).is_ready() {
            return Poll::Ready(RetryResolution::SkippedWait);
        }
        if Pin::new(&mut this.sleep).poll(cx).is_ready() {
            return Poll::Ready(RetryResolution::Triggered);
        }
        Poll::Pending
    }
}
