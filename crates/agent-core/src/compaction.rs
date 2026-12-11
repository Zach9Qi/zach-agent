//! 上下文遥测、检查点式摘要压缩 IR 与压缩 SPI 请求/Hook 契约（ADR-0025 第 2 节）。

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::ir::{ProtocolKind, TokenUsage, ToolDefinition};
use crate::records::StoredMessage;

/// 上下文压缩的触发来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTriggerKind {
    Auto,
    Manual,
    OverflowRecovery,
}

/// 检查点式压缩的附加结构化观测明细。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionDetails {
    pub trigger_kind: CompactionTriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub tokens_before: u64,
    pub tokens_after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    /// 本次摘要生成消耗的微美元费用；未配置定价、非模型生成或未记录时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_prompt: Option<String>,
}

/// 持久化于存储层的非破坏性会话压缩检查点（ADR-0025 第 2、4 节）。
///
/// 冻结不变量：`id`、`session_id`、`summary_text` 非空白，且
/// `anchor_turn_seq <= source_max_seq < first_kept_seq`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRecord {
    pub id: String,
    pub session_id: String,
    pub anchor_turn_seq: u64,
    pub source_max_seq: u64,
    pub first_kept_seq: u64,
    pub summary_text: String,
    pub details: CompactionDetails,
    pub created_at_ms: i64,
}

impl CompactionRecord {
    /// 校验压缩检查点落盘与 Hook `Override` 共享的结构不变量。
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.id.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "compaction.id 不能为空或纯空白".into(),
            });
        }
        if self.session_id.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "compaction.session_id 不能为空或纯空白".into(),
            });
        }
        if self.summary_text.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "compaction.summary_text 不能为空或纯空白".into(),
            });
        }
        if self.anchor_turn_seq > self.source_max_seq {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "压缩检查点 `{}` 序号非法：anchor_turn_seq ({}) 必须 <= source_max_seq ({})",
                    self.id, self.anchor_turn_seq, self.source_max_seq
                ),
            });
        }
        if self.source_max_seq >= self.first_kept_seq {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "压缩检查点 `{}` 序号非法：source_max_seq ({}) 必须 < first_kept_seq ({})",
                    self.id, self.source_max_seq, self.first_kept_seq
                ),
            });
        }
        Ok(())
    }
}

/// 上下文用量遥测的数据来源分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextUsageSource {
    ExactPlusDelta,
    #[default]
    Estimated,
}

/// 上一步正常完成且未经硬裁剪的真实模型 Token 用量锚点（要求 `input_tokens > 0`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastStepUsage {
    pub through_seq: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// `Context::prepare` 返回的上下文水位与裁剪观测遥测。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContextTelemetry {
    pub used_tokens: u64,
    #[serde(default)]
    pub system_tokens: u64,
    #[serde(default)]
    pub tools_tokens: u64,
    #[serde(default)]
    pub messages_tokens: u64,
    pub window_tokens: u64,
    pub input_budget_tokens: u64,
    pub auto_compact_threshold_tokens: u64,
    pub usage_source: ContextUsageSource,
    pub compaction_recommended: bool,
    pub applied_micro_prune: bool,
    pub applied_hard_truncate: bool,
}

/// 传给 `Context::compact` 的会话摘要压缩请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRequest {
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
    pub max_context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    pub trigger_kind: CompactionTriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_instructions: Option<String>,
}

/// 传给 `Hook::before_compact` 的可变压缩上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionHookContext {
    pub session_id: String,
    pub protocol: ProtocolKind,
    pub model: String,
    pub trigger_kind: CompactionTriggerKind,
    pub history_len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_compaction: Option<CompactionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_instructions: Option<String>,
}

/// `Hook::before_compact` 返回的压缩裁决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum CompactionHookDecision {
    Continue,
    Skip { reason: String },
    Override { record: Box<CompactionRecord> },
}
