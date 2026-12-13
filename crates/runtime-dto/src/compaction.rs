//! 上下文压缩检查点、水位状态与手动压缩 IPC DTO（契约见 ADR-0025 第 5 节）。

use agent_core::{
    CompactionRecord, CompactionTriggerKind, ContextTelemetry, ContextTokenBreakdown,
    ContextUsageSource,
};
use serde::{Deserialize, Serialize};

use super::common::non_blank_model;
use super::session::{SessionDetailDto, TokenUsageDto};

/// 会话上下文压缩触发来源 DTO，与内核 `CompactionTriggerKind` 逐项映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "CompactionTriggerKind", export_to = "chat/")
)]
pub enum CompactionTriggerKindDto {
    Auto,
    Manual,
    OverflowRecovery,
}

impl From<CompactionTriggerKind> for CompactionTriggerKindDto {
    fn from(value: CompactionTriggerKind) -> Self {
        match value {
            CompactionTriggerKind::Auto => Self::Auto,
            CompactionTriggerKind::Manual => Self::Manual,
            CompactionTriggerKind::OverflowRecovery => Self::OverflowRecovery,
        }
    }
}

/// 上下文用量估算来源 DTO，与内核 `ContextUsageSource` 逐项映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ContextUsageSource", export_to = "chat/")
)]
pub enum ContextUsageSourceDto {
    Exact,
    ExactPlusDelta,
    #[default]
    Estimated,
}

impl From<ContextUsageSource> for ContextUsageSourceDto {
    fn from(value: ContextUsageSource) -> Self {
        match value {
            ContextUsageSource::Exact => Self::Exact,
            ContextUsageSource::ExactPlusDelta => Self::ExactPlusDelta,
            ContextUsageSource::Estimated => Self::Estimated,
        }
    }
}

/// 手动触发 `compact_session` 的执行终态 DTO（ADR-0025 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "CompactSessionOutcome", export_to = "chat/")
)]
pub enum CompactSessionOutcomeDto {
    Compacted,
    Skipped,
    Cancelled,
}

/// 持久化于历史并向前端展示的非破坏性上下文压缩检查点 DTO（契约见 ADR-0025 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionCompactionDto {
    pub id: String,
    pub session_id: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub anchor_turn_seq: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub source_max_seq: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub first_kept_seq: u64,
    pub summary_text: String,
    pub trigger_kind: CompactionTriggerKindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub tokens_before: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub tokens_after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub read_files: Vec<String>,
    #[serde(default)]
    pub modified_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub focus_prompt: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
}

impl SessionCompactionDto {
    /// 将内核 `CompactionRecord` 投影为脱敏 IPC DTO（对摘要与 focus 文本执行 `security-redact` 脱敏）。
    #[must_use]
    pub fn from_record(record: &CompactionRecord) -> Self {
        Self {
            id: record.id.clone(),
            session_id: record.session_id.clone(),
            anchor_turn_seq: record.anchor_turn_seq,
            source_max_seq: record.source_max_seq,
            first_kept_seq: record.first_kept_seq,
            summary_text: security_redact::redact_text(&record.summary_text),
            trigger_kind: CompactionTriggerKindDto::from(record.details.trigger_kind),
            model: non_blank_model(record.details.model.as_deref()),
            tokens_before: record.details.tokens_before,
            tokens_after: record.details.tokens_after,
            usage: record.details.usage.map(TokenUsageDto::from),
            cost_micro_usd: record.details.cost_micro_usd,
            read_files: record.details.read_files.clone(),
            modified_files: record.details.modified_files.clone(),
            focus_prompt: record
                .details
                .focus_prompt
                .as_deref()
                .map(security_redact::redact_text),
            created_at_ms: record.created_at_ms,
        }
    }
}

/// 上下文六大模块的估算 Token 分布 DTO（总和严格等于 `ContextStatusDto::used_tokens`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ContextTokenBreakdown", export_to = "chat/")
)]
pub struct ContextTokenBreakdownDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub system_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub tools_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub summary_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub conversation_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub tool_io_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub media_tokens: u64,
}

impl From<ContextTokenBreakdown> for ContextTokenBreakdownDto {
    fn from(value: ContextTokenBreakdown) -> Self {
        Self {
            system_tokens: value.system_tokens,
            tools_tokens: value.tools_tokens,
            summary_tokens: value.summary_tokens,
            conversation_tokens: value.conversation_tokens,
            tool_io_tokens: value.tool_io_tokens,
            media_tokens: value.media_tokens,
        }
    }
}

/// 当前会话上下文预算与六模块估算分布水位 DTO（契约见 ADR-0025 第 5 节与 T-126）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ContextStatusDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub used_tokens: u64,
    pub breakdown: ContextTokenBreakdownDto,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub window_tokens: u64,
    pub window_tokens_known: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub input_budget_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub auto_compact_threshold_tokens: u64,
    pub usage_source: ContextUsageSourceDto,
    pub compaction_recommended: bool,
    pub applied_micro_prune: bool,
    pub applied_hard_truncate: bool,
}

impl From<ContextTelemetry> for ContextStatusDto {
    fn from(telemetry: ContextTelemetry) -> Self {
        Self {
            used_tokens: telemetry.used_tokens,
            breakdown: ContextTokenBreakdownDto::from(telemetry.breakdown),
            window_tokens: telemetry.window_tokens,
            window_tokens_known: telemetry.window_tokens_known,
            input_budget_tokens: telemetry.input_budget_tokens,
            auto_compact_threshold_tokens: telemetry.auto_compact_threshold_tokens,
            usage_source: ContextUsageSourceDto::from(telemetry.usage_source),
            compaction_recommended: telemetry.compaction_recommended,
            applied_micro_prune: telemetry.applied_micro_prune,
            applied_hard_truncate: telemetry.applied_hard_truncate,
        }
    }
}

/// 手动触发 `compact_session` 的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct CompactSessionInput {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub focus: Option<String>,
}

/// `compact_session` 执行完毕后返回的终态、最新会话详情与可选新增检查点。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct CompactSessionResultDto {
    pub status: CompactSessionOutcomeDto,
    pub detail: SessionDetailDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub compaction: Option<SessionCompactionDto>,
}
