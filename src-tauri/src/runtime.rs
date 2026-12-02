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
    AgentEvent, AgentRuntime, BoxFuture, CancelSource, ContentBlock, CoreError, CredentialStore,
    DEFAULT_MAX_STEPS, Message, Role, RunOutcome, SecretString, SessionRecord, Storage,
    StoredMessage, TokenUsage, TraceEntry, TurnRequest,
};
use provider_anthropic::AnthropicProvider;
use tauri::ipc::Channel;

use crate::config::{
    ConnectionConfig, DEFAULT_PROVIDER, load_connection_config_or_default,
    save_connection_config_atomic, validate_base_url, validate_model,
};
use crate::dto::{
    CancelRunAck, CancelRunInput, ChatStreamEnvelope, ChatStreamEvent, IpcError, IpcErrorCode,
    PlatformDto, RunFinishedOutcomeDto, RuntimeStatusDto, SaveConnectionConfigInput,
    SendMessageInput, StartRunAck, TokenUsageDto, project_agent_event, redact_sensitive_text,
    to_ipc_error,
};
use crate::keychain::KeychainCredentialStore;

const SESSION_TITLE_MAX_CHARS: usize = 48;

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

impl Storage for InMemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session.id", &session.id)?;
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
            list.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then(a.id.cmp(&b.id)));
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
}

#[derive(Debug)]
struct ActiveRun {
    run_id: String,
    cancel: CancelSource,
}

/// 按 `session_id` 互斥的活跃运行登记表（同步锁确保可在 `Drop` 中无阻塞释放）。
#[derive(Debug, Default)]
pub struct RunRegistry {
    active: Mutex<HashMap<String, ActiveRun>>,
}

impl RunRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 抢占指定会话的运行槽位；若该会话已有活跃运行，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire(&self, session_id: &str, run_id: &str) -> Result<CancelSource, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.contains_key(session_id) {
            return Err(IpcError::run_already_active(format!(
                "会话 `{session_id}` 已有正在进行的运行"
            )));
        }
        let cancel = CancelSource::new();
        guard.insert(
            session_id.to_owned(),
            ActiveRun {
                run_id: run_id.to_owned(),
                cancel: cancel.clone(),
            },
        );
        Ok(cancel)
    }

    /// 仅当登记的 `run_id` 匹配时释放会话锁，避免旧运行误删新运行槽位。
    pub fn release(&self, session_id: &str, run_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard
            .get(session_id)
            .is_some_and(|entry| entry.run_id == run_id)
        {
            guard.remove(session_id);
        }
    }

    /// 触发目标活跃运行的取消信号（幂等）；未找到或 `run_id` 不匹配时返回 `false`。
    #[must_use]
    pub fn cancel(&self, session_id: &str, run_id: Option<&str>) -> bool {
        let target = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(session_id).and_then(|entry| {
                let id_matches = run_id.is_none_or(|expected| entry.run_id == expected);
                id_matches.then(|| entry.cancel.clone())
            })
        };
        if let Some(cancel) = target {
            cancel.cancel();
            true
        } else {
            false
        }
    }

    /// 查询指定会话当前是否被活跃运行占用。
    #[must_use]
    pub fn is_active(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.contains_key(session_id)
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
    runs: Arc<RunRegistry>,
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
            runs: Arc::new(RunRegistry::new()),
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

        let cancel_source = self.runs.try_acquire(&session_id, &run_id)?;
        let config_snapshot = self.config_snapshot();

        if is_new_session {
            let now = now_unix_ms();
            let record = SessionRecord {
                id: session_id.clone(),
                title: derive_session_title(&input.content),
                model: Some(config_snapshot.model.clone()),
                created_at_ms: now,
                updated_at_ms: now,
            };
            if let Err(err) = self.storage.create_session(record).await {
                self.runs.release(&session_id, &run_id);
                return Err(to_ipc_error(&err));
            }
        }

        let provider = Arc::new(AnthropicProvider::with_client(
            config_snapshot.to_anthropic_config(),
            Arc::clone(&self.credentials),
            self.http_client.clone(),
        ));
        let agent_runtime = AgentRuntime::new(provider).with_storage(Arc::clone(&self.storage));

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

        Ok((StartRunAck { session_id, run_id }, join_handle))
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
