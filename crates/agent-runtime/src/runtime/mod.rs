//! 无头对话运行时：`StreamSink`、`InMemoryStorage`、`RunRegistry`、`ToolOutputLineRedactor` 与 `ChatRuntime`。
//!
//! 职责：
//! - 维护多 Provider 连接配置、持久化安全策略与会话生命周期；
//! - 按 `session_id` 互斥控制并发运行，并严格保证“先释放槽位与审批锁、再发唯一 1 次 `run_finished`”；
//! - 通过 RAII Drop Guard 在预抢占失败/取消或后台任务 panic / abort 时自动回收槽位与审批锁。

mod approval_flow;
mod compact_ops;
mod context_support;
mod cost_support;
mod default_model_ops;
mod image_export;
mod image_hydration;
mod image_intake;
mod image_prepare;
mod memory_storage;
mod model_probe;
mod model_sync;
mod policy_ops;
mod profile_ops;
mod progress;
mod prompt_ops;
pub mod provider_builders;
mod pty_ops;
mod registry;
mod rewind_ops;
mod session_ops;
mod skill_state;
mod snapshot_hook;
mod state;
mod terminal_ops;
mod turn_runner;

#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    Context, CoreError, CredentialStore, Hook, RetrySleeper, Storage, Tool, ToolOutputChannel,
};
use provider_common::ResettableHttpClient;
use security_redact::LineRedactor;
use terminal_pty::{PtyManager, ShellProbe};

use crate::approval::SessionTrust;
use crate::dto::{ChatStreamEnvelope, TerminalRegistryEventDto, TerminalStreamEventDto};

pub use compact_ops::MAX_COMPACT_FOCUS_CHARS;
pub use image_export::{
    DecodedRgbaImage, ValidatedImageBytes, build_suggested_image_filename,
    sanitize_suggested_image_stem,
};
pub use image_intake::{intake_image_pathbufs, intake_image_paths};
pub use memory_storage::InMemoryStorage;
pub use model_probe::DEFAULT_MODEL_PROBE_TIMEOUT;
pub use progress::LiveModelProgressTracker;
pub use provider_builders::{
    to_anthropic_config, to_openai_chat_config, to_openai_responses_config,
};
pub use pty_ops::TerminalOrchestrator;
pub use registry::{
    CompactSlotGuard, DeleteSlotGuard, RewindSlotGuard, RunRegistry, WorkspaceSlotGuard,
};
pub use security_redact::{MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER};
pub use snapshot_hook::TurnFileSnapshotHook;

use state::{RuntimeApprovalState, RuntimeConfigState, RuntimeOrchestrator, SessionExecutionState};

/// 单文件 SQLite 数据库文件名（存放于 `app_data_dir` 下，与 `app_config_dir` 下的配置文件分离）。
pub const DATABASE_FILENAME: &str = "zach-agent.sqlite";

/// 宿主无关的流式对话事件下发抽象（替代 `tauri::ipc::Channel<ChatStreamEnvelope>`，ADR-0024 第 1 节）。
pub trait StreamSink: Send + Sync {
    /// 发送单条已脱敏事件信封；接收端关闭或发送失败时返回错误文本。
    fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String>;
}

/// 宿主无关的终端展示轨流式输出下发抽象（替代 `tauri::ipc::Channel<TerminalStreamEventDto>`，ADR-0026 第 3～4 节）。
pub trait TerminalStreamSink: Send + Sync {
    /// 发送单条有序终端展示轨事件；接收端关闭或发送失败时返回错误文本。
    fn send(&self, event: TerminalStreamEventDto) -> Result<(), String>;
}

/// 宿主无关的终端注册表状态推送下发抽象（替代 `tauri::ipc::Channel<TerminalRegistryEventDto>`，ADR-0026 第 4 节）。
pub trait TerminalRegistrySink: Send + Sync {
    /// 发送单条终端注册表变更事件；接收端关闭或发送失败时返回错误文本。
    fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String>;
}

/// 按 `(tool_use_id, channel)` 维护的工具实时增量输出行缓冲与跨行脱敏器，直接复用 `security_redact::LineRedactor`。
pub type ToolOutputLineRedactor = LineRedactor<(String, ToolOutputChannel)>;

/// 创建工具实时输出行级脱敏器。
#[must_use]
pub fn new_tool_output_line_redactor() -> ToolOutputLineRedactor {
    ToolOutputLineRedactor::new()
}

/// 清空单个工具调用的 `stdout`/`stderr` 行缓冲与抑制态，不补发残行。
pub fn finish_tool_output_redactor(redactor: &mut ToolOutputLineRedactor, tool_use_id: &str) {
    redactor.remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stdout));
    redactor.remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stderr));
}

/// 无头对话运行时（多配置三协议路由、凭据隔离、通用运行偏好与持久化安全策略）。
///
/// 内部组合 5 个职责清晰的子状态：配置与写锁域、会话与执行槽位域、审批域、运行编排与外部客户端域、独立终端编排域。
pub struct ChatRuntime {
    config: RuntimeConfigState,
    sessions: SessionExecutionState,
    approvals: RuntimeApprovalState,
    orchestrator: RuntimeOrchestrator,
    terminals: TerminalOrchestrator,
}

impl fmt::Debug for ChatRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let providers = self.config.providers_snapshot();
        let settings = self.config.settings_snapshot();
        f.debug_struct("ChatRuntime")
            .field("providers_path", &self.config.providers_path())
            .field("settings_path", &self.config.settings_path())
            .field("policy_path", &self.config.policy_path())
            .field("active_profile_id", &providers.active_profile_id)
            .field("active_model", &providers.active_model)
            .field("profile_count", &providers.profiles.len())
            .field("max_steps", &settings.max_steps)
            .field("tool_count", &self.orchestrator.tools().len())
            .finish_non_exhaustive()
    }
}

impl ChatRuntime {
    /// 使用外部注入的凭据存储、默认可重置 HTTP 客户端（工厂重建模式）与内存会话存储构造运行时。
    pub fn new(
        config_dir: PathBuf,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, CoreError> {
        let http_client = ResettableHttpClient::new_default()?;
        Ok(Self::with_resettable_http_client(
            config_dir,
            credentials,
            http_client,
        ))
    }

    /// 注入自定义配置目录、凭据存储与固定 HTTP 客户端（解析同目录下 `providers.json`/`settings.json`/`policy.json`，
    /// 以 `from_fixed_client` 保护单测与 `e2e_harness` 的无代理客户端不被 `reset_transport()` 覆写）。
    pub fn with_components(
        config_dir: PathBuf,
        credentials: Arc<dyn CredentialStore>,
        http_client: reqwest::Client,
    ) -> Result<Self, CoreError> {
        Ok(Self::with_resettable_http_client(
            config_dir,
            credentials,
            ResettableHttpClient::from_fixed_client(http_client),
        ))
    }

    fn with_resettable_http_client(
        config_dir: PathBuf,
        credentials: Arc<dyn CredentialStore>,
        http_client: ResettableHttpClient,
    ) -> Self {
        Self {
            config: RuntimeConfigState::load(&config_dir),
            sessions: SessionExecutionState::new(),
            approvals: RuntimeApprovalState::new(),
            orchestrator: RuntimeOrchestrator::new(credentials, http_client),
            terminals: TerminalOrchestrator::default(),
        }
    }

    /// 显式指定独立 `policy.json` 路径并重新加载持久化安全策略（供集成测试隔离）。
    #[must_use]
    pub fn with_policy_path(mut self, policy_path: PathBuf) -> Self {
        self.config.replace_policy_path(policy_path);
        self
    }

    /// 替换底层会话存储插件（用于接入 SQLite 或故障注入测试）。
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn Storage>) -> Self {
        self.sessions.set_storage(storage);
        self
    }

    /// 替换上下文管理插件（默认装配 `ContextManagerPlugin::default()`，供集成测试或扩展替换）。
    #[must_use]
    pub fn with_context(mut self, context: Arc<dyn Context>) -> Self {
        self.orchestrator.set_context(context);
        self
    }

    /// 替换重试退避休眠实现（默认注入 `TokioRetrySleeper`；测试可注入空休眠避免真实等待）。
    #[must_use]
    pub fn with_retry_sleeper(mut self, sleeper: Arc<dyn RetrySleeper>) -> Self {
        self.orchestrator.set_retry_sleeper(sleeper);
        self
    }

    /// 注入可供模型调用的附加工具清单（未绑定工作区时仍可挂接 mock 工具验证 `tool_call_*` 全链路；
    /// 已绑定工作区时会在内置 `tool-fs`/`tool-terminal` 之后追加不重名的附加工具）。
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<Arc<dyn Tool>>) -> Self {
        self.orchestrator.set_tools(tools);
        self
    }

    /// 注入自定义生命周期钩子（同时作用于对话轮次 `AgentRuntime` 与手动压缩 `run_compaction`）。
    #[must_use]
    pub fn with_hooks(mut self, hooks: Vec<Arc<dyn Hook>>) -> Self {
        self.orchestrator.set_hooks(hooks);
        self
    }

    /// 为测试预置单轮最大 ReAct 步数上限（改写内存 `AppSettingsConfig`，钳位至 `1..=1000`；默认 `None` 表示不设上限）。
    #[must_use]
    pub fn with_max_steps(self, max_steps: u32) -> Self {
        self.config.set_max_steps_in_memory(max_steps);
        self
    }

    /// 为测试注入自定义终端 shell 探测实现（隔离宿主机平台、注册表与文件探测，支持运行期动态模拟卸载/安装）。
    #[must_use]
    pub fn with_shell_probe(mut self, probe: Arc<dyn ShellProbe>) -> Self {
        self.terminals.set_shell_probe(probe);
        self
    }

    /// 替换内部真 PTY 终端管理器（供测试或自定义生命周期宿主共享）。
    #[must_use]
    pub fn with_pty_manager(mut self, pty: Arc<PtyManager>) -> Self {
        self.terminals.set_pty_manager(pty);
        self
    }

    /// 返回当前托管的真 PTY 终端管理器引用。
    #[must_use]
    pub fn pty_manager(&self) -> &Arc<PtyManager> {
        self.terminals.pty()
    }

    /// 显式关闭全部活跃 PTY 会话并停止全部状态监听任务（供桌面壳 `RunEvent::Exit` 调用，ADR-0026 第 4 节）。
    pub fn shutdown_terminals(&self) {
        self.terminals.shutdown();
    }

    /// 返回当前挂载的会话存储引用。
    #[must_use]
    pub fn storage(&self) -> &Arc<dyn Storage> {
        self.sessions.storage()
    }

    /// 返回运行期内存会话信任存储引用（供集成测试核验清理与零泄漏）。
    #[must_use]
    pub fn session_trust(&self) -> &Arc<SessionTrust> {
        self.approvals.session_trust()
    }

    /// 查询指定会话当前是否被活跃运行占用。
    #[must_use]
    pub fn is_session_active(&self, session_id: &str) -> bool {
        self.sessions.is_active(session_id)
    }
}
