//! 对象安全的插件 SPI trait 与异步类型别名。
//!
//! 全部异步 trait 使用 `BoxFuture` / `BoxStream` 而非 RPITIT，
//! 以便宿主按 `Arc<dyn Trait>` 动态组合异构插件。

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cancel::CancelToken;
pub use crate::compaction::{
    ActiveSkillReinjection, CompactionHookContext, CompactionHookDecision, CompactionRequest,
};
use crate::error::CoreError;
pub use crate::ir::ToolOutput;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalMode, ApprovalPrompt, ApprovalRequest, AttachmentBlob,
    AttachmentCleanupReport, CapturedFileChange, CompactionRecord, ContextTelemetry,
    FileSnapshotRecord, LastStepUsage, Message, ModelRequest, ModelStreamEvent, NewAttachment,
    PathAccessKind, ProtocolKind, SessionAttachmentRecord, SessionRecord, StoredMessage,
    SystemPrompt, TokenUsage, ToolDefinition, TraceEntry, TurnOutcomeRecord,
};
pub use crate::progress::ToolProgress;
pub(crate) use crate::progress::{ProgressQueue, lock_queue};
use crate::records::{UserAttachmentInput, sum_recorded_cost_micro_usd};
use crate::secret::SecretString;

/// 动态分发使用的堆装箱 `Future`。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 动态分发使用的堆装箱 `Stream`。
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// 原子持久化图片附件后构造用户消息 IR 的 `'static` 回调。
pub type AttachmentMessageBuilder = Box<dyn FnOnce(&[SessionAttachmentRecord]) -> Message + Send>;

/// 模型适配器返回的统一流式事件流。
pub type ModelStream = BoxStream<'static, Result<ModelStreamEvent, CoreError>>;

/// 传给工具和 Hook 的调用上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallContext {
    pub session_id: String,
    pub step_index: u32,
    pub tool_use_id: String,
    pub tool_name: String,
    pub arguments: Value,
}

/// 传给 `Context::prepare` 的原始会话与预算输入。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextInput {
    pub session_id: String,
    pub protocol: ProtocolKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemPrompt>,
    pub history: Vec<StoredMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_compaction: Option<CompactionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_usage: Option<LastStepUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    /// `max_context_tokens` 是否来自模型目录或用户覆写的明确对齐窗口（`None` 时按 `max_context_tokens.is_some()` 推导）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens_known: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
}

/// `Context::prepare` 裁剪或组装后的模型输入上下文与水位遥测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemPrompt>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub telemetry: ContextTelemetry,
}

/// 单步模型调用成功返回权威用量后，用于推导步末精确上下文遥测的只读输入（T-128）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostModelContextInput {
    pub session_id: String,
    pub protocol: ProtocolKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemPrompt>,
    pub history: Vec<StoredMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_compaction: Option<CompactionRecord>,
    /// 本步模型刚返回的助手回复（保留尚未配对 `ToolResult` 的 `ToolUse` 块供分项估算归类）。
    pub assistant_message: Message,
    /// 本步模型返回的权威 Token 用量（调用方已保证未硬裁剪且 `input_tokens > 0`）。
    pub usage: TokenUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens_known: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
}

/// `Hook::before_tool` 返回的策略裁决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ToolHookDecision {
    Allow,
    RequireApproval(ApprovalPrompt),
    Deny { reason: String },
}

/// 模型协议适配器 SPI。
pub trait ModelProvider: Send + Sync {
    /// 适配器唯一标识（用于日志与运行时路由）。
    fn id(&self) -> &str;

    /// 该适配器所对应的上游线协议类型。
    fn protocol(&self) -> ProtocolKind;

    /// 发起一次流式模型调用；取消信号通过 `cancel` 传递。
    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>>;

    /// 重置底层传输连接池（用于断流或空闲超时重连前绕开僵死 HTTP/2 连接）。
    fn reset_transport(&self) {}
}

/// 重试退避休眠 SPI（解耦 `agent-core` / `context-manager` 与具体异步定时器运行时）。
pub trait RetrySleeper: Send + Sync {
    /// 异步等待指定退避时长；当外层因取消或跳过等待丢弃该 `Future` 时应立即终止计时。
    fn sleep(&self, delay: Duration) -> BoxFuture<'_, ()>;
}

/// 默认零等待休眠器（供纯内核单测与无异步定时器环境使用）。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopRetrySleeper;

impl RetrySleeper for NoopRetrySleeper {
    fn sleep(&self, _delay: Duration) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// 工具的能力分级（未覆写时默认 `ExternalAction`，遵守 fail-closed）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCapability {
    ReadOnly,
    WorkspaceWrite,
    ShellExec,
    #[default]
    ExternalAction,
}

/// 工具从自身入参中抽取的待检查路径及其读写语义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedPathArg {
    pub raw_path: String,
    pub access: PathAccessKind,
}

/// 传给 `Hook::before_tool` 的统一策略裁决上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeforeToolCall<'a> {
    pub session_id: &'a str,
    pub step_index: u32,
    pub tool_use_id: &'a str,
    pub tool_name: &'a str,
    pub capability: ToolCapability,
    pub paths: Vec<ExtractedPathArg>,
    pub command: Option<String>,
    pub arguments: &'a Value,
}

/// 工具插件 SPI。
pub trait Tool: Send + Sync {
    /// 暴露给模型的名称、说明与 JSON Schema。
    fn definition(&self) -> ToolDefinition;

    /// 声明该工具的能力分级；未覆写时默认返回 fail-closed 的 `ExternalAction`。
    fn capability(&self) -> ToolCapability {
        ToolCapability::ExternalAction
    }

    /// 从工具调用入参中抽取待检验的路径参数及读写语义。
    fn extract_paths(&self, _arguments: &Value) -> Vec<ExtractedPathArg> {
        Vec::new()
    }

    /// 从工具调用入参中抽取待检验的命令文本。
    fn extract_command(&self, _arguments: &Value) -> Option<String> {
        None
    }

    /// 执行工具调用；可恢复业务报错返回 `Ok(ToolOutput { is_error: true, .. })`。
    /// 执行期增量输出经 `progress.emit` 上报，最终 `ToolOutput` 仍是发给模型、写进 Trace 的唯一结果。
    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
        progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>>;
}

/// 文件变更前快照记录器 SPI（ADR-0023 第 2 节）。
///
/// 采用同步方法签名，供 `tool-fs` 在 `spawn_blocking` 写盘 `flush()` 后直接登记至运行期内存队列，
/// 避免在阻塞线程内嵌套异步运行时；调用失败必须向上传播，严禁静默吞错。
pub trait FileSnapshotRecorder: Send + Sync {
    fn record_file_change(&self, change: CapturedFileChange) -> Result<(), CoreError>;
}

/// 会话与 Trace 存储 SPI。
pub trait Storage: Send + Sync {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>>;

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>;

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>>;

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>>;

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>>;

    /// 重命名指定会话：仅更新 `title`，不修改 `updated_at_ms`。未命中返回 `Ok(None)`。
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>;

    /// 更新或清空指定会话绑定的工作区根目录：仅更新 `workspace_root`，不修改 `updated_at_ms`。
    /// 未命中返回 `Ok(None)`；`session_id` 为空或 `workspace_root` 为空/纯空白/含 `\0` 返回 `CoreError::InvalidInput`。
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>;

    /// 更新指定会话的审批模式：仅更新 `approval_mode`，不修改 `updated_at_ms`。未命中返回 `Ok(None)`。
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>;

    /// 更新或清空指定会话绑定的角色预设 ID：仅更新 `preset_id`，不修改 `updated_at_ms`。
    /// 未命中返回 `Ok(None)`；`session_id` 为空或 `preset_id` 为空/纯空白/含控制字符（含 `\0`）返回 `CoreError::InvalidInput`。
    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>;

    /// 删除指定会话及其关联消息、Trace、文件快照与回合终态记录（级联清理），返回是否实际删除。
    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>>;

    /// 写入或覆盖指定会话指定回合的显式终态记录（同 `(session_id, turn_seq)` 幂等覆盖），
    /// 并同步推进 `sessions.updated_at_ms`（ADR-0024 第 2 节）。
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    /// 加载指定会话的全部显式回合终态记录（按 `turn_seq ASC` 排序）。
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>>;

    /// 批量追加本轮文件变更前快照；同 `(session_id, turn_seq, path_key)` 仅保留首次记录（ADR-0023 第 2 节）。
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    /// 查询指定会话中 `turn_seq >= from_turn_seq` 的全部文件快照（按 `turn_seq ASC, created_at_ms ASC, id ASC` 排序）。
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>>;

    /// 追加写入一条会话压缩检查点（校验不变量、脱敏后落盘，并同步推进 `sessions.updated_at_ms`；ADR-0025 第 4 节）。
    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    /// 加载指定会话的全部压缩检查点（按 `first_kept_seq ASC, created_at_ms ASC, id ASC` 排序）。
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>>;

    /// 单事务截断指定会话自 `from_seq` 起的消息、自 `from_turn_seq` 起的 Trace/文件快照/回合终态，
    /// 以及触及截断区的压缩检查点，重算 `sessions.updated_at_ms` 后返回最新会话记录；会话不存在返回 `CoreError::InvalidInput`。
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>>;

    /// 计算指定会话已落库 Trace 步骤与压缩检查点的累计微美元费用；
    /// 至少有一条带费用记录时返回 `Ok(Some(total))`（免费 `$0` 返回 `Ok(Some(0))`），全部未定价返回 `Ok(None)`。
    fn load_session_cost_micro_usd<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<u64>, CoreError>> {
        Box::pin(async move {
            let traces = self.load_traces(session_id).await?;
            let compactions = self.load_compactions(session_id).await?;
            Ok(sum_recorded_cost_micro_usd(
                traces
                    .iter()
                    .filter_map(|entry| entry.cost_micro_usd)
                    .chain(
                        compactions
                            .iter()
                            .filter_map(|record| record.details.cost_micro_usd),
                    ),
            ))
        })
    }

    /// 批量加载所有至少含一条已定价记录的会话累计微美元费用（`session_id -> total_micro_usd`）。
    fn load_all_session_costs_micro_usd(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<String, u64>, CoreError>> {
        Box::pin(async move {
            let sessions = self.list_sessions().await?;
            let mut costs = HashMap::new();
            for session in sessions {
                if let Some(total) = self.load_session_cost_micro_usd(&session.id).await? {
                    costs.insert(session.id, total);
                }
            }
            Ok(costs)
        })
    }

    /// 无会话预暂存原图（供桌面选图/拖放直入库并刷新 `staged_at_ms` 宽限时间戳）。
    fn stage_attachment_blob(
        &self,
        _attachment: NewAttachment,
        _staged_at_ms: i64,
    ) -> BoxFuture<'_, Result<SessionAttachmentRecord, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Storage {
            message: "当前存储后端不支持图片附件预暂存".into(),
        })))
    }

    /// 单事务原子分配消息序号、按 `BlobRef` 关联或 `Inline` 落盘图片原件并写入调用方构造的用户消息。
    fn persist_user_message_with_attachments<'a>(
        &'a self,
        _session_id: &'a str,
        _attachments: Vec<UserAttachmentInput>,
        _created_at_ms: i64,
        _build_message: AttachmentMessageBuilder,
    ) -> BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Storage {
            message: "当前存储后端不支持图片附件原子落盘".into(),
        })))
    }

    /// 将无本地原件的工具图片原子外置落盘为会话媒体关联与去重原件。
    fn persist_tool_attachment<'a>(
        &'a self,
        _session_id: &'a str,
        _message_seq: u64,
        _attachment: NewAttachment,
        _created_at_ms: i64,
    ) -> BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Storage {
            message: "当前存储后端不支持工具图片附件落盘".into(),
        })))
    }

    /// 按内容寻址 `sha256` 加载附件媒体类型与原始字节（缺失返回 `Ok(None)`）。
    fn load_attachment_blob<'a>(
        &'a self,
        _sha256: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentBlob>, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Storage {
            message: "当前存储后端不支持按内容哈希加载图片附件".into(),
        })))
    }

    /// 执行总配额 LRU 淘汰与启动期 Mark-and-Sweep 孤儿/`.tmp` 清理。
    fn cleanup_attachments<'a>(
        &'a self,
        _max_total_bytes: u64,
        _running_session_ids: &'a [String],
    ) -> BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Storage {
            message: "当前存储后端不支持图片附件清理".into(),
        })))
    }
}

/// 模型调用单步/压缩微美元计费 SPI（核心不绑定外部模型目录或定价数据源）。
pub trait CostCalculator: Send + Sync {
    /// 根据请求模型名（已反映 `before_model` 改模）、权威响应模型名与实际用量计算微美元费用；
    /// 无定价配置返回 `None`，严格区分于 `$0` 免费模型返回 `Some(0)`。
    fn calculate_cost_micro_usd(
        &self,
        request_model: &str,
        effective_model: Option<&str>,
        usage: &TokenUsage,
    ) -> Option<u64>;
}

/// 上下文准备、预算裁剪与摘要压缩 SPI。
pub trait Context: Send + Sync {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>>;

    /// 生成新的检查点式滚动摘要记录；返回 `Ok(None)` 表示当前历史无安全可切分的压缩区间。
    /// 默认实现返回 `Err(CoreError::Context { .. })`。
    fn compact<'a>(
        &'a self,
        _req: CompactionRequest,
        _provider: &'a dyn ModelProvider,
        _cancel: CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        Box::pin(std::future::ready(Err(CoreError::Context {
            message: "当前上下文插件不支持会话摘要压缩".into(),
        })))
    }

    /// 在单步模型调用成功返回权威用量后，同步推导步末精确上下文遥测（`Exact` + 等比归一化六模块分布）。
    ///
    /// 默认返回 `None`，使无遥测能力的轻量实现（如 `PassThroughContext`）保持原有事件序列与零额外开销。
    fn observe_step_usage(&self, _input: PostModelContextInput) -> Option<ContextTelemetry> {
        None
    }
}

/// 生命周期拦截与观测 Hook SPI，所有方法均默认放行/空操作。
pub trait Hook: Send + Sync {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        _request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn before_tool<'a>(
        &'a self,
        _call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        Box::pin(std::future::ready(Ok(ToolHookDecision::Allow)))
    }

    fn after_tool<'a>(
        &'a self,
        _call: &'a ToolCallContext,
        _output: &'a mut ToolOutput,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn before_compact<'a>(
        &'a self,
        _ctx: &'a mut CompactionHookContext,
    ) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>> {
        Box::pin(std::future::ready(Ok(CompactionHookDecision::Continue)))
    }

    fn after_compact<'a>(&'a self, _record: &'a CompactionRecord) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }

    fn on_event<'a>(&'a self, _event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// 人工或宿主审批处理器 SPI。
pub trait ApprovalHandler: Send + Sync {
    fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>>;
}

/// 异步凭据存储 SPI（适配各平台系统钥匙串的阻塞调用）。
///
/// 约定：未配置指定 `key` 时 `get_secret` 必须返回 `Ok(None)`；
/// 仅在钥匙串后端故障或拒绝访问时返回 `Err(CoreError::Credential { .. })`。
pub trait CredentialStore: Send + Sync {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>>;

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>>;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        BeforeToolCall, BoxFuture, CancelToken, CoreError, ExtractedPathArg, Tool, ToolCallContext,
        ToolCapability, ToolDefinition, ToolOutput, ToolProgress,
    };

    struct DefaultMetadataTool;

    impl Tool for DefaultMetadataTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "undeclared_tool".to_owned(),
                description: "未覆写 capability 的外部工具".to_owned(),
                input_schema: json!({ "type": "object" }),
                strict: None,
            }
        }

        fn execute(
            &self,
            _call: ToolCallContext,
            _cancel: CancelToken,
            _progress: ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(std::future::ready(Ok(ToolOutput {
                content: Vec::new(),
                is_error: false,
                display_text: None,
            })))
        }
    }

    #[test]
    fn default_tool_capability_is_fail_closed_external_action() {
        let tool = DefaultMetadataTool;
        let args = json!({ "path": "README.md", "command": "echo hi" });
        assert_eq!(tool.capability(), ToolCapability::ExternalAction);
        assert!(tool.extract_paths(&args).is_empty());
        assert!(tool.extract_command(&args).is_none());

        let call = BeforeToolCall {
            session_id: "sess_1",
            step_index: 0,
            tool_use_id: "tu_1",
            tool_name: "undeclared_tool",
            capability: tool.capability(),
            paths: Vec::<ExtractedPathArg>::new(),
            command: None,
            arguments: &args,
        };
        assert_eq!(call.capability, ToolCapability::ExternalAction);
    }
}
