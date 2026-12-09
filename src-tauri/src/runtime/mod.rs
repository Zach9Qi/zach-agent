//! 桌面壳对话运行时：`InMemoryStorage`、`RunRegistry` 与 `ChatRuntime`。
//!
//! 职责：
//! - 维护多 Provider 连接配置、持久化安全策略与会话生命周期；
//! - 按 `session_id` 互斥控制并发运行，并严格保证“先释放槽位与审批锁、再发唯一 1 次 `run_finished`”；
//! - 通过 RAII Drop Guard 在预抢占失败/取消或后台任务 panic / abort 时自动回收槽位与审批锁。

mod approval_flow;
mod memory_storage;
mod model_probe;
mod model_sync;
mod profile_ops;
mod progress;
mod registry;
mod rewind_ops;
mod session_ops;
mod snapshot_hook;
mod terminal_ops;
mod turn_runner;

#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_core::{Context, CoreError, CredentialStore, Storage, Tool};
use approval_policy::PolicyRule;
use context_budget::ContextBudgetPlugin;
use tool_terminal::{HostShellProbe, ShellProbe};

use crate::approval::SessionApprovalStore;
use crate::config_store::ConfigPaths;
use crate::keychain::KeychainCredentialStore;
use crate::policy_config::{PersistentPolicyConfig, load_policy_config_or_default};
use crate::provider_config::{ProviderStoreConfig, load_provider_store_or_default};
use crate::settings_config::{
    AppSettingsConfig, MAX_MAX_STEPS, MIN_MAX_STEPS, load_settings_config_or_default,
};

pub use memory_storage::InMemoryStorage;
pub use progress::LiveModelProgressTracker;
pub use registry::{DeleteSlotGuard, RewindSlotGuard, RunRegistry, WorkspaceSlotGuard};
pub use snapshot_hook::TurnFileSnapshotHook;

/// 单文件 SQLite 数据库文件名（存放于 `app_data_dir` 下，与 `app_config_dir` 下的配置文件分离）。
pub const DATABASE_FILENAME: &str = "zach-agent.sqlite";

/// Tauri 桌面壳托管的对话运行时（多配置三协议路由、钥匙串隔离、通用运行偏好与持久化安全策略）。
pub struct ChatRuntime {
    providers_path: PathBuf,
    providers: RwLock<ProviderStoreConfig>,
    providers_write_lock: tokio::sync::Mutex<()>,
    settings_path: PathBuf,
    settings: RwLock<AppSettingsConfig>,
    settings_write_lock: tokio::sync::Mutex<()>,
    policy_path: PathBuf,
    policy: RwLock<PersistentPolicyConfig>,
    policy_write_lock: tokio::sync::Mutex<()>,
    credentials: Arc<dyn CredentialStore>,
    storage: Arc<dyn Storage>,
    context: Arc<dyn Context>,
    tools: Vec<Arc<dyn Tool>>,
    extra_policy_rules: Vec<PolicyRule>,
    runs: Arc<RunRegistry>,
    session_approvals: Arc<SessionApprovalStore>,
    shell_probe: Arc<dyn ShellProbe>,
    http_client: reqwest::Client,
    id_counter: AtomicU64,
}

impl fmt::Debug for ChatRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let providers = self.providers_snapshot();
        let settings = self.settings_snapshot();
        f.debug_struct("ChatRuntime")
            .field("providers_path", &self.providers_path)
            .field("settings_path", &self.settings_path)
            .field("policy_path", &self.policy_path)
            .field("active_profile_id", &providers.active_profile_id)
            .field("active_model", &providers.active_model)
            .field("profile_count", &providers.profiles.len())
            .field("max_steps", &settings.max_steps)
            .field("tool_count", &self.tools.len())
            .finish_non_exhaustive()
    }
}

impl ChatRuntime {
    /// 使用系统钥匙串、共享 `reqwest::Client` 与内存会话存储构造生产运行时。
    pub fn new(config_dir: PathBuf) -> Result<Self, CoreError> {
        let http_client =
            reqwest::Client::builder()
                .build()
                .map_err(|err| CoreError::Internal {
                    message: format!("构造共享 HTTP 客户端失败: {err}"),
                })?;
        let credentials: Arc<dyn CredentialStore> = Arc::new(KeychainCredentialStore::new());
        Self::with_components(config_dir, credentials, http_client)
    }

    /// 注入自定义配置目录、凭据存储与 HTTP 客户端（解析同目录下 `providers.json`/`settings.json`/`policy.json`，供测试隔离宿主机钥匙串与代理）。
    pub fn with_components(
        config_dir: PathBuf,
        credentials: Arc<dyn CredentialStore>,
        http_client: reqwest::Client,
    ) -> Result<Self, CoreError> {
        let paths = ConfigPaths::in_dir(&config_dir);
        let initial_providers = load_provider_store_or_default(&paths.providers);
        let initial_settings = load_settings_config_or_default(&paths.settings);
        let initial_policy = load_policy_config_or_default(&paths.policy);
        Ok(Self {
            providers_path: paths.providers,
            providers: RwLock::new(initial_providers),
            providers_write_lock: tokio::sync::Mutex::new(()),
            settings_path: paths.settings,
            settings: RwLock::new(initial_settings),
            settings_write_lock: tokio::sync::Mutex::new(()),
            policy_path: paths.policy,
            policy: RwLock::new(initial_policy),
            policy_write_lock: tokio::sync::Mutex::new(()),
            credentials,
            storage: Arc::new(InMemoryStorage::new()),
            context: Arc::new(ContextBudgetPlugin::default()),
            tools: Vec::new(),
            extra_policy_rules: Vec::new(),
            runs: Arc::new(RunRegistry::new()),
            session_approvals: Arc::new(SessionApprovalStore::new()),
            shell_probe: Arc::new(HostShellProbe),
            http_client,
            id_counter: AtomicU64::new(1),
        })
    }

    /// 显式指定独立 `policy.json` 路径并重新加载持久化安全策略（供集成测试隔离）。
    #[must_use]
    pub fn with_policy_path(mut self, policy_path: PathBuf) -> Self {
        let loaded = load_policy_config_or_default(&policy_path);
        self.policy_path = policy_path;
        self.policy = RwLock::new(loaded);
        self
    }

    /// 替换底层会话存储插件（用于接入 SQLite 或故障注入测试）。
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn Storage>) -> Self {
        self.storage = storage;
        self
    }

    /// 替换上下文预算插件（默认装配 `ContextBudgetPlugin::default()`，供集成测试或扩展替换）。
    #[must_use]
    pub fn with_context(mut self, context: Arc<dyn Context>) -> Self {
        self.context = context;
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

    /// 为测试预置单轮最大 ReAct 步数上限（改写内存 `AppSettingsConfig`，钳位至 `1..=1000`；默认 `None` 表示不设上限）。
    #[must_use]
    pub fn with_max_steps(self, max_steps: u32) -> Self {
        let clamped = max_steps.clamp(MIN_MAX_STEPS, MAX_MAX_STEPS);
        self.settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .max_steps = Some(clamped);
        self
    }

    /// 为测试注入自定义终端 shell 探测实现（隔离宿主机平台、注册表与文件探测，支持运行期动态模拟卸载/安装）。
    #[must_use]
    pub fn with_shell_probe(mut self, probe: Arc<dyn ShellProbe>) -> Self {
        self.shell_probe = probe;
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

    pub(super) fn providers_snapshot(&self) -> ProviderStoreConfig {
        self.providers
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn settings_snapshot(&self) -> AppSettingsConfig {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn policy_snapshot(&self) -> PersistentPolicyConfig {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn next_id(&self, prefix: &str) -> String {
        let seq = self.id_counter.fetch_add(1, Ordering::Relaxed);
        let ts = now_unix_ms();
        format!("{prefix}-{ts}-{seq}")
    }
}

pub(super) fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
