//! 一次性 PTY 运行时句柄、前置启动槽位与 RAII 清理守卫。

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use agent_core::{ignore_cleanup_err, lock_unpoisoned};
use portable_pty::MasterPty;

use crate::process::PtyProcessHandle;
use crate::screen::{DEFAULT_SCROLLBACK_ROWS, VirtualScreen};

pub(super) struct EphemeralRuntime {
    pub(super) screen: Mutex<VirtualScreen>,
    pub(super) writer: Mutex<Option<Box<dyn Write + Send>>>,
    pub(super) master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    pub(super) process: Mutex<Option<PtyProcessHandle>>,
    pub(super) closing: AtomicBool,
    pub(super) threads: Mutex<Vec<JoinHandle<()>>>,
}

impl EphemeralRuntime {
    pub(super) fn close_handles(&self) {
        let writer = lock_unpoisoned(&self.writer).take();
        drop(writer);
        let master = lock_unpoisoned(&self.master).take();
        drop(master);
    }

    pub(super) fn terminate_and_close_blocking(&self, immediate: bool) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(mut proc_handle) = lock_unpoisoned(&self.process).take() {
            proc_handle.terminate_tree_in_blocking_context(immediate);
        }
        self.close_handles();
    }

    pub(super) fn take_threads(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut *lock_unpoisoned(&self.threads))
    }

    pub(super) fn snapshot_dual(&self) -> (String, String) {
        let mut screen = lock_unpoisoned(&self.screen);
        let captured = screen.read_sanitized_dual_full_plain(Some(DEFAULT_SCROLLBACK_ROWS));
        (captured.plain, captured.display_ansi)
    }

    pub(super) fn write_dsr_replies(&self, replies: &[Vec<u8>]) {
        if replies.is_empty() {
            return;
        }
        let mut guard = lock_unpoisoned(&self.writer);
        if let Some(writer) = guard.as_mut() {
            for reply in replies {
                ignore_cleanup_err(writer.write_all(reply));
            }
            ignore_cleanup_err(writer.flush());
        }
    }
}

/// 前置跨线程启动槽位：在 `spawn_blocking` 启动之前即由 [`EphemeralPtyGuard`] 持有。
/// 无论 Future 在 `spawn_blocking` 启动前、`spawn_command` 期间还是注册完成后被 Drop/abort，
/// 均通过单一互斥锁建立全序关系，保证运行时必由调用方或启动线程原子终止并回收全部线程，杜绝启动窗口泄漏。
pub(super) struct SpawnSlot {
    state: Mutex<SpawnSlotState>,
}

struct SpawnSlotState {
    aborted: bool,
    runtime: Option<Arc<EphemeralRuntime>>,
}

impl SpawnSlot {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(SpawnSlotState {
                aborted: false,
                runtime: None,
            }),
        }
    }

    pub(super) fn is_aborted(&self) -> bool {
        lock_unpoisoned(&self.state).aborted
    }

    /// 启动线程完成构造后登记运行时；若外层守卫已提前 Drop，立即返回 `Err(rt)` 交由启动线程原地强杀并回收。
    pub(super) fn install_or_abort(
        &self,
        rt: Arc<EphemeralRuntime>,
    ) -> Result<(), Arc<EphemeralRuntime>> {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.aborted {
            return Err(rt);
        }
        guard.runtime = Some(rt);
        Ok(())
    }

    /// 标记中止并原子取出已登记的运行时（幂等，至多返回一次 `Some`）。
    pub(super) fn abort_and_take(&self) -> Option<Arc<EphemeralRuntime>> {
        let mut guard = lock_unpoisoned(&self.state);
        guard.aborted = true;
        guard.runtime.take()
    }
}

/// RAII 一次性 PTY 清理守卫：在调用 `spawn_blocking` 之前即创建并持有 [`SpawnSlot`]，
/// 确保 Future 无论正常返回、超时、取消还是在任意启动/执行阶段被外层 `abort()` 直接 `Drop`，
/// 均必终止整棵进程树、释放 ConPTY 句柄并回收后台 IO 线程。
pub(super) struct EphemeralPtyGuard {
    slot: Arc<SpawnSlot>,
}

impl EphemeralPtyGuard {
    pub(super) fn new(slot: Arc<SpawnSlot>) -> Self {
        Self { slot }
    }

    /// 正常退出或超时/取消后的异步收尾：在阻塞线程池里彻底清扫残留孙进程、关柄并 `join` 全部线程。
    pub(super) async fn finalize_blocking(&mut self, immediate: bool) {
        let Some(rt) = self.slot.abort_and_take() else {
            return;
        };
        ignore_cleanup_err(
            tokio::task::spawn_blocking(move || {
                rt.terminate_and_close_blocking(immediate);
                for handle in rt.take_threads() {
                    ignore_cleanup_err(handle.join());
                }
            })
            .await,
        );
    }
}

impl Drop for EphemeralPtyGuard {
    fn drop(&mut self) {
        let Some(rt) = self.slot.abort_and_take() else {
            return;
        };
        rt.closing.store(true, Ordering::SeqCst);
        let defer_proc = {
            let mut guard = lock_unpoisoned(&rt.process);
            match guard.as_ref() {
                Some(handle) if handle.needs_blocking_fallback() => true,
                Some(_) => {
                    if let Some(mut handle) = guard.take() {
                        handle.terminate_tree_immediate();
                    }
                    false
                }
                None => false,
            }
        };
        let threads = rt.take_threads();
        if threads.is_empty() && !defer_proc {
            rt.close_handles();
            return;
        }
        // 将兜底 taskkill、ConPTY 关柄与线程 join 串行移交独立回收线程：
        // 既避免 Drop 阻塞异步工作线程，又保证兜底 taskkill 先于 ClosePseudoConsole 执行不发生竞态。
        let rt_reaper = Arc::clone(&rt);
        if thread::Builder::new()
            .name("pty-reaper".into())
            .spawn(move || {
                if defer_proc && let Some(mut handle) = lock_unpoisoned(&rt_reaper.process).take() {
                    handle.terminate_tree();
                }
                rt_reaper.close_handles();
                for handle in threads {
                    ignore_cleanup_err(handle.join());
                }
            })
            .is_err()
        {
            if defer_proc && let Some(mut handle) = lock_unpoisoned(&rt.process).take() {
                handle.terminate_tree_immediate();
            }
            rt.close_handles();
        }
    }
}
