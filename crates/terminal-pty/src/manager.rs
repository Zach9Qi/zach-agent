//! 全局人类交互终端 `PtyManager`：集中托管用户启动的多实例真 PTY 终端生命周期与只读访问（ADR-0026 第 2、4 节）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{ignore_cleanup_err, lock_unpoisoned};
use tokio::sync::{broadcast, mpsc};

use crate::session::{AWAITING_INPUT_IDLE_THRESHOLD, TerminalSession};
use crate::types::{
    CreateSessionOptions, PtyError, TerminalRegistryEvent, TerminalSessionMeta, TerminalSnapshot,
    TerminalStreamEvent,
};

const REGISTRY_CHANNEL_CAPACITY: usize = 256;

/// 多实例全局人类交互 PTY 终端管理器。
#[derive(Debug)]
pub struct PtyManager {
    sessions: Mutex<HashMap<String, Arc<TerminalSession>>>,
    next_id: AtomicU64,
    registry_tx: broadcast::Sender<TerminalRegistryEvent>,
    awaiting_input_threshold: Duration,
}

impl Default for PtyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PtyManager {
    #[must_use]
    pub fn new() -> Self {
        Self::with_awaiting_input_threshold(AWAITING_INPUT_IDLE_THRESHOLD)
    }

    /// 构造并指定 `awaiting_input` 静默判定阈值（生产默认经 [`Self::new`] 固定为 3 秒）。
    #[must_use]
    pub fn with_awaiting_input_threshold(threshold: Duration) -> Self {
        let (registry_tx, _) = broadcast::channel(REGISTRY_CHANNEL_CAPACITY);
        Self {
            sessions: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            registry_tx,
            awaiting_input_threshold: threshold.max(Duration::from_millis(1)),
        }
    }

    #[cfg(test)]
    pub(crate) fn awaiting_input_threshold(&self) -> Duration {
        self.awaiting_input_threshold
    }

    /// 订阅终端注册表状态变更广播流（创建、目录/状态更新、退出、关闭）。
    #[must_use]
    pub fn subscribe_registry(&self) -> broadcast::Receiver<TerminalRegistryEvent> {
        self.registry_tx.subscribe()
    }

    /// 创建并启动一个新的全局人类交互 PTY 终端会话。
    pub fn create_session(
        &self,
        opts: CreateSessionOptions,
    ) -> Result<TerminalSessionMeta, PtyError> {
        validate_create_options(&opts)?;

        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let terminal_id = format!("term_{seq}");
        let session = TerminalSession::spawn(
            terminal_id.clone(),
            opts,
            self.registry_tx.clone(),
            self.awaiting_input_threshold,
        )?;
        let meta = session.meta();

        lock_unpoisoned(&self.sessions).insert(terminal_id, session);
        ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Created {
            session: meta.clone(),
        }));
        Ok(meta)
    }

    pub fn get_session_meta(&self, terminal_id: &str) -> Result<TerminalSessionMeta, PtyError> {
        let session = self.lookup(terminal_id)?;
        Ok(session.meta())
    }

    /// 列举当前打开的全部人类交互终端（按数字序号升序排列）。
    #[must_use]
    pub fn list_sessions(&self) -> Vec<TerminalSessionMeta> {
        let sessions: Vec<Arc<TerminalSession>> = {
            let guard = lock_unpoisoned(&self.sessions);
            guard.values().cloned().collect()
        };
        let mut out: Vec<TerminalSessionMeta> = sessions.into_iter().map(|s| s.meta()).collect();
        out.sort_by(|a, b| {
            terminal_id_sort_key(&a.terminal_id).cmp(&terminal_id_sort_key(&b.terminal_id))
        });
        out
    }

    /// 原子登记终端输出订阅并截取当前 `seq` 快照。
    pub fn attach(
        &self,
        terminal_id: &str,
    ) -> Result<(TerminalSnapshot, mpsc::Receiver<TerminalStreamEvent>), PtyError> {
        let session = self.lookup(terminal_id)?;
        Ok(session.attach())
    }

    /// 向人类终端写入原始用户输入字节（上限 16 KiB，不落盘不进日志）。
    pub fn write_input(&self, terminal_id: &str, data: &[u8]) -> Result<(), PtyError> {
        let session = self.lookup(terminal_id)?;
        session.write_input(data)
    }

    pub fn resize(&self, terminal_id: &str, cols: u16, rows: u16) -> Result<(), PtyError> {
        let session = self.lookup(terminal_id)?;
        session.resize(cols, rows)
    }

    /// 读取指定人类终端的脱敏纯文本（含历史回滚，全屏 TUI 自动降级可见帧）。
    pub fn read_plain_text(
        &self,
        terminal_id: &str,
        max_lines: Option<usize>,
    ) -> Result<String, PtyError> {
        let session = self.lookup(terminal_id)?;
        Ok(session.read_plain_text(max_lines))
    }

    /// 关闭单个终端会话并回收其全部子进程树。
    pub fn close_session(&self, terminal_id: &str) -> Result<(), PtyError> {
        let removed = {
            let mut guard = lock_unpoisoned(&self.sessions);
            guard.remove(terminal_id)
        };
        let Some(session) = removed else {
            return Err(PtyError::NotFound(format!(
                "未找到终端会话 `{terminal_id}`"
            )));
        };
        session.close();
        Ok(())
    }

    /// 关闭管理器中所有活跃终端会话并回收全部子进程树（供应用退出 `RunEvent::Exit` 使用）。
    pub fn shutdown_all(&self) {
        let all: Vec<Arc<TerminalSession>> = {
            let mut guard = lock_unpoisoned(&self.sessions);
            guard.drain().map(|(_, s)| s).collect()
        };
        if all.len() <= 1 {
            for session in all {
                session.close();
            }
            return;
        }
        std::thread::scope(|scope| {
            for session in all {
                scope.spawn(move || session.close());
            }
        });
    }

    fn lookup(&self, terminal_id: &str) -> Result<Arc<TerminalSession>, PtyError> {
        let guard = lock_unpoisoned(&self.sessions);
        guard
            .get(terminal_id)
            .cloned()
            .ok_or_else(|| PtyError::NotFound(format!("未找到终端会话 `{terminal_id}`")))
    }
}

impl Drop for PtyManager {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

fn terminal_id_sort_key(terminal_id: &str) -> (u64, &str) {
    let seq = terminal_id
        .strip_prefix("term_")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    (seq, terminal_id)
}

fn validate_create_options(opts: &CreateSessionOptions) -> Result<(), PtyError> {
    let cwd_lossy = opts.cwd.to_string_lossy();
    if cwd_lossy.is_empty() || cwd_lossy.contains('\0') {
        return Err(PtyError::InvalidInput(
            "工作目录 cwd 非法或包含空字符".to_owned(),
        ));
    }
    if !opts.cwd.is_dir() {
        return Err(PtyError::InvalidInput(format!(
            "工作目录不存在或不是目录：`{}`",
            opts.cwd.display()
        )));
    }
    Ok(())
}
