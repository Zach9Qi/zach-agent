//! 多会话 `PtyManager`：集中托管 `User` / `Agent` 真 PTY 终端生命周期、数量上限与按会话隔离（ADR-0026 第 2、4 节）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{CancelToken, ignore_cleanup_err, lock_unpoisoned};
use tokio::sync::{broadcast, mpsc};

use crate::env::TerminalRole;
use crate::osc633::CommandState;
use crate::session::TerminalSession;
use crate::shell::ShellKind;
use crate::types::{
    AgentCommandOutcome, CreateSessionOptions, PtyError, TerminalRegistryEvent,
    TerminalSessionMeta, TerminalSnapshot, TerminalStreamEvent,
};

/// 单个对话会话允许同时存活的 `Agent` 托管终端上限（ADR-0026 第 4 节）。
pub const MAX_AGENT_TERMINALS_PER_SESSION: usize = 4;

const REGISTRY_CHANNEL_CAPACITY: usize = 256;

/// 多实例真 PTY 终端管理器。
#[derive(Debug)]
pub struct PtyManager {
    sessions: Mutex<HashMap<String, Arc<TerminalSession>>>,
    next_id: AtomicU64,
    registry_tx: broadcast::Sender<TerminalRegistryEvent>,
}

impl Default for PtyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PtyManager {
    #[must_use]
    pub fn new() -> Self {
        let (registry_tx, _) = broadcast::channel(REGISTRY_CHANNEL_CAPACITY);
        Self {
            sessions: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            registry_tx,
        }
    }

    /// 订阅终端注册表状态变更广播流（创建、目录/状态更新、退出、关闭）。
    #[must_use]
    pub fn subscribe_registry(&self) -> broadcast::Receiver<TerminalRegistryEvent> {
        self.registry_tx.subscribe()
    }

    /// 创建并启动一个新的 PTY 终端会话。
    pub fn create_session(
        &self,
        opts: CreateSessionOptions,
    ) -> Result<TerminalSessionMeta, PtyError> {
        validate_create_options(&opts)?;

        let role = opts.role;
        let session_id_ref = opts.session_id.clone();
        if role == TerminalRole::Agent {
            let sid = session_id_ref.as_deref().unwrap_or_default();
            let guard = lock_unpoisoned(&self.sessions);
            if count_agent_sessions_locked(&guard, sid) >= MAX_AGENT_TERMINALS_PER_SESSION {
                return Err(PtyError::LimitExceeded(format!(
                    "当前会话的 Agent 终端数量已达上限（{MAX_AGENT_TERMINALS_PER_SESSION} 个）"
                )));
            }
        }

        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let terminal_id = format!("term_{seq}");
        let session = TerminalSession::spawn(terminal_id.clone(), opts, self.registry_tx.clone())?;
        let meta = session.meta();

        // 插入同一临界区内复检 Agent 数量上限，消除并发 create_session 的 TOCTOU 竞态。
        let exceeded = {
            let mut guard = lock_unpoisoned(&self.sessions);
            if role == TerminalRole::Agent {
                let sid = session_id_ref.as_deref().unwrap_or_default();
                if count_agent_sessions_locked(&guard, sid) >= MAX_AGENT_TERMINALS_PER_SESSION {
                    true
                } else {
                    guard.insert(terminal_id, Arc::clone(&session));
                    false
                }
            } else {
                guard.insert(terminal_id, Arc::clone(&session));
                false
            }
        };
        if exceeded {
            session.close();
            return Err(PtyError::LimitExceeded(format!(
                "当前会话的 Agent 终端数量已达上限（{MAX_AGENT_TERMINALS_PER_SESSION} 个）"
            )));
        }

        ignore_cleanup_err(self.registry_tx.send(TerminalRegistryEvent::Created {
            session: meta.clone(),
        }));
        Ok(meta)
    }

    /// 按 `terminal_id` 数字序号升序查找当前会话首个空闲 `Agent` 托管终端；
    /// 传入 `shell_kind = Some(k)` 时额外要求终端 `shell_kind == k`，供审批投影与 `terminal_exec` 共享确定性选择顺序。
    #[must_use]
    pub fn find_idle_agent_session(
        &self,
        session_id: &str,
        shell_kind: Option<ShellKind>,
    ) -> Option<TerminalSessionMeta> {
        let sessions: Vec<Arc<TerminalSession>> = {
            let guard = lock_unpoisoned(&self.sessions);
            guard.values().cloned().collect()
        };
        let mut candidates: Vec<TerminalSessionMeta> = sessions
            .into_iter()
            .filter(|s| s.role() == TerminalRole::Agent && s.matches_session(session_id))
            .map(|s| s.meta())
            .filter(|meta| {
                matches!(meta.command_state, CommandState::Idle)
                    && shell_kind.is_none_or(|expected| meta.shell_kind == expected)
            })
            .collect();
        candidates.sort_by(|a, b| {
            terminal_id_sort_key(&a.terminal_id).cmp(&terminal_id_sort_key(&b.terminal_id))
        });
        candidates.into_iter().next()
    }

    pub fn get_session_meta(&self, terminal_id: &str) -> Result<TerminalSessionMeta, PtyError> {
        let session = self.lookup(terminal_id)?;
        Ok(session.meta())
    }

    /// 列举终端会话：传入 `Some(session_id)` 时仅返回本会话终端与全局 `User` 终端，严禁暴露其他对话会话终端。
    #[must_use]
    pub fn list_sessions(&self, session_id: Option<&str>) -> Vec<TerminalSessionMeta> {
        let sessions: Vec<Arc<TerminalSession>> = {
            let guard = lock_unpoisoned(&self.sessions);
            guard.values().cloned().collect()
        };
        let mut out: Vec<TerminalSessionMeta> = sessions
            .into_iter()
            .map(|s| s.meta())
            .filter(|meta| match session_id {
                None => true,
                Some(target) => match meta.session_id.as_deref() {
                    Some(sid) => sid == target,
                    None => meta.role == TerminalRole::User,
                },
            })
            .collect();
        out.sort_by(|a, b| a.terminal_id.cmp(&b.terminal_id));
        out
    }

    /// 原子登记终端输出订阅并截取当前 `seq` 快照。
    pub fn attach(
        &self,
        terminal_id: &str,
    ) -> Result<
        (
            TerminalSnapshot,
            mpsc::UnboundedReceiver<TerminalStreamEvent>,
        ),
        PtyError,
    > {
        let session = self.lookup(terminal_id)?;
        Ok(session.attach())
    }

    /// 向终端写入原始用户输入字节（上限 16 KiB，不落盘不进日志）。
    pub fn write_input(&self, terminal_id: &str, data: &[u8]) -> Result<(), PtyError> {
        let session = self.lookup(terminal_id)?;
        session.write_input(data)
    }

    pub fn resize(&self, terminal_id: &str, cols: u16, rows: u16) -> Result<(), PtyError> {
        let session = self.lookup(terminal_id)?;
        session.resize(cols, rows)
    }

    /// 读取虚拟屏脱敏纯文本（含历史回滚，全屏 TUI 自动降级可见帧）。
    pub fn read_plain_text(
        &self,
        terminal_id: &str,
        max_lines: Option<usize>,
    ) -> Result<String, PtyError> {
        let session = self.lookup(terminal_id)?;
        Ok(session.read_plain_text(max_lines))
    }

    /// 在指定 `Agent` 托管终端上执行单条命令（带单次 `nonce` 抗伪造边界、忙碌禁写与超时保活）。
    pub async fn run_agent_command(
        &self,
        terminal_id: &str,
        command: &str,
        timeout: Duration,
        cancel: CancelToken,
        delta_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> Result<AgentCommandOutcome, PtyError> {
        let session = self.lookup(terminal_id)?;
        session
            .run_agent_command(command, timeout, cancel, delta_tx)
            .await
    }

    /// 中断终端：`force = false` 发送 Ctrl+C；`force = true` 强制终止进程树并移除会话。
    pub fn interrupt(&self, terminal_id: &str, force: bool) -> Result<(), PtyError> {
        if force {
            return self.close_session(terminal_id);
        }
        let session = self.lookup(terminal_id)?;
        session.interrupt(false)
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

    /// 关闭指定对话会话的全部 `Agent` 托管终端（供 `rewind_session` / `delete_session` 使用）。
    pub fn close_agent_sessions_for(&self, session_id: &str) -> usize {
        let targets: Vec<Arc<TerminalSession>> = {
            let mut guard = lock_unpoisoned(&self.sessions);
            let ids: Vec<String> = guard
                .iter()
                .filter(|(_, s)| s.role() == TerminalRole::Agent && s.matches_session(session_id))
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter().filter_map(|id| guard.remove(&id)).collect()
        };
        let count = targets.len();
        for session in targets {
            session.close();
        }
        count
    }

    /// 将绑定到指定对话会话的 `User` 终端解绑为全局终端（供 `delete_session` 不强杀用户进程使用）。
    pub fn unbind_user_sessions_for(&self, session_id: &str) -> usize {
        let targets: Vec<Arc<TerminalSession>> = {
            let guard = lock_unpoisoned(&self.sessions);
            guard
                .values()
                .filter(|s| s.role() == TerminalRole::User && s.matches_session(session_id))
                .cloned()
                .collect()
        };
        let mut updated = 0usize;
        for session in targets {
            if let Some(meta) = session.unbind_session() {
                updated += 1;
                ignore_cleanup_err(
                    self.registry_tx
                        .send(TerminalRegistryEvent::Updated { session: meta }),
                );
            }
        }
        updated
    }

    /// 关闭管理器中所有活跃终端会话并回收全部子进程树（供应用退出 `RunEvent::Exit` 使用）。
    pub fn shutdown_all(&self) {
        let all: Vec<Arc<TerminalSession>> = {
            let mut guard = lock_unpoisoned(&self.sessions);
            guard.drain().map(|(_, s)| s).collect()
        };
        for session in all {
            session.close();
        }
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

fn count_agent_sessions_locked(
    guard: &HashMap<String, Arc<TerminalSession>>,
    session_id: &str,
) -> usize {
    guard
        .values()
        .filter(|s| {
            s.role() == TerminalRole::Agent && s.matches_session(session_id) && s.is_alive()
        })
        .count()
}

fn validate_create_options(opts: &CreateSessionOptions) -> Result<(), PtyError> {
    if opts.role == TerminalRole::Agent
        && opts
            .session_id
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(PtyError::InvalidInput(
            "Agent 托管终端必须绑定有效的 session_id".to_owned(),
        ));
    }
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
