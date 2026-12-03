//! 基于 `Mutex` 与 `Waker` 的挂起式审批代理 `ApprovalBroker`。
//!
//! 零 `unsafe`、零异步运行时依赖；在 `request_approval` 构造期即同步登记等待槽位，
//! 消除事件广播与首次 `poll` 之间的裁决丢失竞态；并在释放内部锁后再唤醒任务以杜绝重入死锁。

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use crate::cancel::{CancelFuture, CancelToken};
use crate::error::CoreError;
use crate::ir::{ApprovalDecision, ApprovalRequest};
use crate::spi::{ApprovalHandler, BoxFuture};

#[derive(Debug)]
struct PendingSlot {
    request: ApprovalRequest,
    decision: Option<ApprovalDecision>,
    waker: Option<Waker>,
}

#[derive(Debug, Default)]
struct BrokerState {
    next_ticket: u64,
    slots: BTreeMap<u64, PendingSlot>,
}

/// 在工具调用触发人工确认时挂起执行循环，待外部提交裁决或取消后原地恢复。
#[derive(Debug, Clone, Default)]
pub struct ApprovalBroker {
    shared: Arc<Mutex<BrokerState>>,
}

impl ApprovalBroker {
    /// 创建空的审批代理实例。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 按挂起先后顺序返回当前待审批请求快照。
    #[must_use]
    pub fn pending_requests(&self) -> Vec<ApprovalRequest> {
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .slots
            .values()
            .filter(|slot| slot.decision.is_none())
            .map(|slot| slot.request.clone())
            .collect()
    }

    /// 查询指定 `tool_use_id` 是否正处于待审批挂起状态。
    #[must_use]
    pub fn is_pending(&self, tool_use_id: &str) -> bool {
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .slots
            .values()
            .any(|slot| slot.decision.is_none() && slot.request.tool_use_id == tool_use_id)
    }

    /// 按 `(session_id, tool_use_id)` 复合键读取当前待审批请求快照，避免多会话并发复用短 ID 误命中。
    #[must_use]
    pub fn pending_request_for(
        &self,
        session_id: &str,
        tool_use_id: &str,
    ) -> Option<ApprovalRequest> {
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .slots
            .values()
            .find(|slot| {
                slot.decision.is_none()
                    && slot.request.session_id == session_id
                    && slot.request.tool_use_id == tool_use_id
            })
            .map(|slot| slot.request.clone())
    }

    /// 按 `(session_id, tool_use_id)` 复合键查询目标是否正处于待审批挂起状态。
    #[must_use]
    pub fn is_pending_for(&self, session_id: &str, tool_use_id: &str) -> bool {
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.slots.values().any(|slot| {
            slot.decision.is_none()
                && slot.request.session_id == session_id
                && slot.request.tool_use_id == tool_use_id
        })
    }

    /// 为指定 `tool_use_id` 提交审批裁决并唤醒挂起任务；未命中或已处理时返回 `false`。
    pub fn resolve(&self, tool_use_id: &str, decision: ApprovalDecision) -> bool {
        let mut wake_target = None;
        let mut matched = false;
        {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(slot) = guard
                .slots
                .values_mut()
                .find(|slot| slot.decision.is_none() && slot.request.tool_use_id == tool_use_id)
            {
                slot.decision = Some(decision);
                wake_target = slot.waker.take();
                matched = true;
            }
        }
        // 在锁外唤醒，防止自定义 Waker 回调查询 pending_requests() 或 drop future 时重入死锁。
        if let Some(waker) = wake_target {
            waker.wake();
        }
        matched
    }

    /// 按 `(session_id, tool_use_id)` 复合键提交审批裁决并唤醒挂起任务；未命中或已处理时返回 `false`。
    pub fn resolve_for(
        &self,
        session_id: &str,
        tool_use_id: &str,
        decision: ApprovalDecision,
    ) -> bool {
        let mut wake_target = None;
        let mut matched = false;
        {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(slot) = guard.slots.values_mut().find(|slot| {
                slot.decision.is_none()
                    && slot.request.session_id == session_id
                    && slot.request.tool_use_id == tool_use_id
            }) {
                slot.decision = Some(decision);
                wake_target = slot.waker.take();
                matched = true;
            }
        }
        // 在锁外唤醒，防止自定义 Waker 回调查询 pending_requests() 或 drop future 时重入死锁。
        if let Some(waker) = wake_target {
            waker.wake();
        }
        matched
    }
}

impl ApprovalHandler for ApprovalBroker {
    fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>> {
        // 构造 Future 时即同步注册槽位，保证调用方先建 Future 再发 ApprovalRequested 事件时，
        // 同步或跨线程立即调用 resolve() 绝不会落空；若未轮询即被丢弃，由 Drop 回收槽位。
        let ticket = if cancel.is_cancelled() {
            None
        } else {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let ticket = guard.next_ticket;
            guard.next_ticket = guard.next_ticket.wrapping_add(1);
            guard.slots.insert(
                ticket,
                PendingSlot {
                    request: req,
                    decision: None,
                    waker: None,
                },
            );
            Some(ticket)
        };
        Box::pin(ApprovalWaitFuture {
            shared: Arc::clone(&self.shared),
            ticket,
            cancel_fut: cancel.cancelled(),
        })
    }
}

#[derive(Debug)]
struct ApprovalWaitFuture {
    shared: Arc<Mutex<BrokerState>>,
    ticket: Option<u64>,
    cancel_fut: CancelFuture,
}

impl ApprovalWaitFuture {
    fn cleanup_slot(&mut self) {
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        let mut guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.slots.remove(&ticket);
    }
}

impl Future for ApprovalWaitFuture {
    type Output = Result<ApprovalDecision, CoreError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        // 先轮询取消信号并登记取消 Waker，确保任意时刻取消都能立即唤醒且无丢失窗口。
        if Pin::new(&mut this.cancel_fut).poll(cx).is_ready() {
            this.cleanup_slot();
            return Poll::Ready(Err(CoreError::Cancelled));
        }

        let Some(ticket) = this.ticket else {
            return Poll::Ready(Err(CoreError::Internal {
                message: "审批等待 Future 在完成后被重复轮询".into(),
            }));
        };

        let mut guard = this
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(slot) = guard.slots.get_mut(&ticket) else {
            this.ticket = None;
            return Poll::Ready(Err(CoreError::Internal {
                message: "审批等待槽位意外缺失".into(),
            }));
        };
        if let Some(decision) = slot.decision.take() {
            guard.slots.remove(&ticket);
            this.ticket = None;
            return Poll::Ready(Ok(decision));
        }
        let needs_replace = slot
            .waker
            .as_ref()
            .is_none_or(|existing| !existing.will_wake(cx.waker()));
        if needs_replace {
            slot.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }
}

impl Drop for ApprovalWaitFuture {
    fn drop(&mut self) {
        self.cleanup_slot();
    }
}
