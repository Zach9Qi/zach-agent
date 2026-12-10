//! 线程同步与最佳努力清理公共原语（G-12）。
//!
//! 将全仓散落的 `Mutex::lock().unwrap_or_else(|p| p.into_inner())` 与最佳努力资源清理收敛到
//! 唯一具名入口，便于安全审计，同时配合生产目标 `-D clippy::let_underscore_must_use` 杜绝静默吞错。

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// 获取互斥锁；若前任持有者在临界区内 panic 导致锁中毒，仍恢复内部守卫以保证取消、清理与状态收口不二次崩溃。
///
/// 仅用于内部无复杂跨字段不变量损坏风险、或需要在异常退出路径上继续收口的状态锁。
pub fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 获取读写锁的读守卫；若锁中毒仍恢复内部只读视图以便状态查询与收口路径不二次崩溃。
pub fn read_unpoisoned<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

/// 获取读写锁的写守卫；若锁中毒仍恢复内部写守卫以便状态重置、清理与回滚不二次崩溃。
pub fn write_unpoisoned<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

/// 显式忽略最佳努力清理或关闭期通知的 `Result` 错误（如临时文件删除、子进程回收、关闭期通道发送）。
///
/// 配合生产目标 `-D clippy::let_underscore_must_use` 使用，区分“有意忽略清理错误”与“意外吞掉业务错误”。
#[inline]
pub fn ignore_cleanup_err<T, E>(_res: Result<T, E>) {}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, RwLock};

    use super::{ignore_cleanup_err, lock_unpoisoned, read_unpoisoned, write_unpoisoned};

    #[test]
    fn lock_unpoisoned_acquires_clean_and_poisoned_mutex() {
        let mutex = Arc::new(Mutex::new(1u32));
        *lock_unpoisoned(&mutex) = 2;
        assert_eq!(*lock_unpoisoned(&mutex), 2);

        let cloned = Arc::clone(&mutex);
        let handle = std::thread::spawn(move || {
            let mut guard = lock_unpoisoned(&cloned);
            *guard = 3;
            panic!("故意制造锁中毒");
        });
        assert!(handle.join().is_err());
        assert!(mutex.is_poisoned());
        assert_eq!(*lock_unpoisoned(&mutex), 3);
    }

    #[test]
    fn rwlock_unpoisoned_recovers_after_poison() {
        let rw = Arc::new(RwLock::new(10u32));
        assert_eq!(*read_unpoisoned(&rw), 10);

        let cloned = Arc::clone(&rw);
        let handle = std::thread::spawn(move || {
            let mut guard = write_unpoisoned(&cloned);
            *guard = 20;
            panic!("故意制造读写锁中毒");
        });
        assert!(handle.join().is_err());
        assert!(rw.is_poisoned());
        assert_eq!(*read_unpoisoned(&rw), 20);
        *write_unpoisoned(&rw) = 30;
        assert_eq!(*read_unpoisoned(&rw), 30);
    }

    #[test]
    fn ignore_cleanup_err_accepts_ok_and_err() {
        ignore_cleanup_err::<u8, &str>(Ok(1));
        ignore_cleanup_err::<u8, &str>(Err("best-effort cleanup failed"));
    }
}
