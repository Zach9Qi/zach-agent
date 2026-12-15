#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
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
pub mod compaction;
pub mod context_budget;
pub mod error;
pub mod ir;
pub mod model_id;
mod progress;
pub mod records;
pub mod retry;
pub mod run_control;
pub mod runtime;
pub mod secret;
pub mod spi;
pub mod sync;

pub use accumulator::ResponseAccumulator;
pub use approval::ApprovalBroker;
pub use cancel::{CancelFuture, CancelSource, CancelToken};
pub use compaction::{
    ActiveSkillReinjection, CompactionDetails, CompactionHookContext, CompactionHookDecision,
    CompactionRecord, CompactionRequest, CompactionTriggerKind, ContextTelemetry,
    ContextTokenBreakdown, ContextUsageSource, LastStepUsage, compute_context_fingerprint,
    extract_load_skill_name, sync_active_skill_ids,
};
pub use context_budget::{
    ContextBudgetConfig, DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT, DEFAULT_CONTEXT_WINDOW_TOKENS,
    DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_OUTPUT_RESERVE_TOKENS, DEFAULT_SAFETY_MARGIN_TOKENS,
    MAX_ALLOWED_RESERVE_PERCENT, MAX_AUTO_COMPACT_THRESHOLD_PERCENT,
    MIN_AUTO_COMPACT_THRESHOLD_PERCENT, compute_input_budget, effective_output_tokens,
    estimate_text_tokens, tokens_from_char_counts,
};
pub use error::{CoreError, ProviderRecoveryAction};
pub use ir::{
    AgentEvent, ApprovalDecision, ApprovalMode, ApprovalPrompt, ApprovalRequest, AttachmentBlob,
    AttachmentCleanupReport, CapturedFileChange, ContentBlock, DEFAULT_OUTBOUND_IMAGE_MAX_DIM,
    FileSnapshotPreState, FileSnapshotRecord, ImageFormat, ImageSource, InspectedImage,
    MAX_IMAGE_DECODE_PIXELS, MAX_IMAGE_RAW_DIMENSION, MAX_IMAGES_PER_MESSAGE,
    MAX_OUTBOUND_IMAGE_BYTES, MAX_TOOL_IMAGE_BYTES, MAX_TOTAL_ATTACHMENT_BYTES,
    MAX_USER_IMAGE_BYTES, Message, ModelRequest, ModelResponse, ModelStreamEvent, NewAttachment,
    PartialUsage, PathAccessKind, PromptCachePolicy, PromptCacheTtl, ProtocolKind, ReasoningConfig,
    ReasoningEffort, ReasoningOpaque, RememberOption, RememberPayload, RememberScope,
    RetryResolution, Role, RunOutcome, RunResult, STAGED_ATTACHMENT_GRACE_MS,
    SessionAttachmentRecord, SessionRecord, ShellKind, StopReason, StoredMessage, StreamBlockDelta,
    StreamBlockKind, SystemPrompt, TokenUsage, ToolDefinition, ToolImageRef, ToolOutput,
    ToolOutputChannel, ToolOutputDelta, ToolResultContent, TraceAttemptRecord, TraceAttemptStatus,
    TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus, TurnOutcomeRecord,
    UNIVERSAL_REASONING_EFFORTS, ValidatedAttachment, build_user_message_with_attachment_records,
    check_image_pixel_bounds, compute_outbound_image_dimensions, decode_base64_strict,
    encode_base64, inspect_image_bytes, is_valid_sha256_hex, message_contains_inline_base64,
    outbound_image_max_edge, scale_dimensions_to_max_edge, tool_output_contains_inline_base64,
    validate_new_attachment_with_limit, validate_new_tool_attachment, validate_new_user_attachment,
    validate_no_inline_base64_messages, validate_no_inline_base64_traces,
    validate_user_attachment_inputs,
};
pub use model_id::{DEFAULT_API_PATH_PREFIX, MAX_MODEL_ID_CHARS, normalize_model_id};
pub use records::{UserAttachmentInput, sum_recorded_cost_micro_usd, validate_optional_preset_id};
pub use retry::{
    DEFAULT_RETRY_BASE_DELAY_MS, DEFAULT_RETRY_JITTER_PERCENT, DEFAULT_RETRY_MAX_RETRIES,
    DEFAULT_RETRY_MAX_WAIT_MS, RetryDecision, RetryPolicy, SUMMARY_RETRY_BASE_DELAY_MS,
    SUMMARY_RETRY_MAX_RETRIES, SUMMARY_RETRY_MAX_WAIT_MS, format_wait_duration,
};
pub use run_control::{RetryWaitGuard, RunControl, RunControlToken, SkipWaitFuture};
pub use runtime::{
    AgentRuntime, CompactionExecutionOutcome, CompactionRunEnv, NoopStorage, PassThroughContext,
    TurnRequest, duration_to_ms, is_first_token_event, now_unix_ms, run_compaction,
};
pub use secret::SecretString;
pub use spi::{
    ApprovalHandler, AttachmentMessageBuilder, BeforeToolCall, BoxFuture, BoxStream, Context,
    ContextInput, CostCalculator, CredentialStore, ExtractedPathArg, FileSnapshotRecorder, Hook,
    ModelProvider, ModelStream, NoopRetrySleeper, PostModelContextInput, PreparedContext,
    RetrySleeper, Storage, Tool, ToolCallContext, ToolCapability, ToolHookDecision, ToolProgress,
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
