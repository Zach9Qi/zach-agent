//! 运行结果摘要、工具增量输出通道与生命周期事件 IR。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::ProviderRecoveryAction;

use super::{
    ApprovalRequest, CompactionRecord, CompactionTriggerKind, ContextTelemetry, Message,
    ModelResponse, ModelStreamEvent, StopReason, TokenUsage, ToolOutput,
};

/// 单步重试退避等待的结束方式（ADR-0034 第 3 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryResolution {
    Triggered,
    SkippedWait,
    Cancelled,
}

/// 单轮 ReAct 执行的终态分类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunOutcome {
    Completed,
    Cancelled,
    MaxStepsExceeded,
    Failed { error: String },
}

/// 单轮 ReAct 执行返回的结果摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunResult {
    pub session_id: String,
    pub outcome: RunOutcome,
    pub messages: Vec<Message>,
    pub steps_completed: u32,
    pub usage: TokenUsage,
}

/// 工具增量输出所属通道；非终端工具一律用 `Stdout`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutputChannel {
    Stdout,
    Stderr,
}

/// 工具执行期经 `ToolProgress::emit` 上报的一段增量文本；`text` 必须是完整 UTF-8 字符序列。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutputDelta {
    pub channel: ToolOutputChannel,
    pub text: String,
}

/// 内核在执行循环中向外广播的生命周期事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    RunStarted {
        session_id: String,
    },
    /// 本轮用户消息落盘成功后的权威锚点（位于 `RunStarted` 之后、`StepStarted` 之前；ADR-0023 第 1 节）。
    UserMessagePersisted {
        session_id: String,
        message_id: String,
        turn_seq: u64,
        created_at_ms: i64,
    },
    StepStarted {
        session_id: String,
        step_index: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// 单步内一次模型调用尝试失败（ADR-0034 第 3 节；`attempt_index` 0-based）。
    StepAttemptFailed {
        session_id: String,
        step_index: u32,
        attempt_index: u32,
        model: String,
        recovery: ProviderRecoveryAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_code: Option<String>,
        error_message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<u64>,
        had_partial_output: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
    },
    /// 单步已排期下一次重试退避等待（`attempt_index` 为即将执行的 0-based 尝试序号，`max_attempts = max_retries + 1`）。
    StepRetryScheduled {
        session_id: String,
        step_index: u32,
        attempt_index: u32,
        max_attempts: u32,
        delay_ms: u64,
        reason: String,
        recovery: ProviderRecoveryAction,
        /// `true` 表示前一次失败尝试已吐出残缺文本/思考，前端应清空未定稿残字。
        reset_draft: bool,
    },
    /// 单步重试退避等待结束（自然到期触发、手动跳过等待或运行取消）。
    StepRetryResolved {
        session_id: String,
        step_index: u32,
        attempt_index: u32,
        resolution: RetryResolution,
    },
    ModelStream {
        session_id: String,
        step_index: u32,
        event: ModelStreamEvent,
    },
    ModelCompleted {
        session_id: String,
        step_index: u32,
        response: ModelResponse,
        /// 已合并 `request.model`、`before_model` 改模与上游非空白 `response.model` 的权威模型名（ADR-0018 第 1 节）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// 首字响应耗时（TTFT，毫秒）；空输出响应为 `None`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        /// 纯模型请求与流式生成总耗时（毫秒，扣除上下文准备、Hook、工具执行与人工审批等待）。
        #[serde(default)]
        model_duration_ms: u64,
        /// 本次模型响应的实际费用（微美元）；未配置模型定价时为 `None`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micro_usd: Option<u64>,
    },
    ToolCallStarted {
        session_id: String,
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        arguments: Value,
    },
    ApprovalRequested {
        request: ApprovalRequest,
    },
    ApprovalResolved {
        session_id: String,
        step_index: u32,
        tool_use_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// 工具执行期增量输出，仅供实时显示，不进 Trace、消息与 `after_tool`（ADR-0015 第 2–3 节）。
    ToolOutputDelta {
        session_id: String,
        step_index: u32,
        tool_use_id: String,
        channel: ToolOutputChannel,
        text: String,
    },
    ToolCallFinished {
        session_id: String,
        step_index: u32,
        tool_use_id: String,
        tool_name: String,
        output: ToolOutput,
        /// 仅计 `Tool::execute` 耗时；未注册、Hook 拒绝、审批拒绝或失败关闭时为 `0`。
        duration_ms: u64,
    },
    /// 仅在步正常完成时发射；取消或报错路径不补发，活跃步统一由 `RunFinished` 收口。
    StepFinished {
        session_id: String,
        step_index: u32,
        /// 本步模型请求、Hook 与工具总耗时，已扣除人工审批挂起时间。
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_duration_ms: Option<u64>,
        usage: TokenUsage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReason>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// 本步模型调用的实际费用（微美元）；未配置模型定价或调用未完成时为 `None`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micro_usd: Option<u64>,
    },
    /// 步前准备或单步模型返回权威用量后的上下文水位与遥测状态更新（ADR-0025 第 2 节 / T-128）。
    ContextStatusUpdated {
        session_id: String,
        step_index: u32,
        telemetry: ContextTelemetry,
    },
    /// 会话上下文摘要压缩开始（ADR-0025 第 2 节）。
    ContextCompactionStarted {
        session_id: String,
        trigger_kind: CompactionTriggerKind,
    },
    /// 会话上下文摘要压缩完成并已落盘新检查点（ADR-0025 第 2 节）。
    ContextCompacted {
        session_id: String,
        record: CompactionRecord,
    },
    /// 会话上下文摘要压缩失败（非取消；ADR-0025 第 2 节）。
    ContextCompactionFailed {
        session_id: String,
        trigger_kind: CompactionTriggerKind,
        error: String,
    },
    RunFinished {
        session_id: String,
        outcome: RunOutcome,
        usage: TokenUsage,
        /// 本轮终态权威毫秒时间戳，优先取末次已落盘轨迹时间，与历史投影同源（ADR-0023 第 1 节）。
        #[serde(default)]
        finished_at_ms: i64,
    },
}
