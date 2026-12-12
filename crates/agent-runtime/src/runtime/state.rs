//! `ChatRuntime` 的 4 个组合式内部子状态/服务（ADR-0024 第 1 节）：
//! - [`RuntimeConfigState`]：配置路径、内存快照、写锁屏障与阻塞原子写盘；
//! - [`SessionExecutionState`]：会话存储、运行槽位登记表与单调 ID 分配；
//! - [`RuntimeApprovalState`]：会话内存“始终允许”授权存储与附加不可变策略规则；
//! - [`RuntimeOrchestrator`]：凭据存储、上下文插件、附加工具、shell 探测与共享 HTTP 客户端。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use agent_core::{
    CancelSource, CancelToken, Context, CredentialStore, Hook, ModelProvider, Storage, Tool,
    lock_unpoisoned, now_unix_ms, read_unpoisoned, write_unpoisoned,
};
use approval_policy::PolicyRule;
use context_manager::ContextManagerPlugin;
use provider_anthropic::AnthropicProvider;
use provider_openai_chat::OpenAiChatProvider;
use provider_openai_responses::OpenAiResponsesProvider;
use terminal_pty::{
    HostShellProbe, PtyManager, ResolvedShell, ShellPreference, ShellProbe, resolve_shell,
};

use crate::approval::SessionApprovalStore;
use crate::config_store::ConfigPaths;
use crate::dto::{IpcError, ProtocolKindDto, TerminalShellPreferenceDto, to_ipc_error};
use crate::policy_config::{
    PersistentPolicyConfig, load_policy_config_or_default, save_policy_config_atomic,
};
use crate::provider_config::{
    ProviderStoreConfig, load_provider_store_or_default, save_provider_store_atomic,
};
use crate::provider_presets::ResolvedConnection;
use crate::settings_config::{
    AppSettingsConfig, MAX_MAX_STEPS, MIN_MAX_STEPS, load_settings_config_or_default,
    save_settings_config_atomic,
};

use super::memory_storage::InMemoryStorage;
use super::registry::RunRegistry;

/// 配置与写锁域：管理三份 JSON 配置文件的路径、内存快照及串行写锁屏障。
pub(super) struct RuntimeConfigState {
    providers_path: PathBuf,
    providers: RwLock<ProviderStoreConfig>,
    providers_write_lock: tokio::sync::Mutex<()>,
    settings_path: PathBuf,
    settings: RwLock<AppSettingsConfig>,
    settings_write_lock: tokio::sync::Mutex<()>,
    policy_path: PathBuf,
    policy: RwLock<PersistentPolicyConfig>,
    policy_write_lock: tokio::sync::Mutex<()>,
}

impl RuntimeConfigState {
    pub(super) fn load(config_dir: &Path) -> Self {
        let paths = ConfigPaths::in_dir(config_dir);
        let initial_providers = load_provider_store_or_default(&paths.providers);
        let initial_settings = load_settings_config_or_default(&paths.settings);
        let initial_policy = load_policy_config_or_default(&paths.policy);
        Self {
            providers_path: paths.providers,
            providers: RwLock::new(initial_providers),
            providers_write_lock: tokio::sync::Mutex::new(()),
            settings_path: paths.settings,
            settings: RwLock::new(initial_settings),
            settings_write_lock: tokio::sync::Mutex::new(()),
            policy_path: paths.policy,
            policy: RwLock::new(initial_policy),
            policy_write_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub(super) fn providers_path(&self) -> &Path {
        &self.providers_path
    }

    pub(super) fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    pub(super) fn policy_path(&self) -> &Path {
        &self.policy_path
    }

    /// 返回用于未绑定工作区会话的策略锚点目录（优先使用已存在的配置目录，否则回退系统临时目录）。
    pub(super) fn unbound_policy_anchor_dir(&self) -> String {
        if let Some(parent) = self.policy_path.parent()
            && parent.is_dir()
        {
            return parent.to_string_lossy().into_owned();
        }
        std::env::temp_dir().to_string_lossy().into_owned()
    }

    /// 计算受控会话级 `exec` 超限溢写日志隔离目录（位于系统临时目录且按实例配置哈希分桶）。
    pub(super) fn session_exec_log_dir(&self, session_id: &str) -> PathBuf {
        let mut sanitized: String = session_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        sanitized.truncate(64);
        if sanitized.is_empty() {
            sanitized.push_str("session");
        }
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self.policy_path.to_string_lossy().as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        std::env::temp_dir()
            .join("zach-agent-exec-logs")
            .join(format!("{hash:016x}_{sanitized}"))
    }

    pub(super) fn replace_policy_path(&mut self, policy_path: PathBuf) {
        let loaded = load_policy_config_or_default(&policy_path);
        self.policy_path = policy_path;
        self.policy = RwLock::new(loaded);
    }

    pub(super) fn set_max_steps_in_memory(&self, max_steps: u32) {
        let clamped = max_steps.clamp(MIN_MAX_STEPS, MAX_MAX_STEPS);
        write_unpoisoned(&self.settings).max_steps = Some(clamped);
    }

    pub(super) fn providers_snapshot(&self) -> ProviderStoreConfig {
        read_unpoisoned(&self.providers).clone()
    }

    pub(super) fn settings_snapshot(&self) -> AppSettingsConfig {
        read_unpoisoned(&self.settings).clone()
    }

    pub(super) fn policy_snapshot(&self) -> PersistentPolicyConfig {
        read_unpoisoned(&self.policy).clone()
    }

    pub(super) async fn lock_providers_write(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.providers_write_lock.lock().await
    }

    pub(super) async fn lock_settings_write(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.settings_write_lock.lock().await
    }

    pub(super) async fn lock_policy_write(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.policy_write_lock.lock().await
    }

    /// 在调用方已持有 `providers_write_lock` 的前提下原子写盘并刷新内存快照。
    pub(super) async fn persist_providers(
        &self,
        _write_guard: &tokio::sync::MutexGuard<'_, ()>,
        validated_store: ProviderStoreConfig,
    ) -> Result<(), IpcError> {
        let path = self.providers_path.clone();
        let store_for_disk = validated_store.clone();
        tokio::task::spawn_blocking(move || save_provider_store_atomic(&path, &store_for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存服务商配置后台任务异常终止"))??;

        let mut guard = write_unpoisoned(&self.providers);
        *guard = validated_store;
        Ok(())
    }

    /// 在调用方已持有 `settings_write_lock` 的前提下原子写盘并刷新内存快照。
    pub(super) async fn persist_settings(
        &self,
        _write_guard: &tokio::sync::MutexGuard<'_, ()>,
        validated: AppSettingsConfig,
    ) -> Result<(), IpcError> {
        let path = self.settings_path.clone();
        let for_disk = validated.clone();
        tokio::task::spawn_blocking(move || save_settings_config_atomic(&path, &for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存运行偏好配置后台任务异常终止"))??;

        let mut guard = write_unpoisoned(&self.settings);
        *guard = validated;
        Ok(())
    }

    /// 在调用方已持有 `policy_write_lock` 的前提下原子写盘并刷新内存快照。
    pub(super) async fn persist_policy(
        &self,
        _write_guard: &tokio::sync::MutexGuard<'_, ()>,
        validated: PersistentPolicyConfig,
    ) -> Result<(), IpcError> {
        let path = self.policy_path.clone();
        let for_disk = validated.clone();
        tokio::task::spawn_blocking(move || save_policy_config_atomic(&path, &for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存安全策略后台任务异常终止"))??;

        let mut guard = write_unpoisoned(&self.policy);
        *guard = validated;
        Ok(())
    }
}

/// 会话与执行槽位域：管理底层会话存储、互斥槽位登记表与进程内单调 ID 分配。
pub(super) struct SessionExecutionState {
    storage: Arc<dyn Storage>,
    runs: Arc<RunRegistry>,
    id_counter: AtomicU64,
}

impl SessionExecutionState {
    pub(super) fn new() -> Self {
        Self {
            storage: Arc::new(InMemoryStorage::new()),
            runs: Arc::new(RunRegistry::new()),
            id_counter: AtomicU64::new(1),
        }
    }

    pub(super) fn set_storage(&mut self, storage: Arc<dyn Storage>) {
        self.storage = storage;
    }

    pub(super) fn storage(&self) -> &Arc<dyn Storage> {
        &self.storage
    }

    pub(super) fn runs(&self) -> &Arc<RunRegistry> {
        &self.runs
    }

    pub(super) fn is_active(&self, session_id: &str) -> bool {
        self.runs.is_active(session_id)
    }

    pub(super) fn next_id(&self, prefix: &str) -> String {
        let seq = self.id_counter.fetch_add(1, Ordering::Relaxed);
        let ts = now_unix_ms();
        format!("{prefix}-{ts}-{seq}")
    }
}

/// 审批域：管理会话内内存“始终允许”存储与附加不可变基线规则。
pub(super) struct RuntimeApprovalState {
    session_approvals: Arc<SessionApprovalStore>,
    extra_policy_rules: Vec<PolicyRule>,
}

impl RuntimeApprovalState {
    pub(super) fn new() -> Self {
        Self {
            session_approvals: Arc::new(SessionApprovalStore::new()),
            extra_policy_rules: Vec::new(),
        }
    }

    pub(super) fn set_extra_policy_rules(&mut self, rules: Vec<PolicyRule>) {
        self.extra_policy_rules = rules;
    }

    pub(super) fn session_approvals(&self) -> &Arc<SessionApprovalStore> {
        &self.session_approvals
    }

    pub(super) fn extra_policy_rules(&self) -> &[PolicyRule] {
        &self.extra_policy_rules
    }

    pub(super) fn clear_session(&self, session_id: &str) {
        self.session_approvals.clear_session(session_id);
    }

    pub(super) fn clear_all(&self) {
        self.session_approvals.clear_all();
    }
}

struct TerminalWatchCancellation {
    global: CancelSource,
    active_watcher: Option<CancelSource>,
}

impl TerminalWatchCancellation {
    fn new() -> Self {
        Self {
            global: CancelSource::new(),
            active_watcher: None,
        }
    }
}

/// 运行编排与外部客户端域：托管凭据存储、上下文预算插件、附加工具、shell 探测、真 PTY 管理器与共享 HTTP 客户端。
pub(super) struct RuntimeOrchestrator {
    credentials: Arc<dyn CredentialStore>,
    context: Arc<dyn Context>,
    tools: Vec<Arc<dyn Tool>>,
    hooks: Vec<Arc<dyn Hook>>,
    shell_probe: Arc<dyn ShellProbe>,
    pty: Arc<PtyManager>,
    terminal_watch_cancel: Mutex<TerminalWatchCancellation>,
    http_client: reqwest::Client,
}

impl RuntimeOrchestrator {
    pub(super) fn new(credentials: Arc<dyn CredentialStore>, http_client: reqwest::Client) -> Self {
        Self {
            credentials,
            context: Arc::new(ContextManagerPlugin::default()),
            tools: Vec::new(),
            hooks: Vec::new(),
            shell_probe: Arc::new(HostShellProbe),
            pty: Arc::new(PtyManager::new()),
            terminal_watch_cancel: Mutex::new(TerminalWatchCancellation::new()),
            http_client,
        }
    }

    pub(super) fn set_context(&mut self, context: Arc<dyn Context>) {
        self.context = context;
    }

    pub(super) fn set_tools(&mut self, tools: Vec<Arc<dyn Tool>>) {
        self.tools = tools;
    }

    pub(super) fn set_hooks(&mut self, hooks: Vec<Arc<dyn Hook>>) {
        self.hooks = hooks;
    }

    pub(super) fn set_shell_probe(&mut self, probe: Arc<dyn ShellProbe>) {
        self.shell_probe = probe;
    }

    pub(super) fn set_pty_manager(&mut self, pty: Arc<PtyManager>) {
        self.pty = pty;
    }

    pub(super) fn credentials(&self) -> &Arc<dyn CredentialStore> {
        &self.credentials
    }

    pub(super) fn context(&self) -> &Arc<dyn Context> {
        &self.context
    }

    pub(super) fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    pub(super) fn hooks(&self) -> &[Arc<dyn Hook>] {
        &self.hooks
    }

    pub(super) fn shell_probe(&self) -> &Arc<dyn ShellProbe> {
        &self.shell_probe
    }

    pub(super) fn pty(&self) -> &Arc<PtyManager> {
        &self.pty
    }

    pub(super) fn terminal_watch_cancel_token(&self) -> CancelToken {
        lock_unpoisoned(&self.terminal_watch_cancel).global.token()
    }

    /// 为新一次 `terminal_watch_status` 订阅签发“单代替换取消令牌 + 全局关闭取消令牌”，
    /// 并在锁外先取消上一代活跃 watcher，防止前端重挂载或重复订阅时旧任务在后台堆积。
    pub(super) fn begin_terminal_status_watch(&self) -> (CancelToken, CancelToken) {
        let next = CancelSource::new();
        let watcher_token = next.token();
        let (prev_watcher, shutdown_token) = {
            let mut state = lock_unpoisoned(&self.terminal_watch_cancel);
            let prev = state.active_watcher.replace(next);
            let shutdown = state.global.token();
            (prev, shutdown)
        };
        if let Some(prev) = prev_watcher {
            prev.cancel();
        }
        (watcher_token, shutdown_token)
    }

    /// 显式关闭全部活跃 PTY 会话并取消全部状态监听与流转发任务（供 `RunEvent::Exit` 与 Drop 复用）。
    pub(super) fn shutdown_terminals(&self) {
        self.pty.shutdown_all();
        let (prev_global, prev_watcher) = {
            let mut state = lock_unpoisoned(&self.terminal_watch_cancel);
            let prev_global = std::mem::replace(&mut state.global, CancelSource::new());
            let prev_watcher = state.active_watcher.take();
            (prev_global, prev_watcher)
        };
        if let Some(watcher) = prev_watcher {
            watcher.cancel();
        }
        prev_global.cancel();
    }

    /// 基于统一解析结果 [`ResolvedConnection`] 构造对应协议适配器（ADR-0021 第 3、4 节）。
    pub(super) fn build_provider_for_connection(
        &self,
        profile_id: &str,
        credential_key: String,
        resolved: &ResolvedConnection,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Arc<dyn ModelProvider>, IpcError> {
        match resolved.protocol {
            ProtocolKindDto::AnthropicMessages => {
                let config = resolved
                    .to_anthropic_config(Some(profile_id), credential_key)
                    .ok_or_else(|| IpcError::internal_error("解析协议与 Anthropic 适配器不匹配"))?;
                Ok(Arc::new(AnthropicProvider::with_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let config = resolved
                    .to_openai_chat_config(Some(profile_id), credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Chat 适配器不匹配")
                    })?;
                Ok(Arc::new(OpenAiChatProvider::with_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiResponses => {
                let config = resolved
                    .to_openai_responses_config(Some(profile_id), credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Responses 适配器不匹配")
                    })?;
                Ok(Arc::new(OpenAiResponsesProvider::with_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                )))
            }
        }
    }

    /// 基于已解析连接与指定凭据存储拉取上游模型列表（供 `sync_provider_models` 与 `refresh_provider_models` 复用）。
    pub(super) async fn fetch_models_for_connection(
        &self,
        resolved: &ResolvedConnection,
        credentials: Arc<dyn CredentialStore>,
        credential_key: String,
    ) -> Result<Vec<String>, IpcError> {
        let cancel = CancelSource::new();
        match resolved.protocol {
            ProtocolKindDto::AnthropicMessages => {
                let config = resolved
                    .to_anthropic_config(None, credential_key)
                    .ok_or_else(|| IpcError::internal_error("解析协议与 Anthropic 适配器不匹配"))?;
                let provider =
                    AnthropicProvider::with_client(config, credentials, self.http_client.clone());
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let config = resolved
                    .to_openai_chat_config(None, credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Chat 适配器不匹配")
                    })?;
                let provider =
                    OpenAiChatProvider::with_client(config, credentials, self.http_client.clone());
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiResponses => {
                let config = resolved
                    .to_openai_responses_config(None, credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Responses 适配器不匹配")
                    })?;
                let provider = OpenAiResponsesProvider::with_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
        }
    }

    /// 供每轮开始时按本轮偏好快照解析一次 shell（不可用时按自动回退，不改写 `settings.json`，放入阻塞线程池执行）。
    pub(super) async fn resolve_turn_shell_snapshot(
        &self,
        preference: Option<TerminalShellPreferenceDto>,
    ) -> Result<Option<ResolvedShell>, IpcError> {
        let pref = preference.map_or(ShellPreference::Auto, ShellPreference::from);
        let probe = Arc::clone(&self.shell_probe);
        tokio::task::spawn_blocking(move || resolve_shell(pref, probe.as_ref()).resolved)
            .await
            .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))
    }
}

impl Drop for RuntimeOrchestrator {
    fn drop(&mut self) {
        self.shutdown_terminals();
    }
}
