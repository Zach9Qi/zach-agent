//! 对话流式事件信封、部分用量 DTO 与内核 `AgentEvent` 脱敏投影。

mod projection;

use agent_core::{PartialUsage, ProviderRecoveryAction, RetryResolution, ToolOutputChannel};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::approval::RememberOption;
use super::common::IpcError;
use super::compaction::{CompactionTriggerKindDto, ContextStatusDto, SessionCompactionDto};
use super::session::{RunFinishedOutcomeDto, TokenUsageDto};
use super::trace::{StopReasonDto, ToolOutputDto};

pub use projection::project_agent_event;

/// 流式进行中的部分真实 Token 用量 DTO；未上报字段保持 `None` 并在序列化时省略（ADR-0019 第 1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "PartialTokenUsageDto", export_to = "chat/")
)]
pub struct PartialUsageDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub total_tokens: Option<u64>,
}

impl PartialUsageDto {
    /// 6 个字段全为 `None` 时返回 `true`，用于折叠为 `Option::None` 禁止序列化出 `"usage": {}`。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_creation_tokens.is_none()
            && self.reasoning_tokens.is_none()
            && self.total_tokens.is_none()
    }
}

/// 从 `MessageStart.usage` 提取真实输入侧字段（`input_tokens`/`cache_read_tokens`/`cache_creation_tokens`），
/// 显式忽略上游流首占位 `output_tokens`；若过滤后全为空则折叠为 `None`。
#[must_use]
pub fn project_message_start_usage(usage: &PartialUsage) -> Option<PartialUsageDto> {
    let dto = PartialUsageDto {
        input_tokens: usage.input_tokens,
        output_tokens: None,
        cache_read_tokens: usage.cache_read_tokens,
        cache_creation_tokens: usage.cache_creation_tokens,
        reasoning_tokens: None,
        total_tokens: None,
    };
    (!dto.is_empty()).then_some(dto)
}

/// 从 `MessageDelta.usage` 提取非空真实部分用量；6 项均为空时折叠为 `None`。
#[must_use]
pub fn project_partial_usage(usage: &PartialUsage) -> Option<PartialUsageDto> {
    let dto = PartialUsageDto {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_creation_tokens: usage.cache_creation_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        total_tokens: usage.total_tokens,
    };
    (!dto.is_empty()).then_some(dto)
}

/// 工具实时增量输出所属通道 DTO，序列化为 `"stdout"` / `"stderr"`（ADR-0015 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ToolOutputChannel", export_to = "chat/")
)]
pub enum ToolOutputChannelDto {
    Stdout,
    Stderr,
}

impl From<ToolOutputChannel> for ToolOutputChannelDto {
    fn from(channel: ToolOutputChannel) -> Self {
        match channel {
            ToolOutputChannel::Stdout => Self::Stdout,
            ToolOutputChannel::Stderr => Self::Stderr,
        }
    }
}

/// 上游模型提供方错误的四态恢复动作 DTO（ADR-0034 第 1、3 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum ProviderRecoveryActionDto {
    TransientTransport,
    RateLimitedOrOverloaded,
    ContextOverflow,
    Fatal,
}

impl From<ProviderRecoveryAction> for ProviderRecoveryActionDto {
    fn from(action: ProviderRecoveryAction) -> Self {
        match action {
            ProviderRecoveryAction::TransientTransport => Self::TransientTransport,
            ProviderRecoveryAction::RateLimitedOrOverloaded => Self::RateLimitedOrOverloaded,
            ProviderRecoveryAction::ContextOverflow => Self::ContextOverflow,
            ProviderRecoveryAction::Fatal => Self::Fatal,
        }
    }
}

/// 单步重试退避等待的结束方式 DTO（ADR-0034 第 3 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum RetryResolutionDto {
    Triggered,
    SkippedWait,
    Cancelled,
}

impl From<RetryResolution> for RetryResolutionDto {
    fn from(resolution: RetryResolution) -> Self {
        match resolution {
            RetryResolution::Triggered => Self::Triggered,
            RetryResolution::SkippedWait => Self::SkippedWait,
            RetryResolution::Cancelled => Self::Cancelled,
        }
    }
}

/// 经脱敏投影后的对话流事件体（不包含任何 `ReasoningOpaque` 或原始 `ModelCompleted` 正文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum ChatStreamEvent {
    RunStarted,
    /// 本轮用户消息已成功持久化，下发权威 `messageId`、轮次锚点 `turnSeq` 与落盘毫秒时间戳（ADR-0023 第 1 节）。
    UserMessageCommitted {
        message_id: String,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        turn_seq: u64,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        created_at_ms: i64,
    },
    StepStarted {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        model: Option<String>,
    },
    /// 单步内一次模型调用尝试失败（ADR-0034 第 3 节；`attemptIndex` 0-based，`errorMessage` 已脱敏）。
    StepAttemptFailed {
        step_index: u32,
        attempt_index: u32,
        model: String,
        recovery: ProviderRecoveryActionDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        error_code: Option<String>,
        error_message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        retry_after_ms: Option<u64>,
        had_partial_output: bool,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        first_token_ms: Option<u64>,
    },
    /// 单步已排期下一次重试退避等待（`resetDraft: true` 表示前端清空当前未定稿残字；ADR-0034 第 3 节）。
    StepRetryScheduled {
        step_index: u32,
        attempt_index: u32,
        max_attempts: u32,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        delay_ms: u64,
        reason: String,
        recovery: ProviderRecoveryActionDto,
        reset_draft: bool,
    },
    /// 单步重试退避等待结束（自然到期触发、跳过等待或运行取消；ADR-0034 第 3 节）。
    StepRetryResolved {
        step_index: u32,
        attempt_index: u32,
        resolution: RetryResolutionDto,
    },
    TextDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    ThinkingDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    /// 模型开始输出加密推理块；只传位置索引，密文与签名永不出 Rust。
    RedactedThinking {
        step_index: u32,
        block_index: u32,
    },
    /// 单步流式模型进行中的真实增量观测（模型快照、首字耗时与部分真实用量）；
    /// 严禁包含 `response_id`、`content` 与任何 `ReasoningOpaque`/估算值（ADR-0019 第 1 节）。
    ModelProgress {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        first_token_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        usage: Option<PartialUsageDto>,
    },
    /// 单步模型流收敛后的脱敏标量观测快照（严禁含 `response.content` 与任何 `ReasoningOpaque`；ADR-0018 第 3 节）。
    ModelFinished {
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        first_token_ms: Option<u64>,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        model_duration_ms: u64,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        stop_reason: Option<StopReasonDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        cost_micro_usd: Option<u64>,
    },
    /// 入参已经 `security_redact::redact_json_value` 脱敏。
    ToolCallStarted {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        #[cfg_attr(feature = "ts-export", ts(type = "unknown"))]
        arguments: Value,
    },
    /// 工具调用触发人工审批挂起；入参、原因与可记住选项均已脱敏。
    ApprovalRequested {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        #[cfg_attr(feature = "ts-export", ts(type = "unknown"))]
        arguments: Value,
        reason: String,
        #[serde(default)]
        #[cfg_attr(
            feature = "ts-export",
            ts(as = "Vec<crate::ts_export::RememberOptionProxy>")
        )]
        remember_options: Vec<RememberOption>,
    },
    /// 人工审批裁决已落地（通过或拒绝），前端据此收敛流内审批卡。
    ApprovalResolved {
        step_index: u32,
        tool_use_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        reason: Option<String>,
    },
    /// 工具执行期逐行脱敏后的实时增量输出（安全行保留 SGR 色彩）；仅供时间轴实时显示，不落盘（ADR-0015 第 5 节）。
    ToolOutputDelta {
        step_index: u32,
        tool_use_id: String,
        channel: ToolOutputChannelDto,
        text: String,
    },
    /// 输出已经 `ToolOutputDto::redacted` 脱敏；`durationMs` 仅计工具执行耗时。
    ToolCallFinished {
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        output: ToolOutputDto,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        duration_ms: u64,
    },
    /// 仅在步正常完成时下发；取消或报错的活跃步由前端收到 `run_finished` 后统一收口。
    StepFinished {
        step_index: u32,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        first_token_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        model_duration_ms: Option<u64>,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        stop_reason: Option<StopReasonDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
        cost_micro_usd: Option<u64>,
    },
    /// 实时上下文用量水位更新（每步模型调用前完成裁剪或组装后下发，ADR-0025 第 5 节）。
    ContextStatusUpdated {
        step_index: u32,
        status: ContextStatusDto,
    },
    /// 上下文摘要压缩开始（ADR-0025 第 5 节）。
    ContextCompactionStarted {
        trigger_kind: CompactionTriggerKindDto,
    },
    /// 上下文摘要压缩完成并落盘检查点（ADR-0025 第 5 节）。
    ContextCompacted {
        compaction: SessionCompactionDto,
    },
    /// 上下文摘要压缩失败（非取消；`error` 经 `security-redact` 脱敏，ADR-0025 第 5 节）。
    ContextCompactionFailed {
        trigger_kind: CompactionTriggerKindDto,
        error: String,
    },
    RunFinished {
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        #[cfg_attr(feature = "ts-export", ts(type = "number"))]
        finished_at_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional))]
        error: Option<IpcError>,
    },
}

/// 通过 `StreamSink` 下发的对话流事件信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ChatStreamEnvelope {
    pub session_id: String,
    pub run_id: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub seq: u64,
    #[serde(flatten)]
    pub event: ChatStreamEvent,
}
