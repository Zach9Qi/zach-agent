//! 对象安全的插件 SPI trait 与异步类型别名。
//!
//! 全部异步 trait 使用 `BoxFuture` / `BoxStream` 而非 RPITIT，
//! 以便宿主按 `Arc<dyn Trait>` 动态组合异构插件。

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cancel::CancelToken;
use crate::error::CoreError;
pub use crate::ir::ToolOutput;
use crate::ir::{
    AgentEvent, ApprovalDecision, ApprovalRequest, Message, ModelRequest, ModelStreamEvent,
    ProtocolKind, RiskLevel, SessionRecord, StoredMessage, ToolDefinition, TraceEntry,
};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub history: Vec<Message>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
}

/// `Context::prepare` 裁剪或组装后的模型输入上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub messages: Vec<Message>,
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

/// 工具插件 SPI。
pub trait Tool: Send + Sync {
    /// 暴露给模型的名称、说明与 JSON Schema。
    fn definition(&self) -> ToolDefinition;

    /// 执行工具调用；可恢复业务报错返回 `Ok(ToolOutput { is_error: true, .. })`。
    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>>;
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

    /// 删除指定会话及其关联消息与 Trace（级联清理），返回是否实际删除。
    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>>;
}

/// 上下文准备与预算裁剪 SPI。
pub trait Context: Send + Sync {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>>;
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
