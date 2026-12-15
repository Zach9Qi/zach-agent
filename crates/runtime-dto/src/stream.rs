//! 对话流式事件信封、部分用量 DTO 与内核 `AgentEvent` 脱敏投影。

use agent_core::{
    AgentEvent, ModelStreamEvent, PartialUsage, StreamBlockDelta, StreamBlockKind,
    ToolOutputChannel,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::approval::RememberOption;
use super::common::{IpcError, non_blank_model};
use super::compaction::{CompactionTriggerKindDto, ContextStatusDto, SessionCompactionDto};
use super::session::{RunFinishedOutcomeDto, TokenUsageDto};
use super::trace::{StopReasonDto, ToolOutputDto};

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

fn project_model_stream_event(
    step_index: u32,
    event: &ModelStreamEvent,
) -> Option<ChatStreamEvent> {
    match event {
        ModelStreamEvent::MessageStart { model, usage, .. } => {
            let model = non_blank_model(model.as_deref());
            let usage = usage.as_ref().and_then(project_message_start_usage);
            if model.is_none() && usage.is_none() {
                None
            } else {
                Some(ChatStreamEvent::ModelProgress {
                    step_index,
                    model,
                    first_token_ms: None,
                    usage,
                })
            }
        }
        ModelStreamEvent::MessageDelta {
            usage: Some(usage), ..
        } => project_partial_usage(usage).map(|partial| ChatStreamEvent::ModelProgress {
            step_index,
            model: None,
            first_token_ms: None,
            usage: Some(partial),
        }),
        ModelStreamEvent::BlockDelta {
            index,
            delta: StreamBlockDelta::Text(text),
        } => Some(ChatStreamEvent::TextDelta {
            step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        ModelStreamEvent::BlockDelta {
            index,
            delta: StreamBlockDelta::Thinking(text),
        } => Some(ChatStreamEvent::ThinkingDelta {
            step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        ModelStreamEvent::BlockStart {
            index,
            kind: StreamBlockKind::RedactedThinking { .. },
        } => Some(ChatStreamEvent::RedactedThinking {
            step_index,
            block_index: *index,
        }),
        _ => None,
    }
}

/// 将内核 `AgentEvent` 投影为可安全下发前端的 `ChatStreamEvent`。
///
/// 显式过滤与脱敏：
/// - `AgentEvent::RunFinished`：由后台任务在释放 `RunRegistry` 锁后统一构造并发送唯一终态；
/// - `ThinkingOpaque`：包含协议签名/密文，严禁出 Rust；
/// - `AgentEvent::ModelCompleted`：仅投影标量观测字段为 `ChatStreamEvent::ModelFinished`，
///   严禁透传 `response.content` 及任何 `ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`；
/// - `RedactedThinking` 块开启只投影为 `redacted_thinking { stepIndex, blockIndex }` 位置提示，
///   丢弃 `opaque`（`protocol`/`payload`/`item_id`）全部字段；
/// - 工具入参与输出在投影时经 `security-redact` 脱敏，与 Trace 落盘规则一致。
#[must_use]
pub fn project_agent_event(event: &AgentEvent) -> Option<ChatStreamEvent> {
    match event {
        AgentEvent::RunStarted { .. } => Some(ChatStreamEvent::RunStarted),
        AgentEvent::UserMessagePersisted {
            message_id,
            turn_seq,
            created_at_ms,
            ..
        } => Some(ChatStreamEvent::UserMessageCommitted {
            message_id: message_id.clone(),
            turn_seq: *turn_seq,
            created_at_ms: *created_at_ms,
        }),
        AgentEvent::StepStarted {
            step_index, model, ..
        } => Some(ChatStreamEvent::StepStarted {
            step_index: *step_index,
            model: non_blank_model(model.as_deref()),
        }),
        // 重试生命周期流 DTO 扩展留待 T-167 接入 `ChatStreamEvent`，本批次暂不向前端透传。
        AgentEvent::StepAttemptFailed { .. }
        | AgentEvent::StepRetryScheduled { .. }
        | AgentEvent::StepRetryResolved { .. } => None,
        AgentEvent::ModelCompleted {
            step_index,
            response,
            model,
            first_token_ms,
            model_duration_ms,
            cost_micro_usd,
            ..
        } => Some(ChatStreamEvent::ModelFinished {
            step_index: *step_index,
            model: non_blank_model(model.as_deref())
                .or_else(|| non_blank_model(response.model.as_deref())),
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(response.usage),
            stop_reason: Some(StopReasonDto::from(&response.stop_reason)),
            cost_micro_usd: *cost_micro_usd,
        }),
        AgentEvent::ModelStream {
            step_index, event, ..
        } => project_model_stream_event(*step_index, event),
        AgentEvent::ToolCallStarted {
            step_index,
            tool_use_id,
            tool_name,
            arguments,
            ..
        } => Some(ChatStreamEvent::ToolCallStarted {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            arguments: security_redact::redact_json_value(arguments),
        }),
        AgentEvent::ToolCallFinished {
            step_index,
            tool_use_id,
            tool_name,
            output,
            duration_ms,
            ..
        } => Some(ChatStreamEvent::ToolCallFinished {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            output: ToolOutputDto::redacted(output),
            duration_ms: *duration_ms,
        }),
        AgentEvent::StepFinished {
            step_index,
            duration_ms,
            first_token_ms,
            model_duration_ms,
            usage,
            stop_reason,
            model,
            cost_micro_usd,
            ..
        } => Some(ChatStreamEvent::StepFinished {
            step_index: *step_index,
            duration_ms: *duration_ms,
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(*usage),
            stop_reason: stop_reason.as_ref().map(StopReasonDto::from),
            model: non_blank_model(model.as_deref()),
            cost_micro_usd: *cost_micro_usd,
        }),
        AgentEvent::ApprovalRequested { request } => Some(ChatStreamEvent::ApprovalRequested {
            step_index: request.step_index,
            tool_use_id: request.prompt.tool_use_id.clone(),
            tool_name: request.prompt.tool_name.clone(),
            arguments: security_redact::redact_json_value(&request.arguments),
            reason: security_redact::redact_text(&request.prompt.reason),
            remember_options: request
                .prompt
                .remember_options
                .iter()
                .map(|opt| RememberOption {
                    option_id: opt.option_id.clone(),
                    label: security_redact::redact_text(&opt.label),
                    payload: opt.payload.clone(),
                })
                .collect(),
        }),
        AgentEvent::ApprovalResolved {
            step_index,
            tool_use_id,
            approved,
            reason,
            ..
        } => Some(ChatStreamEvent::ApprovalResolved {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            approved: *approved,
            reason: reason.as_deref().map(security_redact::redact_text),
        }),
        AgentEvent::RunFinished { .. } => None,
        // 增量须先经有状态 `ToolOutputLineRedactor` 行缓冲脱敏才能下发（runtime 拦截处理），
        // 无状态的 `project_agent_event` 不得直接透传原始增量。
        AgentEvent::ToolOutputDelta { .. } => None,
        AgentEvent::ContextStatusUpdated {
            step_index,
            telemetry,
            ..
        } => Some(ChatStreamEvent::ContextStatusUpdated {
            step_index: *step_index,
            status: ContextStatusDto::from(*telemetry),
        }),
        AgentEvent::ContextCompactionStarted { trigger_kind, .. } => {
            Some(ChatStreamEvent::ContextCompactionStarted {
                trigger_kind: CompactionTriggerKindDto::from(*trigger_kind),
            })
        }
        AgentEvent::ContextCompacted { record, .. } => Some(ChatStreamEvent::ContextCompacted {
            compaction: SessionCompactionDto::from_record(record),
        }),
        AgentEvent::ContextCompactionFailed {
            trigger_kind,
            error,
            ..
        } => Some(ChatStreamEvent::ContextCompactionFailed {
            trigger_kind: CompactionTriggerKindDto::from(*trigger_kind),
            error: security_redact::redact_text(error),
        }),
    }
}
