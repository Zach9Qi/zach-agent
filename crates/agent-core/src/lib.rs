//! zach-agent 微内核。
//!
//! 只放协议无关 IR、生命周期事件、插件 SPI、可中断 ReAct 执行循环、
//! 流式响应收敛器（`ResponseAccumulator`）、审批代理（`ApprovalBroker`）与取消/脱敏原语，
//! 不依赖 Tauri、具体异步运行时、网络/HTTP 客户端、数据库或系统钥匙串，
//! 以便同一份内核既能挂在桌面壳下，也能编译成无头服务或 CLI。
//! 这条约束由 `tests/manifest.rs` 与 `tests/layering.rs` 机械检查。

pub mod accumulator;
pub mod approval;
pub mod cancel;
pub mod error;
pub mod ir;
pub mod runtime;
pub mod secret;
pub mod spi;
pub mod sync;

pub use accumulator::ResponseAccumulator;
pub use approval::ApprovalBroker;
pub use cancel::{CancelFuture, CancelSource, CancelToken};
pub use error::CoreError;
pub use ir::{
    AgentEvent, ApprovalDecision, ApprovalRequest, CapturedFileChange, ContentBlock,
    FileSnapshotPreState, FileSnapshotRecord, ImageSource, Message, ModelRequest, ModelResponse,
    ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningConfig, ReasoningEffort,
    ReasoningOpaque, RiskLevel, Role, RunOutcome, RunResult, SessionRecord, StopReason,
    StoredMessage, StreamBlockDelta, StreamBlockKind, TokenUsage, ToolDefinition, ToolOutput,
    ToolOutputChannel, ToolOutputDelta, ToolResultContent, TraceEntry, TraceStepStatus,
    TraceToolRecord, TraceToolStatus, TurnOutcomeRecord, UNIVERSAL_REASONING_EFFORTS,
};
pub use runtime::{
    AgentRuntime, NoopStorage, PassThroughContext, TurnRequest, duration_to_ms,
    is_first_token_event, now_unix_ms,
};
pub use secret::SecretString;
pub use spi::{
    ApprovalHandler, BoxFuture, BoxStream, CommandArgSpec, Context, ContextInput, CredentialStore,
    FileSnapshotRecorder, Hook, ModelProvider, ModelStream, PathArgAccess, PathArgSpec,
    PreparedContext, SessionAlwaysScope, Storage, Tool, ToolCallContext, ToolHookDecision,
    ToolPolicyMetadata, ToolProgress,
};
pub use sync::{ignore_cleanup_err, lock_unpoisoned, read_unpoisoned, write_unpoisoned};

/// 内核自身的元信息，桌面壳和未来的 CLI 用它向用户展示内核版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreInfo {
    pub name: &'static str,
    pub version: &'static str,
}

/// 返回编译期从本 crate 的 `Cargo.toml` 读取的名称与版本。
#[must_use]
pub const fn core_info() -> CoreInfo {
    CoreInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    }
}
