//! `ChatRuntime` 的内部子状态/服务（ADR-0024 第 1 节、ADR-0029 第 1 节）：
//! - [`RuntimeConfigState`]：配置路径、内存快照、写锁屏障与阻塞原子写盘；
//! - [`SessionExecutionState`]：会话存储、运行槽位登记表与单调 ID 分配；
//! - [`RuntimeApprovalState`]：会话内存“记住”信任存储 `SessionTrust`；
//! - [`RuntimeOrchestrator`]：凭据存储、上下文插件、附加工具与共享 HTTP 客户端（终端专属状态已独立收口为 [`super::TerminalOrchestrator`]）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelSource, Context, CredentialStore, Hook, ModelProvider, RetrySleeper, Storage,
    Tool, now_unix_ms, read_unpoisoned, write_unpoisoned,
};
use context_manager::ContextManagerPlugin;
use provider_anthropic::AnthropicProvider;
use provider_common::ResettableHttpClient;
use provider_openai_chat::OpenAiChatProvider;
use provider_openai_responses::OpenAiResponsesProvider;

use crate::approval::SessionTrust;
use crate::config_store::ConfigPaths;
use crate::default_model::apply_default_model_to_store;
use crate::dto::{IpcError, ProtocolKindDto, ReasoningEffortDto, to_ipc_error};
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
use super::provider_builders;
use super::registry::RunRegistry;

/// 配置与写锁域：管理三份 JSON 配置文件的路径、内存快照、写锁屏障及进程内运行态思考等级。
pub(super) struct RuntimeConfigState {
    config_dir: PathBuf,
    providers_path: PathBuf,
    providers: RwLock<ProviderStoreConfig>,
    providers_write_lock: tokio::sync::Mutex<()>,
    settings_path: PathBuf,
    settings: RwLock<AppSettingsConfig>,
    settings_write_lock: tokio::sync::Mutex<()>,
    runtime_reasoning_effort: RwLock<Option<ReasoningEffortDto>>,
    policy_path: PathBuf,
    policy: Arc<RwLock<PersistentPolicyConfig>>,
    policy_write_lock: tokio::sync::Mutex<()>,
    prompt_assets_write_lock: tokio::sync::Mutex<()>,
}

impl RuntimeConfigState {
    pub(super) fn load(config_dir: &Path) -> Self {
        let paths = ConfigPaths::in_dir(config_dir);
        let mut initial_providers = load_provider_store_or_default(&paths.providers);
        // 启动阶段仅在内存中按默认模型策略解析活跃槽位，不产生磁盘写入以维持空配置目录隔离（T-147）。
        apply_default_model_to_store(&mut initial_providers);
        let initial_settings = load_settings_config_or_default(&paths.settings);
        let initial_runtime_effort = initial_settings.default_reasoning_effort;
        let initial_policy = load_policy_config_or_default(&paths.policy);
        Self {
            config_dir: config_dir.to_path_buf(),
            providers_path: paths.providers,
            providers: RwLock::new(initial_providers),
            providers_write_lock: tokio::sync::Mutex::new(()),
            settings_path: paths.settings,
            settings: RwLock::new(initial_settings),
            settings_write_lock: tokio::sync::Mutex::new(()),
            runtime_reasoning_effort: RwLock::new(initial_runtime_effort),
            policy_path: paths.policy,
            policy: Arc::new(RwLock::new(initial_policy)),
            policy_write_lock: tokio::sync::Mutex::new(()),
            prompt_assets_write_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub(super) fn config_dir(&self) -> &Path {
        &self.config_dir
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

    pub(super) fn policy_handle(&self) -> Arc<RwLock<PersistentPolicyConfig>> {
        Arc::clone(&self.policy)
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
        *write_unpoisoned(&self.policy) = loaded;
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

    pub(super) fn runtime_reasoning_effort(&self) -> Option<ReasoningEffortDto> {
        *read_unpoisoned(&self.runtime_reasoning_effort)
    }

    pub(super) fn set_runtime_reasoning_effort(&self, effort: Option<ReasoningEffortDto>) {
        *write_unpoisoned(&self.runtime_reasoning_effort) = effort;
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

    /// 串行化本地提示词资产写入/删除/导入/目录创建与设置引用校验（与 `settings_write_lock` 严格保序：`prompt_assets` 先于 `settings`）。
    pub(super) async fn lock_prompt_assets_write(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.prompt_assets_write_lock.lock().await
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

    pub(super) fn active_session_ids(&self) -> Vec<String> {
        self.runs.active_session_ids()
    }

    pub(super) fn next_id(&self, prefix: &str) -> String {
        let seq = self.id_counter.fetch_add(1, Ordering::Relaxed);
        let ts = now_unix_ms();
        format!("{prefix}-{ts}-{seq}")
    }
}

/// 审批域：管理会话内内存“记住”信任存储。
pub(super) struct RuntimeApprovalState {
    session_trust: Arc<SessionTrust>,
}

impl RuntimeApprovalState {
    pub(super) fn new() -> Self {
        Self {
            session_trust: Arc::new(SessionTrust::new()),
        }
    }

    pub(super) fn session_trust(&self) -> &Arc<SessionTrust> {
        &self.session_trust
    }

    pub(super) fn clear_session(&self, session_id: &str) {
        self.session_trust.clear_session(session_id);
    }

    pub(super) fn clear_all(&self) {
        self.session_trust.clear_all();
    }
}

/// 基于 `tokio::time::sleep` 的退避休眠实现，注入主循环 `AgentRuntime` 与 `ContextManagerPlugin`。
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct TokioRetrySleeper;

impl RetrySleeper for TokioRetrySleeper {
    fn sleep(&self, delay: Duration) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
        })
    }
}

/// 运行编排与外部客户端域：托管凭据存储、上下文预算插件、附加工具、钩子与可重置共享 HTTP 客户端。
pub(super) struct RuntimeOrchestrator {
    credentials: Arc<dyn CredentialStore>,
    context: Arc<dyn Context>,
    tools: Vec<Arc<dyn Tool>>,
    hooks: Vec<Arc<dyn Hook>>,
    http_client: ResettableHttpClient,
    retry_sleeper: Arc<dyn RetrySleeper>,
    custom_context: bool,
}

impl RuntimeOrchestrator {
    pub(super) fn new(
        credentials: Arc<dyn CredentialStore>,
        http_client: ResettableHttpClient,
    ) -> Self {
        let retry_sleeper: Arc<dyn RetrySleeper> = Arc::new(TokioRetrySleeper);
        Self {
            credentials,
            context: Arc::new(
                ContextManagerPlugin::default().with_retry_sleeper(Arc::clone(&retry_sleeper)),
            ),
            tools: Vec::new(),
            hooks: Vec::new(),
            http_client,
            retry_sleeper,
            custom_context: false,
        }
    }

    pub(super) fn set_context(&mut self, context: Arc<dyn Context>) {
        self.context = context;
        self.custom_context = true;
    }

    pub(super) fn set_retry_sleeper(&mut self, sleeper: Arc<dyn RetrySleeper>) {
        self.retry_sleeper = Arc::clone(&sleeper);
        if !self.custom_context {
            self.context = Arc::new(ContextManagerPlugin::default().with_retry_sleeper(sleeper));
        }
    }

    pub(super) fn retry_sleeper(&self) -> &Arc<dyn RetrySleeper> {
        &self.retry_sleeper
    }

    #[cfg(test)]
    pub(super) fn http_client(&self) -> &ResettableHttpClient {
        &self.http_client
    }

    pub(super) fn set_tools(&mut self, tools: Vec<Arc<dyn Tool>>) {
        self.tools = tools;
    }

    pub(super) fn set_hooks(&mut self, hooks: Vec<Arc<dyn Hook>>) {
        self.hooks = hooks;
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
                let config = provider_builders::to_anthropic_config(
                    resolved,
                    Some(profile_id),
                    credential_key,
                )
                .ok_or_else(|| IpcError::internal_error("解析协议与 Anthropic 适配器不匹配"))?;
                Ok(Arc::new(AnthropicProvider::with_resettable_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let config = provider_builders::to_openai_chat_config(
                    resolved,
                    Some(profile_id),
                    credential_key,
                )
                .ok_or_else(|| IpcError::internal_error("解析协议与 OpenAI Chat 适配器不匹配"))?;
                Ok(Arc::new(OpenAiChatProvider::with_resettable_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiResponses => {
                let config = provider_builders::to_openai_responses_config(
                    resolved,
                    Some(profile_id),
                    credential_key,
                )
                .ok_or_else(|| {
                    IpcError::internal_error("解析协议与 OpenAI Responses 适配器不匹配")
                })?;
                Ok(Arc::new(OpenAiResponsesProvider::with_resettable_client(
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
                let config = provider_builders::to_anthropic_config(resolved, None, credential_key)
                    .ok_or_else(|| IpcError::internal_error("解析协议与 Anthropic 适配器不匹配"))?;
                let provider = AnthropicProvider::with_resettable_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let config =
                    provider_builders::to_openai_chat_config(resolved, None, credential_key)
                        .ok_or_else(|| {
                            IpcError::internal_error("解析协议与 OpenAI Chat 适配器不匹配")
                        })?;
                let provider = OpenAiChatProvider::with_resettable_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiResponses => {
                let config =
                    provider_builders::to_openai_responses_config(resolved, None, credential_key)
                        .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Responses 适配器不匹配")
                    })?;
                let provider = OpenAiResponsesProvider::with_resettable_client(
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
}
