//! 最小对话运行时：`InMemoryStorage`、`RunRegistry` 与 `ChatRuntime`。
//!
//! 职责：
//! - 作为当前进程内的唯一会话历史权威源（保留完整 IR，包括 `Thinking.opaque` 与 `RedactedThinking.opaque`）；
//! - 按 `session_id` 互斥控制并发运行，并严格保证“先释放锁、再发唯一 1 次 `run_finished`”；
//! - 通过 RAII Drop Guard 在后台任务 panic / abort 时同样先解锁再兜底发唯一 `run_finished(failed)`。

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_core::{
    AgentEvent, AgentRuntime, ApprovalBroker, ApprovalDecision, BoxFuture, CancelSource,
    ContentBlock, CoreError, CredentialStore, DEFAULT_MAX_STEPS, Hook, Message, RiskLevel, Role,
    RunOutcome, SecretString, SessionRecord, Storage, StoredMessage, TokenUsage, Tool,
    ToolCallContext, TraceEntry, TurnRequest,
};
use approval_policy::{ApprovalPolicyEngine, PolicyRule};
use provider_anthropic::AnthropicProvider;
use tauri::ipc::Channel;

use crate::approval::{
    SessionApprovalHook, SessionApprovalStore, build_workspace_tools_and_engine,
    validate_always_upgrade,
};
use crate::config::{
    ConnectionConfig, DEFAULT_PROVIDER, load_connection_config_or_default,
    save_connection_config_atomic, validate_base_url, validate_model,
};
use crate::dto::{
    ApprovalDecisionDto, CancelRunAck, CancelRunInput, ChatStreamEnvelope, ChatStreamEvent,
    DeleteSessionAck, IpcError, IpcErrorCode, PlatformDto, RenameSessionInput, ResolveApprovalAck,
    ResolveApprovalInput, RunFinishedOutcomeDto, RuntimeStatusDto, SaveConnectionConfigInput,
    SendMessageInput, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetSessionWorkspaceInput, StartRunAck, TokenUsageDto, project_agent_event,
    redact_sensitive_text, to_ipc_error,
};
use crate::keychain::KeychainCredentialStore;
use crate::session_projection::project_session_detail;
use crate::workspace::validate_and_canonicalize_workspace_root;

/// 单文件 SQLite 数据库文件名（存放于 `app_data_dir` 下，与 `app_config_dir/connection.json` 分离）。
pub const DATABASE_FILENAME: &str = "zach-agent.sqlite";

const SESSION_TITLE_MAX_CHARS: usize = 48;
const SESSION_TITLE_MAX_RENAME_CHARS: usize = 120;

#[derive(Debug, Default)]
struct InMemoryStoreInner {
    sessions: HashMap<String, SessionRecord>,
    messages: HashMap<String, Vec<StoredMessage>>,
    traces: HashMap<String, Vec<TraceEntry>>,
}

/// 进程内权威会话存储：实现 `agent_core::Storage`，完整保存 IR 历史与 `ReasoningOpaque`。
///
/// `T-018` 到来时直接替换为 `storage_sqlite::SqliteStorage`，保持 IPC 契约不动。
#[derive(Debug, Clone, Default)]
pub struct InMemoryStorage {
    inner: Arc<RwLock<InMemoryStoreInner>>,
}

impl InMemoryStorage {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

fn validate_non_empty_id(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空"),
        });
    }
    Ok(())
}

fn validate_optional_workspace_root(workspace_root: Option<&str>) -> Result<(), CoreError> {
    if let Some(ws) = workspace_root
        && (ws.trim().is_empty() || ws.contains('\0'))
    {
        return Err(CoreError::InvalidInput {
            message: "workspace_root 不能为空或包含空字符 (\\0)".into(),
        });
    }
    Ok(())
}

impl Storage for InMemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session.id", &session.id)?;
            validate_optional_workspace_root(session.workspace_root.as_deref())?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.sessions.contains_key(&session.id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{}` 已存在", session.id),
                });
            }
            let id = session.id.clone();
            guard.sessions.insert(id.clone(), session);
            guard.messages.entry(id.clone()).or_default();
            guard.traces.entry(id).or_default();
            Ok(())
        })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(guard.sessions.get(session_id).cloned())
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut list: Vec<SessionRecord> = guard.sessions.values().cloned().collect();
            list.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then(b.created_at_ms.cmp(&a.created_at_ms))
                    .then(a.id.cmp(&b.id))
            });
            Ok(list)
        })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if messages.is_empty() {
                return Ok(());
            }
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            let mut max_ts = i64::MIN;
            for msg in messages {
                if msg.session_id != session_id {
                    return Err(CoreError::InvalidInput {
                        message: format!(
                            "消息所属会话 `{}` 与目标会话 `{session_id}` 不一致",
                            msg.session_id
                        ),
                    });
                }
                max_ts = max_ts.max(msg.created_at_ms);
            }
            guard
                .messages
                .entry(session_id.to_owned())
                .or_default()
                .extend(messages.iter().cloned());
            if let Some(session) = guard.sessions.get_mut(session_id) {
                session.updated_at_ms = session.updated_at_ms.max(max_ts);
            }
            Ok(())
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut list = guard.messages.get(session_id).cloned().unwrap_or_default();
            list.sort_by_key(|m| m.seq);
            Ok(list)
        })
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if entries.is_empty() {
                return Ok(());
            }
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            guard
                .traces
                .entry(session_id.to_owned())
                .or_default()
                .extend(entries.iter().cloned());
            Ok(())
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(guard.traces.get(session_id).cloned().unwrap_or_default())
        })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_non_empty_id("title", title)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.title = title.to_owned();
            Ok(Some(record.clone()))
        })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_optional_workspace_root(workspace_root)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.workspace_root = workspace_root.map(str::to_owned);
            Ok(Some(record.clone()))
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let removed = guard.sessions.remove(session_id).is_some();
            guard.messages.remove(session_id);
            guard.traces.remove(session_id);
            Ok(removed)
        })
    }
}

#[derive(Debug, Clone)]
struct RunApprovalContext {
    canonical_workspace_root: String,
    base_engine: Arc<ApprovalPolicyEngine>,
}

#[derive(Debug)]
enum SessionSlot {
    Running {
        run_id: String,
        cancel: CancelSource,
        approval_broker: Arc<ApprovalBroker>,
        approval_context: Option<RunApprovalContext>,
    },
    Deleting,
    UpdatingWorkspace,
}

/// 删除会话独占槽位的 RAII 守卫：在 `storage.delete_session.await` 期间阻断并发运行与重复删除，
/// 无论正常返回、错误退出还是取消/panic 均自动释放槽位。
#[derive(Debug)]
pub struct DeleteSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
}

impl Drop for DeleteSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs.release_delete(&self.session_id);
    }
}

/// 更新会话工作区独占槽位的 RAII 守卫：在校验与写库期间阻断并发运行、删除与重复切换，
/// 消除工作区绑定与 `send_message` 之间的 TOCTOU 竞态。
#[derive(Debug)]
pub struct WorkspaceSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
}

impl Drop for WorkspaceSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs.release_workspace_update(&self.session_id);
    }
}

/// `spawn_message_run` 在移交 `RunTerminalGuard` 前保护已抢占 `Running` 槽位的 RAII 守卫，
/// 避免 `get_session` 二次查库、`create_session` 失败或 Future 取消时遗留僵尸锁。
struct SlotAcquireGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
    run_id: String,
    armed: bool,
}

impl<'a> SlotAcquireGuard<'a> {
    fn new(runs: &'a RunRegistry, session_id: &str, run_id: &str) -> Self {
        Self {
            runs,
            session_id: session_id.to_owned(),
            run_id: run_id.to_owned(),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SlotAcquireGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.runs.release(&self.session_id, &self.run_id);
        }
    }
}

/// 按 `session_id` 互斥的会话槽位登记表（同步锁确保可在 `Drop` 中无阻塞释放）。
///
/// 同一会话同时只能处于 `Running`、`Deleting` 或 `UpdatingWorkspace` 之一，
/// 消除删除、切换工作区与发消息之间的 TOCTOU 竞态，并为每次运行绑定独立 `Arc<ApprovalBroker>`。
#[derive(Debug, Default)]
pub struct RunRegistry {
    active: Mutex<HashMap<String, SessionSlot>>,
}

impl RunRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 抢占指定会话的运行槽位并绑定本次运行专属 `Arc<ApprovalBroker>`；
    /// 若该会话正在运行、正在删除或正在更新工作区，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(CancelSource, Arc<ApprovalBroker>), IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 已有正在进行的运行")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中")
                }
            };
            return Err(IpcError::run_already_active(reason));
        }
        let cancel = CancelSource::new();
        let approval_broker = Arc::new(ApprovalBroker::new());
        guard.insert(
            session_id.to_owned(),
            SessionSlot::Running {
                run_id: run_id.to_owned(),
                cancel: cancel.clone(),
                approval_broker: Arc::clone(&approval_broker),
                approval_context: None,
            },
        );
        Ok((cancel, approval_broker))
    }

    /// 抢占指定会话的删除独占槽位；若该会话正在运行、正在删除或正在更新工作区，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_delete(&self, session_id: &str) -> Result<DeleteSlotGuard<'_>, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法删除")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中，无法删除")
                }
            };
            return Err(IpcError::run_already_active(reason));
        }
        guard.insert(session_id.to_owned(), SessionSlot::Deleting);
        Ok(DeleteSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 抢占指定会话的工作区更新独占槽位；若该会话处于运行、删除或更新中，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_workspace_update(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceSlotGuard<'_>, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法切换工作区")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中")
                }
            };
            return Err(IpcError::run_already_active(reason));
        }
        guard.insert(session_id.to_owned(), SessionSlot::UpdatingWorkspace);
        Ok(WorkspaceSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 为指定 `Running` 槽位挂载本次运行的工作区审批上下文（仅 `run_id` 匹配时写入）。
    fn set_running_approval_context(
        &self,
        session_id: &str,
        run_id: &str,
        context: RunApprovalContext,
    ) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(SessionSlot::Running {
            run_id: current,
            approval_context,
            ..
        }) = guard.get_mut(session_id)
            && current == run_id
        {
            *approval_context = Some(context);
        }
    }

    /// 仅当目标会话处于 `Running` 且 `run_id` 精确匹配时，返回本次运行专属 `ApprovalBroker` 与审批上下文。
    fn running_approval_slot(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Option<(Arc<ApprovalBroker>, Option<RunApprovalContext>)> {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(session_id) {
            Some(SessionSlot::Running {
                run_id: current,
                approval_broker,
                approval_context,
                ..
            }) if current == run_id => {
                Some((Arc::clone(approval_broker), approval_context.clone()))
            }
            _ => None,
        }
    }

    /// 仅当登记的 `Running` 槽位 `run_id` 匹配时释放会话锁，避免旧运行误删新运行或删除/更新槽位。
    pub fn release(&self, session_id: &str, run_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(
            guard.get(session_id),
            Some(SessionSlot::Running { run_id: current, .. }) if current == run_id
        ) {
            guard.remove(session_id);
        }
    }

    fn release_delete(&self, session_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(guard.get(session_id), Some(SessionSlot::Deleting)) {
            guard.remove(session_id);
        }
    }

    fn release_workspace_update(&self, session_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace)) {
            guard.remove(session_id);
        }
    }

    /// 触发目标活跃运行的取消信号（幂等）；未找到、处于删除/更新态或 `run_id` 不匹配时返回 `false`。
    #[must_use]
    pub fn cancel(&self, session_id: &str, run_id: Option<&str>) -> bool {
        let target = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(session_id).and_then(|slot| match slot {
                SessionSlot::Running {
                    run_id: current,
                    cancel,
                    ..
                } => {
                    let id_matches = run_id.is_none_or(|expected| current == expected);
                    id_matches.then(|| cancel.clone())
                }
                SessionSlot::Deleting | SessionSlot::UpdatingWorkspace => None,
            })
        };
        if let Some(cancel) = target {
            cancel.cancel();
            true
        } else {
            false
        }
    }

    /// 查询指定会话当前是否被活跃运行（`Running`）占用。
    #[must_use]
    pub fn is_active(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::Running { .. }))
    }

    /// 查询指定会话当前是否被删除独占槽位（`Deleting`）占用。
    #[must_use]
    pub fn is_deleting(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::Deleting))
    }

    /// 查询指定会话当前是否被工作区更新独占槽位（`UpdatingWorkspace`）占用。
    #[must_use]
    pub fn is_updating_workspace(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace))
    }
}

struct StreamEmitter {
    session_id: String,
    run_id: String,
    seq: AtomicU64,
    on_event: Channel<ChatStreamEnvelope>,
}

impl StreamEmitter {
    fn new(session_id: String, run_id: String, on_event: Channel<ChatStreamEnvelope>) -> Self {
        Self {
            session_id,
            run_id,
            seq: AtomicU64::new(0),
            on_event,
        }
    }

    fn emit(&self, event: ChatStreamEvent) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let envelope = ChatStreamEnvelope {
            session_id: self.session_id.clone(),
            run_id: self.run_id.clone(),
            seq,
            event,
        };
        // 调用方 Webview 关闭时 Channel::send 返回错误，静默忽略以免后台任务 panic。
        let _ = self.on_event.send(envelope);
    }
}

/// 后台运行终态 RAII 守卫。
///
/// 不变量：
/// 1. 无论正常完成、取消、`MaxStepsExceeded`、受控失败，还是 panic / abort 意外退出，
///    必然先调用 `RunRegistry::release` 释放会话锁，再向 `Channel` 发送唯一 1 次 `run_finished`。
/// 2. 一旦正常调用 `finish`，`Drop` 不会重复释放或重复发送终态。
struct RunTerminalGuard {
    runs: Arc<RunRegistry>,
    session_id: String,
    run_id: String,
    emitter: Arc<StreamEmitter>,
    finished: bool,
}

impl RunTerminalGuard {
    fn new(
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

    fn finish(
        mut self,
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        error: Option<IpcError>,
    ) {
        self.finished = true;
        self.runs.release(&self.session_id, &self.run_id);
        self.emitter.emit(ChatStreamEvent::RunFinished {
            outcome,
            usage,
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
            error: Some(IpcError {
                code: IpcErrorCode::InternalError,
                message: "后台对话任务异常中止".to_owned(),
                retryable: false,
            }),
        });
    }
}

/// Tauri 桌面壳托管的最小对话运行时。
pub struct ChatRuntime {
    config_path: PathBuf,
    config: RwLock<ConnectionConfig>,
    config_write_lock: tokio::sync::Mutex<()>,
    credentials: Arc<dyn CredentialStore>,
    storage: Arc<dyn Storage>,
    tools: Vec<Arc<dyn Tool>>,
    extra_policy_rules: Vec<PolicyRule>,
    runs: Arc<RunRegistry>,
    session_approvals: Arc<SessionApprovalStore>,
    approval_resolve_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    http_client: reqwest::Client,
    max_steps: u32,
    id_counter: AtomicU64,
}

impl fmt::Debug for ChatRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cfg = self.config_snapshot();
        f.debug_struct("ChatRuntime")
            .field("config_path", &self.config_path)
            .field("provider", &cfg.provider)
            .field("model", &cfg.model)
            .field("base_url", &cfg.base_url)
            .field("auth_mode", &cfg.auth_mode)
            .field("max_steps", &self.max_steps)
            .field("tool_count", &self.tools.len())
            .finish_non_exhaustive()
    }
}

impl ChatRuntime {
    /// 使用系统钥匙串、共享 `reqwest::Client` 与内存会话存储构造生产运行时。
    pub fn new(config_path: PathBuf) -> Result<Self, CoreError> {
        let http_client =
            reqwest::Client::builder()
                .build()
                .map_err(|err| CoreError::Internal {
                    message: format!("构造共享 HTTP 客户端失败: {err}"),
                })?;
        let credentials: Arc<dyn CredentialStore> = Arc::new(KeychainCredentialStore::new());
        Self::with_components(config_path, credentials, http_client)
    }

    /// 注入自定义配置路径、凭据存储与 HTTP 客户端（供测试隔离宿主机钥匙串与代理）。
    pub fn with_components(
        config_path: PathBuf,
        credentials: Arc<dyn CredentialStore>,
        http_client: reqwest::Client,
    ) -> Result<Self, CoreError> {
        let initial_config = load_connection_config_or_default(&config_path);
        Ok(Self {
            config_path,
            config: RwLock::new(initial_config),
            config_write_lock: tokio::sync::Mutex::new(()),
            credentials,
            storage: Arc::new(InMemoryStorage::new()),
            tools: Vec::new(),
            extra_policy_rules: Vec::new(),
            runs: Arc::new(RunRegistry::new()),
            session_approvals: Arc::new(SessionApprovalStore::new()),
            approval_resolve_locks: Mutex::new(HashMap::new()),
            http_client,
            max_steps: DEFAULT_MAX_STEPS,
            id_counter: AtomicU64::new(1),
        })
    }

    /// 替换底层会话存储插件（用于 `T-018` 接入 SQLite 或故障注入测试）。
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn Storage>) -> Self {
        self.storage = storage;
        self
    }

    /// 注入可供模型调用的附加工具清单（未绑定工作区时仍可挂接 mock 工具验证 `tool_call_*` 全链路；
    /// 已绑定工作区时会在内置 `tool-fs`/`tool-terminal` 之后追加不重名的附加工具）。
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<Arc<dyn Tool>>) -> Self {
        self.tools = tools;
        self
    }

    /// 注入附加不可变策略基线规则（如显式 `PolicyEffect::Ask` 或 `Deny` 规则，供测试与后续策略配置复用）。
    #[must_use]
    pub fn with_policy_rules(mut self, rules: Vec<PolicyRule>) -> Self {
        self.extra_policy_rules = rules;
        self
    }

    /// 配置单轮最大 ReAct 步数上限（至少为 1）。
    #[must_use]
    pub fn with_max_steps(mut self, max_steps: u32) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// 返回当前挂载的会话存储引用。
    #[must_use]
    pub fn storage(&self) -> &Arc<dyn Storage> {
        &self.storage
    }

    /// 返回运行期内存审批规则存储引用（供集成测试核验清理与零泄漏）。
    #[must_use]
    pub fn session_approvals(&self) -> &Arc<SessionApprovalStore> {
        &self.session_approvals
    }

    /// 查询指定会话当前是否被活跃运行占用。
    #[must_use]
    pub fn is_session_active(&self, session_id: &str) -> bool {
        self.runs.is_active(session_id)
    }

    /// 读取当前宿主机平台、连接配置快照及钥匙串配置状态。
    pub async fn get_runtime_status(&self) -> RuntimeStatusDto {
        let cfg = self.config_snapshot();
        let api_key_configured = matches!(
            self.credentials.get_secret(DEFAULT_PROVIDER).await,
            Ok(Some(secret)) if !secret.expose().trim().is_empty()
        );
        RuntimeStatusDto {
            platform: PlatformDto::current(),
            provider: cfg.provider,
            model: cfg.model,
            base_url: cfg.base_url,
            auth_mode: cfg.auth_mode,
            api_key_configured,
        }
    }

    /// 校验并保存非敏感连接配置与可选钥匙串凭据变更。
    ///
    /// 全部输入校验完成后才触碰钥匙串或磁盘，非法输入绝不产生副作用。
    pub async fn save_connection_config(
        &self,
        input: SaveConnectionConfigInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let model = validate_model(&input.model)?;
        let base_url = validate_base_url(&input.base_url)?;

        let secret_to_save = match input.api_key {
            Some(secret) => {
                let raw = secret.expose();
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(IpcError::invalid_input("API Key 不能为空或纯空白"));
                }
                if trimmed.chars().any(char::is_control) {
                    return Err(IpcError::invalid_input("API Key 不能包含控制字符"));
                }
                if input.clear_api_key {
                    return Err(IpcError::invalid_input(
                        "不能同时传入 apiKey 与 clearApiKey: true",
                    ));
                }
                Some(SecretString::new(trimmed))
            }
            None => None,
        };

        let next_config = ConnectionConfig {
            provider: DEFAULT_PROVIDER.to_owned(),
            model,
            base_url,
            auth_mode: input.auth_mode,
        };

        let _write_guard = self.config_write_lock.lock().await;

        let key_action = if let Some(secret) = secret_to_save {
            self.credentials
                .set_secret(DEFAULT_PROVIDER, secret)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            Some(true)
        } else if input.clear_api_key {
            self.credentials
                .delete_secret(DEFAULT_PROVIDER)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            Some(false)
        } else {
            None
        };

        let path = self.config_path.clone();
        let cfg_for_disk = next_config.clone();
        tauri::async_runtime::spawn_blocking(move || {
            save_connection_config_atomic(&path, &cfg_for_disk)
        })
        .await
        .map_err(|_| IpcError::internal_error("保存连接配置后台任务异常终止"))??;

        {
            let mut guard = self
                .config
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = next_config.clone();
        }

        let api_key_configured = match key_action {
            Some(configured) => configured,
            None => matches!(
                self.credentials.get_secret(DEFAULT_PROVIDER).await,
                Ok(Some(secret)) if !secret.expose().trim().is_empty()
            ),
        };

        Ok(RuntimeStatusDto {
            platform: PlatformDto::current(),
            provider: next_config.provider,
            model: next_config.model,
            base_url: next_config.base_url,
            auth_mode: next_config.auth_mode,
            api_key_configured,
        })
    }

    /// 同步校验输入、会话存在性与钥匙串凭据并抢占会话锁，随后在后台启动单轮对话并立即返回确认。
    pub async fn send_message(
        &self,
        input: SendMessageInput,
        on_event: Channel<ChatStreamEnvelope>,
    ) -> Result<StartRunAck, IpcError> {
        let (ack, _handle) = self.spawn_message_run(input, on_event).await?;
        Ok(ack)
    }

    /// 同 [`Self::send_message`]，同时返回后台任务的 `JoinHandle` 以便生命周期观测与 abort 测试。
    pub async fn spawn_message_run(
        &self,
        input: SendMessageInput,
        on_event: Channel<ChatStreamEnvelope>,
    ) -> Result<(StartRunAck, tauri::async_runtime::JoinHandle<()>), IpcError> {
        if input.content.trim().is_empty() {
            return Err(IpcError::invalid_input("消息内容不能为空"));
        }

        if input.session_id.is_some() && input.workspace_root.is_some() {
            return Err(IpcError::invalid_input(
                "已有会话不能在 send_message 中传入 workspaceRoot，请调用 set_session_workspace",
            ));
        }

        let existing_session_id = match input.session_id {
            Some(raw) => {
                if raw.trim().is_empty() {
                    return Err(IpcError::invalid_input("sessionId 不能为空白"));
                }
                let found = self
                    .storage
                    .get_session(&raw)
                    .await
                    .map_err(|err| to_ipc_error(&err))?;
                if found.is_none() {
                    return Err(IpcError::invalid_input(format!("会话 `{raw}` 不存在")));
                }
                Some(raw)
            }
            None => None,
        };

        // 新会话附带 workspaceRoot 时，在凭据检查与建会话前即做路径校验，非法路径直接返回 INVALID_WORKSPACE。
        let new_session_workspace = match input.workspace_root {
            Some(raw) => Some(validate_and_canonicalize_workspace_root(&raw)?),
            None => None,
        };

        // 同步查验凭据存在性与钥匙串可用性，缺失或故障时绝不建空会话、不占锁、不发流事件。
        match self.credentials.get_secret(DEFAULT_PROVIDER).await {
            Ok(Some(secret)) => {
                let is_blank = secret.expose().trim().is_empty();
                drop(secret);
                if is_blank {
                    return Err(IpcError::missing_api_key(
                        "尚未配置 Anthropic API 密钥，请先在设置中填写",
                    ));
                }
            }
            Ok(None) => {
                return Err(IpcError::missing_api_key(
                    "尚未配置 Anthropic API 密钥，请先在设置中填写",
                ));
            }
            Err(err) => return Err(to_ipc_error(&err)),
        }

        let (session_id, is_new_session) = match existing_session_id {
            Some(id) => (id, false),
            None => (self.next_id("sess"), true),
        };
        let run_id = self.next_id("run");

        let (cancel_source, approval_broker) = self.runs.try_acquire(&session_id, &run_id)?;
        let mut acquire_guard = SlotAcquireGuard::new(&self.runs, &session_id, &run_id);
        let config_snapshot = self.config_snapshot();

        let (resolved_workspace, bound_bundle) = if is_new_session {
            let bundle = match &new_session_workspace {
                Some(ws) => Some(build_workspace_tools_and_engine(
                    ws,
                    &self.extra_policy_rules,
                )?),
                None => None,
            };
            let now = now_unix_ms();
            let record = SessionRecord {
                id: session_id.clone(),
                title: derive_session_title(&input.content),
                model: Some(config_snapshot.model.clone()),
                workspace_root: new_session_workspace.clone(),
                created_at_ms: now,
                updated_at_ms: now,
            };
            self.storage
                .create_session(record)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            (new_session_workspace, bundle)
        } else {
            // 抢占 Running 槽位后二次读库确认会话存在及最终 workspace_root，消除与 delete/set_workspace 的 TOCTOU。
            let Some(session) = self
                .storage
                .get_session(&session_id)
                .await
                .map_err(|err| to_ipc_error(&err))?
            else {
                return Err(IpcError::invalid_input(format!(
                    "会话 `{session_id}` 不存在"
                )));
            };
            match session.workspace_root {
                Some(stored_ws) => {
                    let canonical = validate_and_canonicalize_workspace_root(&stored_ws)?;
                    let bundle =
                        build_workspace_tools_and_engine(&canonical, &self.extra_policy_rules)?;
                    (Some(canonical), Some(bundle))
                }
                None => (None, None),
            }
        };

        let mut run_tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut run_hooks: Vec<Arc<dyn Hook>> = Vec::new();
        if let (Some(canonical_ws), Some((builtin_tools, base_engine))) =
            (&resolved_workspace, bound_bundle)
        {
            run_tools.extend(builtin_tools);
            for extra in &self.tools {
                let extra_name = extra.definition().name;
                if !run_tools.iter().any(|t| t.definition().name == extra_name) {
                    run_tools.push(Arc::clone(extra));
                }
            }
            let approval_hook = Arc::new(SessionApprovalHook::new(
                session_id.clone(),
                canonical_ws.clone(),
                Arc::clone(&base_engine),
                Arc::clone(&self.session_approvals),
            ));
            run_hooks.push(approval_hook);
            self.runs.set_running_approval_context(
                &session_id,
                &run_id,
                RunApprovalContext {
                    canonical_workspace_root: canonical_ws.clone(),
                    base_engine,
                },
            );
        } else {
            // 未绑定工作区的纯对话会话不装配内置 file_* / terminal_exec 工具，仅保留测试注入的 self.tools。
            run_tools.extend(self.tools.iter().cloned());
        }

        let provider = Arc::new(AnthropicProvider::with_client(
            config_snapshot.to_anthropic_config(),
            Arc::clone(&self.credentials),
            self.http_client.clone(),
        ));
        let agent_runtime = AgentRuntime::new(provider)
            .with_storage(Arc::clone(&self.storage))
            .with_tools(run_tools)
            .with_hooks(run_hooks)
            .with_approval_handler(approval_broker);

        let mut turn_request = TurnRequest::new(
            session_id.clone(),
            config_snapshot.model,
            vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: input.content,
                }],
            }],
        );
        turn_request.max_steps = self.max_steps;
        // Trace 以宿主 run_id 为前缀，流事件信封与落盘 Trace 共用同一运行标识。
        turn_request.run_id = Some(run_id.clone());

        let emitter = Arc::new(StreamEmitter::new(
            session_id.clone(),
            run_id.clone(),
            on_event,
        ));
        let guard = RunTerminalGuard::new(
            Arc::clone(&self.runs),
            session_id.clone(),
            run_id.clone(),
            Arc::clone(&emitter),
        );
        acquire_guard.disarm();
        let cancel_token = cancel_source.token();

        let join_handle = tauri::async_runtime::spawn(async move {
            let _keep_cancel_alive = cancel_source;
            let emitter_for_sink = Arc::clone(&emitter);
            let mut captured_usage: Option<TokenUsage> = None;

            let turn_result = agent_runtime
                .run_turn_with_sink(turn_request, cancel_token, |event| {
                    if let AgentEvent::RunFinished { usage, .. } = event {
                        // 过滤跳过内核 RunFinished，仅暂存已累计用量供失败路径上报；
                        // 唯一终态在释放 RunRegistry 锁后统一发出。
                        captured_usage = Some(*usage);
                        return;
                    }
                    if let Some(projected) = project_agent_event(event) {
                        emitter_for_sink.emit(projected);
                    }
                })
                .await;

            match turn_result {
                Ok(run_result) => {
                    let usage = TokenUsageDto::from(run_result.usage);
                    match run_result.outcome {
                        RunOutcome::Completed => {
                            guard.finish(RunFinishedOutcomeDto::Completed, usage, None);
                        }
                        RunOutcome::Cancelled => {
                            guard.finish(RunFinishedOutcomeDto::Cancelled, usage, None);
                        }
                        RunOutcome::MaxStepsExceeded => {
                            guard.finish(RunFinishedOutcomeDto::MaxStepsExceeded, usage, None);
                        }
                        RunOutcome::Failed { error } => {
                            guard.finish(
                                RunFinishedOutcomeDto::Failed,
                                usage,
                                Some(IpcError {
                                    code: IpcErrorCode::InternalError,
                                    message: redact_sensitive_text(&error),
                                    retryable: false,
                                }),
                            );
                        }
                    }
                }
                Err(core_err) => {
                    let usage = TokenUsageDto::from(captured_usage.unwrap_or_default());
                    guard.finish(
                        RunFinishedOutcomeDto::Failed,
                        usage,
                        Some(to_ipc_error(&core_err)),
                    );
                }
            }
        });

        Ok((
            StartRunAck {
                session_id,
                run_id,
                workspace_root: resolved_workspace,
            },
            join_handle,
        ))
    }

    /// 幂等取消指定会话的活跃运行。
    pub fn cancel_run(&self, input: CancelRunInput) -> Result<CancelRunAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if let Some(ref run_id) = input.run_id
            && run_id.trim().is_empty()
        {
            return Err(IpcError::invalid_input("runId 不能为空白"));
        }
        let accepted = self.runs.cancel(&input.session_id, input.run_id.as_deref());
        Ok(CancelRunAck { accepted })
    }

    /// 列出全部持久化会话摘要（保持存储层时间降序并附带实时 `isActive` 状态）。
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummaryDto>, IpcError> {
        let records = self
            .storage
            .list_sessions()
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(records
            .into_iter()
            .map(|record| {
                let is_active = self.runs.is_active(&record.id);
                SessionSummaryDto::from_record(record, is_active)
            })
            .collect())
    }

    /// 读取指定会话摘要与经安全投影的逻辑回合消息；缺失返回 `INVALID_INPUT`。
    pub async fn get_session_detail(
        &self,
        input: SessionIdInput,
    ) -> Result<SessionDetailDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let Some(session) = self
            .storage
            .get_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let messages = self
            .storage
            .load_messages(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let traces = self
            .storage
            .load_traces(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let is_active = self.runs.is_active(&session.id);
        Ok(project_session_detail(
            session, &messages, &traces, is_active,
        ))
    }

    /// 重命名指定会话：先 `trim()` 校验非空、≤ 120 标量值、无控制字符；不改 `updatedAtMs`；缺失报 `INVALID_INPUT`。
    pub async fn rename_session(
        &self,
        input: RenameSessionInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let title = validate_rename_title(&input.title)?;
        let Some(updated) = self
            .storage
            .rename_session(&input.session_id, title)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let is_active = self.runs.is_active(&updated.id);
        Ok(SessionSummaryDto::from_record(updated, is_active))
    }

    /// 删除指定会话及其子表：运行中、删除中或更新工作区中同步拒绝 `RUN_ALREADY_ACTIVE`；
    /// 成功删除后立即清空该会话内存“始终允许”规则与审批互斥锁；缺失会话幂等返回 `{ deleted: false }`。
    pub async fn delete_session(
        &self,
        input: SessionIdInput,
    ) -> Result<DeleteSessionAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let _delete_guard = self.runs.try_acquire_delete(&input.session_id)?;
        let deleted = self
            .storage
            .delete_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        self.session_approvals.clear_session(&input.session_id);
        self.approval_resolve_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&input.session_id);
        Ok(DeleteSessionAck { deleted })
    }

    /// 绑定、切换或清空指定会话的工作区根目录（不改动 `updatedAtMs`）。
    ///
    /// 持有 `UpdatingWorkspace` 独占槽位阻断并发运行/删除；成功后立即清除该会话既有内存“始终允许”规则。
    pub async fn set_session_workspace(
        &self,
        input: SetSessionWorkspaceInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let _ws_guard = self.runs.try_acquire_workspace_update(&input.session_id)?;
        let canonical = match input.workspace_root {
            Some(raw) => Some(validate_and_canonicalize_workspace_root(&raw)?),
            None => None,
        };
        let Some(updated) = self
            .storage
            .update_session_workspace(&input.session_id, canonical.as_deref())
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        self.session_approvals.clear_session(&input.session_id);
        Ok(SessionSummaryDto::from_record(updated, false))
    }

    /// 按每会话互斥锁原子串行解析审批请求，严格校验 `Running` 槽位 `run_id` 与该运行专属 `ApprovalBroker`。
    ///
    /// - 过期或未知 `run_id` / 未命中待审槽位：返回 `Ok({ resolved: false })` 且不修改任何规则；
    /// - `decision == Always`：经 Rust 硬防线重评拒绝高风险/基线 `Deny`/显式 `Ask`/越界路径/命令解析异常
    ///   （返回 `INVALID_INPUT` 且不解锁挂起任务）；通过后先写内存规则再唤醒，若唤醒返回 `false` 立即回滚。
    pub fn resolve_approval(
        &self,
        input: ResolveApprovalInput,
    ) -> Result<ResolveApprovalAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if input.run_id.trim().is_empty() {
            return Err(IpcError::invalid_input("runId 不能为空"));
        }
        if input.tool_use_id.trim().is_empty() {
            return Err(IpcError::invalid_input("toolUseId 不能为空"));
        }

        let resolve_lock = self.session_resolve_lock(&input.session_id);
        let _serial = resolve_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let Some((broker, approval_context)) = self
            .runs
            .running_approval_slot(&input.session_id, &input.run_id)
        else {
            return Ok(ResolveApprovalAck { resolved: false });
        };

        let Some(pending) = broker.pending_request_for(&input.session_id, &input.tool_use_id)
        else {
            return Ok(ResolveApprovalAck { resolved: false });
        };

        match input.decision {
            ApprovalDecisionDto::Deny => {
                let reason = input
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(redact_sensitive_text)
                    .unwrap_or_else(|| "用户拒绝执行该工具调用".to_owned());
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Deny { reason },
                );
                Ok(ResolveApprovalAck { resolved })
            }
            ApprovalDecisionDto::Once => {
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Approve,
                );
                Ok(ResolveApprovalAck { resolved })
            }
            ApprovalDecisionDto::Always => {
                if pending.risk_level == RiskLevel::High {
                    return Err(IpcError::invalid_input("高风险操作禁止设为始终允许"));
                }
                let Some(ctx) = approval_context else {
                    return Err(IpcError::invalid_input(
                        "当前运行未绑定工作区审批策略，禁止设为始终允许",
                    ));
                };
                let call = ToolCallContext {
                    session_id: pending.session_id.clone(),
                    step_index: pending.step_index,
                    tool_use_id: pending.tool_use_id.clone(),
                    tool_name: pending.tool_name.clone(),
                    arguments: pending.arguments.clone(),
                };
                let eval = ctx.base_engine.evaluate(&call);
                let grant = validate_always_upgrade(&ctx.base_engine, &call, &eval)?;

                let rollback = self.session_approvals.insert_grant(
                    &input.session_id,
                    &ctx.canonical_workspace_root,
                    grant,
                );
                let resolved = broker.resolve_for(
                    &input.session_id,
                    &input.tool_use_id,
                    ApprovalDecision::Approve,
                );
                if !resolved {
                    self.session_approvals.rollback(rollback);
                }
                Ok(ResolveApprovalAck { resolved })
            }
        }
    }

    fn session_resolve_lock(&self, session_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self
            .approval_resolve_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn config_snapshot(&self) -> ConnectionConfig {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn next_id(&self, prefix: &str) -> String {
        let seq = self.id_counter.fetch_add(1, Ordering::Relaxed);
        let ts = now_unix_ms();
        format!("{prefix}-{ts}-{seq}")
    }
}

fn validate_rename_title(raw: &str) -> Result<&str, IpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("会话标题不能为空"));
    }
    if trimmed.chars().count() > SESSION_TITLE_MAX_RENAME_CHARS {
        return Err(IpcError::invalid_input("会话标题不能超过 120 个字符"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("会话标题不能包含控制字符"));
    }
    Ok(trimmed)
}

fn derive_session_title(content: &str) -> String {
    let first_line = content.trim().lines().next().unwrap_or("").trim();
    let title: String = first_line.chars().take(SESSION_TITLE_MAX_CHARS).collect();
    if title.is_empty() {
        "新对话".to_owned()
    } else {
        title
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
