#![cfg(test)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::screen::VirtualScreen;

use super::guard::{EphemeralPtyGuard, EphemeralRuntime, SpawnSlot};

fn dummy_runtime() -> Arc<EphemeralRuntime> {
    Arc::new(EphemeralRuntime {
        screen: Mutex::new(VirtualScreen::new(80, 24)),
        writer: Mutex::new(None),
        master: Mutex::new(None),
        process: Mutex::new(None),
        closing: AtomicBool::new(false),
        threads: Mutex::new(Vec::new()),
    })
}

#[test]
fn spawn_slot_rejects_install_when_guard_dropped_during_spawn_window() {
    let slot = Arc::new(SpawnSlot::new());
    let guard = EphemeralPtyGuard::new(Arc::clone(&slot));
    assert!(!slot.is_aborted());

    // 模拟 Future 在 spawn_blocking 返回前直接被 Drop/abort
    drop(guard);
    assert!(slot.is_aborted());

    let rt = dummy_runtime();
    let rejected = slot
        .install_or_abort(Arc::clone(&rt))
        .expect_err("已中止的启动槽位必须拒绝登记并返回运行时供原地回收");
    assert!(Arc::ptr_eq(&rejected, &rt));
}

#[test]
fn spawn_slot_hands_installed_runtime_to_guard_drop_atomically() {
    let slot = Arc::new(SpawnSlot::new());
    let guard = EphemeralPtyGuard::new(Arc::clone(&slot));
    let rt = dummy_runtime();

    assert!(
        slot.install_or_abort(Arc::clone(&rt)).is_ok(),
        "未中止的槽位应成功登记运行时"
    );
    assert!(!rt.closing.load(Ordering::SeqCst));

    // 模拟 spawn_blocking 已安装运行时但 .await 尚未恢复时 Future 被 Drop
    drop(guard);
    assert!(
        rt.closing.load(Ordering::SeqCst),
        "Guard Drop 必须立即终止并关闭已登记的运行时"
    );
    assert!(
        slot.abort_and_take().is_none(),
        "运行时仅允许被原子取出一次"
    );
}
