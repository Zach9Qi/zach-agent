//! 步骤 Trace 历史投影、停止原因与经脱敏的工具输出 DTO。

use agent_core::{
    ImageSource, StopReason, ToolImageRef, ToolOutput, ToolResultContent, TraceAttemptRecord,
    TraceAttemptStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::session::TokenUsageDto;

/// 模型停止原因 DTO，与内核 `StopReason` 的 `{ kind, value? }` 序列化结构一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum StopReasonDto {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    ContentFilter,
    PauseTurn,
    ContextWindowExceeded,
    Other(String),
}

impl From<&StopReason> for StopReasonDto {
    fn from(value: &StopReason) -> Self {
        match value {
            StopReason::EndTurn => Self::EndTurn,
            StopReason::ToolUse => Self::ToolUse,
            StopReason::MaxTokens => Self::MaxTokens,
            StopReason::StopSequence => Self::StopSequence,
            StopReason::ContentFilter => Self::ContentFilter,
            StopReason::PauseTurn => Self::PauseTurn,
            StopReason::ContextWindowExceeded => Self::ContextWindowExceeded,
            StopReason::Other(raw) => Self::Other(security_redact::redact_text(raw)),
        }
    }
}

/// 工具输出中的图片来源 DTO（仅保留清洗后 URL，严禁 Base64 跨 IPC）。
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
pub enum ImageSourceDto {
    Url { url: String },
}

/// 工具结果中的轻量化图片引用 DTO（不含 Base64 载荷，且不暴露宿主机绝对路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ToolImageRefDto {
    pub sha256: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
}

impl From<ToolImageRef> for ToolImageRefDto {
    fn from(value: ToolImageRef) -> Self {
        Self {
            sha256: value.sha256,
            media_type: value.media_type,
            width: value.width,
            height: value.height,
            byte_size: value.byte_size,
        }
    }
}

/// 工具输出的单个内容项 DTO。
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
pub enum ToolResultContentDto {
    Text { text: String },
    Image { source: ImageSourceDto },
    ImageRef { image_ref: ToolImageRefDto },
}

/// 经脱敏的工具输出 DTO（`isError` 映射内核 `is_error`，`displayText` 承载保留安全 SGR 色彩的 UI 展示文本）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ToolOutputDto {
    pub content: Vec<ToolResultContentDto>,
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub display_text: Option<String>,
}

impl From<ToolOutput> for ToolOutputDto {
    fn from(output: ToolOutput) -> Self {
        Self {
            content: output
                .content
                .into_iter()
                .map(|item| match item {
                    ToolResultContent::Text(text) => ToolResultContentDto::Text { text },
                    ToolResultContent::Image(ImageSource::Base64 { media_type, .. }) => {
                        ToolResultContentDto::Text {
                            text: format!("[image {media_type} | omitted]"),
                        }
                    }
                    ToolResultContent::Image(ImageSource::Url { url }) => {
                        ToolResultContentDto::Image {
                            source: ImageSourceDto::Url { url },
                        }
                    }
                    ToolResultContent::ImageRef(img_ref) => ToolResultContentDto::ImageRef {
                        image_ref: ToolImageRefDto::from(img_ref),
                    },
                })
                .collect(),
            is_error: output.is_error,
            display_text: output.display_text,
        }
    }
}

impl ToolOutputDto {
    /// 先经 `ToolOutput::map_text_and_url_with_display` 与 `security-redact` 统一脱敏，再转换为传输 DTO；任何工具输出出 Rust 前都必须经过这里。
    #[must_use]
    pub fn redacted(output: &ToolOutput) -> Self {
        Self::from(output.map_text_and_url_with_display(
            security_redact::redact_text,
            security_redact::redact_url,
            security_redact::redact_display_text,
        ))
    }
}

/// 单次工具调用在时间轴上的状态；`running` 仅由前端实时归并产生，
/// `cancelled` 只来自 Trace 显式记录（ADR-0011 第 4、6 节），兜底步骤不会输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum ToolCallStatusDto {
    Running,
    Completed,
    Error,
    Cancelled,
}

/// 单步在时间轴上的状态；`running` 仅由前端实时归并产生，历史投影不会输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum TraceStepStatusDto {
    Running,
    Completed,
    Cancelled,
    Failed,
}

/// 时间轴中单次工具调用的入参、出参与耗时（均已脱敏）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct TraceToolCallDto {
    pub tool_use_id: String,
    pub tool_name: String,
    #[cfg_attr(feature = "ts-export", ts(type = "unknown"))]
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub output: Option<ToolOutputDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub duration_ms: Option<u64>,
    #[cfg_attr(feature = "ts-export", ts(type = "ToolCallStatus"))]
    pub status: ToolCallStatusDto,
}

/// 单步内一次模型调用尝试的终态 DTO（ADR-0034 第 3 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum TraceAttemptStatusDto {
    Completed,
    Failed,
    Cancelled,
}

impl From<TraceAttemptStatus> for TraceAttemptStatusDto {
    fn from(status: TraceAttemptStatus) -> Self {
        match status {
            TraceAttemptStatus::Completed => Self::Completed,
            TraceAttemptStatus::Failed => Self::Failed,
            TraceAttemptStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// 时间轴中单步内一次模型调用尝试的脱敏观测投影（ADR-0034 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct TraceAttemptDto {
    pub attempt_index: u32,
    pub model: String,
    pub status: TraceAttemptStatusDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub error_message: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub first_token_ms: Option<u64>,
    pub had_partial_output: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
}

impl TraceAttemptDto {
    /// 从内核 `TraceAttemptRecord` 构造经 `security-redact` 脱敏的传输投影。
    #[must_use]
    pub fn redacted(record: &TraceAttemptRecord) -> Self {
        Self {
            attempt_index: record.attempt_index,
            model: record.model.clone(),
            status: TraceAttemptStatusDto::from(record.status),
            error_code: record
                .error_code
                .as_deref()
                .map(security_redact::redact_text),
            error_message: record
                .error_message
                .as_deref()
                .map(security_redact::redact_text),
            duration_ms: record.duration_ms,
            first_token_ms: record.first_token_ms,
            had_partial_output: record.had_partial_output,
            created_at_ms: record.created_at_ms,
        }
    }
}

/// 时间轴中单个 ReAct 步骤的投影（契约见 ADR-0011 第 4 节、ADR-0017 第 1 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct TraceStepDto {
    pub id: String,
    pub step_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub model_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub stop_reason: Option<StopReasonDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub cost_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub thinking_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub has_redacted_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub text: Option<String>,
    pub tool_calls: Vec<TraceToolCallDto>,
    /// 本步模型调用各次尝试的时间轴明细（未发生重试/失败时为空并省略序列化；ADR-0034 第 3 节）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<TraceAttemptDto>>")
    )]
    pub attempts: Vec<TraceAttemptDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub error: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "TraceStepStatus"))]
    pub status: TraceStepStatusDto,
}
