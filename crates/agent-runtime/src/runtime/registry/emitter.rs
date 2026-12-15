//! 运行期事件流信封发送器与后台运行终态 RAII 守卫。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::{ignore_cleanup_err, now_unix_ms};

use crate::dto::{
    ChatStreamEnvelope, ChatStreamEvent, IpcError, IpcErrorCode, RunFinishedOutcomeDto,
    TokenUsageDto,
};

use super::super::StreamSink;
use super::RunRegistry;

pub(in crate::runtime) struct StreamEmitter {
    session_id: String,
    run_id: String,
    seq: AtomicU64,
    sink: Arc<dyn StreamSink>,
}

impl StreamEmitter {
    pub(in crate::runtime) fn new(
        session_id: String,
        run_id: String,
        sink: Arc<dyn StreamSink>,
    ) -> Self {
        Self {
            session_id,
            run_id,
            seq: AtomicU64::new(0),
            sink,
        }
    }

    pub(in crate::runtime) fn emit(&self, event: ChatStreamEvent) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let envelope = ChatStreamEnvelope {
            session_id: self.session_id.clone(),
            run_id: self.run_id.clone(),
            seq,
            event,
        };
        // 接收端关闭或通道失败时静默忽略以免后台任务 panic。
        ignore_cleanup_err(self.sink.send(envelope));
    }
}

/// 后台运行终态 RAII 守卫。
///
/// 不变量：
/// 1. 无论正常完成、取消、`MaxStepsExceeded`、受控失败，还是 panic / abort 意外退出，
///    必然先调用 `RunRegistry::release` 释放会话槽位（连同审批串行锁），再向 [`StreamSink`] 发送唯一 1 次 `run_finished`。
/// 2. 一旦正常调用 `finish`，`Drop` 不会重复释放或重复发送终态。
pub(in crate::runtime) struct RunTerminalGuard {
    runs: Arc<RunRegistry>,
    session_id: String,
    run_id: String,
    emitter: Arc<StreamEmitter>,
    finished: bool,
}

impl RunTerminalGuard {
    pub(in crate::runtime) fn new(
        runs: Arc<RunRegistry>,
        session_id: String,
        run_id: String,
        emitter: Arc<StreamEmitter>,
    ) -> Self {
        Self {
            runs,
            session_id,
            run_id,
            emitter,
            finished: false,
        }
    }

    pub(in crate::runtime) fn finish(
        mut self,
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        finished_at_ms: i64,
        error: Option<IpcError>,
    ) {
        self.finished = true;
        self.runs.release(&self.session_id, &self.run_id);
        self.emitter.emit(ChatStreamEvent::RunFinished {
            outcome,
            usage,
            finished_at_ms,
            error,
        });
    }
}

impl Drop for RunTerminalGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.runs.release(&self.session_id, &self.run_id);
        self.emitter.emit(ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            usage: TokenUsageDto::default(),
            finished_at_ms: now_unix_ms(),
            error: Some(IpcError {
                code: IpcErrorCode::InternalError,
                message: "后台对话任务异常中止".to_owned(),
                retryable: false,
            }),
        });
    }
}
