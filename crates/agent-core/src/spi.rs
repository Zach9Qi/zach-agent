//! 对象安全的插件 SPI trait 与异步类型别名。
//!
//! 全部异步 trait 使用 `BoxFuture` / `BoxStream` 而非 RPITIT，
//! 以便宿主按 `Arc<dyn Trait>` 动态组合异构插件。

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cancel::CancelToken;
pub use crate::compaction::{CompactionHookContext, CompactionHookDecision, CompactionRequest};
use crate::error::CoreError;
pub use crate::ir::ToolOutput;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalRequest, CapturedFileChange, CompactionRecord,
    ContextTelemetry, FileSnapshotRecord, LastStepUsage, Message, ModelRequest, ModelStreamEvent,
    ProtocolKind, RiskLevel, SessionRecord, StoredMessage, TokenUsage, ToolDefinition, TraceEntry,
    TurnOutcomeRecord,
};
pub use crate::progress::ToolProgress;
pub(crate) use crate::progress::{ProgressQueue, lock_queue};
use crate::records::sum_recorded_cost_micro_usd;
use crate::secret::SecretString;

/// 动态分发使用的堆装箱 `Future`。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 动态分发使用的堆装箱 `Stream`。
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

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
    pub system: Option<String>,
    pub history: Vec<StoredMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_compaction: Option<CompactionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_usage: Option<LastStepUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold_percent: Option<u8>,
}

/// `Context::prepare` 裁剪或组装后的模型输入上下文与水位遥测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub telemetry: ContextTelemetry,
}

/// `Hook::before_tool` 返回的策略裁决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ToolHookDecision {
    Allow,
    RequireApproval {
        reason: String,
        risk_level: RiskLevel,
    },
    Deny {
        reason: String,
    },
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
}

/// 路径参数的访问语义分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathArgAccess {
    /// 只读访问（如读文件、列举目录、设定工作目录）。
    Read,
    /// 写入或修改访问（如创建、覆写或局部编辑文件）。
    Write,
}

/// 单个路径参数的声明式策略规格。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PathArgSpec {
    pub key: String,
    pub required: bool,
    pub access: PathArgAccess,
    /// 可选参数省略或为 `null` 时按该默认相对路径（如 `"."`）参与边界与禁用模式校验。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

impl PathArgSpec {
    /// 构造必需路径参数规格。
    #[must_use]
    pub fn required(key: impl Into<String>, access: PathArgAccess) -> Self {
        Self {
            key: key.into(),
            required: true,
            access,
            default_value: None,
        }
    }

    /// 构造可选路径参数规格（省略时不执行路径校验）。
    #[must_use]
    pub fn optional(key: impl Into<String>, access: PathArgAccess) -> Self {
        Self {
            key: key.into(),
            required: false,
            access,
            default_value: None,
        }
    }

    /// 构造带默认路径的可选路径参数规格（省略或为 `null` 时按 `default_value` 校验边界）。
    #[must_use]
    pub fn optional_with_default(
        key: impl Into<String>,
        access: PathArgAccess,
        default_value: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            required: false,
            access,
            default_value: Some(default_value.into()),
        }
    }
}

const fn default_command_arg_required() -> bool {
    true
}

/// 单个命令参数的声明式策略规格。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CommandArgSpec {
    /// 承载命令字符串的参数键（例如 `"command"`）。
    pub key: String,
    /// 是否为必需参数（默认 `true`）。
    #[serde(default = "default_command_arg_required")]
    pub required: bool,
    /// 可选工作目录参数键（例如 `"cwd"`），省略时仍会核对默认工作区根目录是否命中禁用模式。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_cwd_key: Option<String>,
}

impl CommandArgSpec {
    /// 构造必需命令参数规格。
    #[must_use]
    pub fn required(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            required: true,
            optional_cwd_key: None,
        }
    }

    /// 构造可选命令参数规格。
    #[must_use]
    pub fn optional(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            required: false,
            optional_cwd_key: None,
        }
    }

    /// 声明该命令参数关联的可选工作目录参数键。
    #[must_use]
    pub fn with_optional_cwd(mut self, cwd_key: impl Into<String>) -> Self {
        self.optional_cwd_key = Some(cwd_key.into());
        self
    }
}

/// 运行期会话“始终允许”授权的适用作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionAlwaysScope {
    /// 禁止升级为会话“始终允许”（fail-closed 默认值）。
    #[default]
    Disabled,
    /// 工作区内路径受控工具：要求本次调用存在至少一个落在工作区内的已校验路径参数。
    WorkspacePath,
    /// 命令受控工具：按安全前缀白名单或精确命令字面量授权，并在每次调用时重新词法复检。
    CommandPrefix,
    /// 无路径/无命令的纯工具：经非高危审批后按工具名记入会话“始终允许”。
    ToolName,
}

/// 工具的声明式审批策略元数据（见 ADR-0020 第 3 节）。
///
/// 冻结 fail-closed 默认语义：`ToolPolicyMetadata::default()` 恒返回 `declared: false` 与
/// `session_always: SessionAlwaysScope::Disabled`，确保未覆写 `Tool::policy_metadata()`
/// 的外部工具自动回退默认路径/命令键检查且禁止升级为会话“始终允许”。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolPolicyMetadata {
    /// 是否显式声明了参数安全契约；为 `false` 时策略引擎回退默认参数键兜底检查。
    #[serde(default)]
    pub declared: bool,
    /// 显式声明的路径参数规格。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_args: Vec<PathArgSpec>,
    /// 显式声明的命令参数规格。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_args: Vec<CommandArgSpec>,
    /// 运行期会话“始终允许”授权作用域。
    #[serde(default)]
    pub session_always: SessionAlwaysScope,
}

impl ToolPolicyMetadata {
    /// 构造已显式声明策略契约的工具元数据（关闭默认猜键回退）。
    #[must_use]
    pub fn declared(
        path_args: Vec<PathArgSpec>,
        command_args: Vec<CommandArgSpec>,
        session_always: SessionAlwaysScope,
    ) -> Self {
        Self {
            declared: true,
            path_args,
            command_args,
            session_always,
        }
    }

    /// 构造无路径、无命令参数的纯工具元数据（关闭默认猜键回退）。
    #[must_use]
    pub fn pure(session_always: SessionAlwaysScope) -> Self {
        Self {
            declared: true,
            path_args: Vec::new(),
            command_args: Vec::new(),
            session_always,
        }
    }
}

/// 工具插件 SPI。
pub trait Tool: Send + Sync {
    /// 暴露给模型的名称、说明与 JSON Schema。
    fn definition(&self) -> ToolDefinition;

    /// 声明该工具的审批策略元数据（默认返回 fail-closed 的未声明元数据）。
    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::default()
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
        _call: &'a ToolCallContext,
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
        BoxFuture, CancelToken, CommandArgSpec, CoreError, PathArgAccess, PathArgSpec,
        SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
        ToolProgress,
    };

    struct DefaultMetadataTool;

    impl Tool for DefaultMetadataTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "undeclared_tool".to_owned(),
                description: "未覆写 policy_metadata 的外部工具".to_owned(),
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
    fn default_tool_policy_metadata_is_fail_closed() {
        let default_meta = ToolPolicyMetadata::default();
        assert!(!default_meta.declared);
        assert!(default_meta.path_args.is_empty());
        assert!(default_meta.command_args.is_empty());
        assert_eq!(default_meta.session_always, SessionAlwaysScope::Disabled);

        let tool = DefaultMetadataTool;
        assert_eq!(tool.policy_metadata(), default_meta);
    }

    #[test]
    fn declared_and_pure_metadata_constructors_round_trip_serde() {
        let declared = ToolPolicyMetadata::declared(
            vec![
                PathArgSpec::required("file", PathArgAccess::Write),
                PathArgSpec::optional("cwd", PathArgAccess::Read),
                PathArgSpec::optional_with_default("root", PathArgAccess::Read, "."),
            ],
            vec![CommandArgSpec::required("command").with_optional_cwd("cwd")],
            SessionAlwaysScope::CommandPrefix,
        );
        assert!(declared.declared);
        assert_eq!(declared.path_args.len(), 3);
        assert_eq!(declared.path_args[2].default_value.as_deref(), Some("."));
        assert_eq!(declared.command_args.len(), 1);
        assert_eq!(
            declared.command_args[0].optional_cwd_key.as_deref(),
            Some("cwd")
        );

        let pure = ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName);
        assert!(pure.declared);
        assert!(pure.path_args.is_empty());
        assert!(pure.command_args.is_empty());
        assert_eq!(pure.session_always, SessionAlwaysScope::ToolName);

        for sample in [ToolPolicyMetadata::default(), declared, pure] {
            let encoded = serde_json::to_string(&sample).expect("序列化 ToolPolicyMetadata 失败");
            let decoded: ToolPolicyMetadata =
                serde_json::from_str(&encoded).expect("反序列化 ToolPolicyMetadata 失败");
            assert_eq!(decoded, sample);
        }
    }
}
