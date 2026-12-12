//! 会话管理、消息与步骤 Trace 历史投影、工具输出脱敏与 Token 用量 DTO。

use agent_core::{
    ApprovalMode, ImageSource, SessionRecord, StopReason, TokenUsage, ToolOutput, ToolResultContent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::compaction::{ContextStatusDto, SessionCompactionDto};

/// 发起单轮对话的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendMessageInput {
    #[serde(default)]
    pub session_id: Option<String>,
    pub content: String,
    /// 仅新建会话（`sessionId == null`）时允许携带初始工作区目录路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    /// 仅新建会话（`sessionId == null`）时允许携带初始审批模式；省略时取 `policy.defaultMode`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<ApprovalMode>,
}

/// `send_message` 立即返回的启动确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunAck {
    pub session_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub approval_mode: ApprovalMode,
}

/// 取消指定会话当前运行的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelRunInput {
    pub session_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
}

/// `cancel_run` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelRunAck {
    pub accepted: bool,
}

/// 按会话 ID 查询或删除的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionIdInput {
    pub session_id: String,
}

/// 重命名会话的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameSessionInput {
    pub session_id: String,
    pub title: String,
}

/// 绑定、切换或清空会话工作区的入参（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSessionWorkspaceInput {
    pub session_id: String,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// 修改指定会话持久审批模式的入参（契约见 ADR-0028 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSessionApprovalModeInput {
    pub session_id: String,
    pub approval_mode: ApprovalMode,
}

/// 左栏与详情复用的会话摘要 DTO（契约见 ADR-0011 第 4 节、ADR-0012 第 5 节、ADR-0028 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummaryDto {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub approval_mode: ApprovalMode,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub is_active: bool,
    /// 会话已落库步骤与压缩检查点的累计费用（微美元）；至少含 1 条已定价记录时为 `Some`，严格区分免费 `Some(0)` 与未知 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
}

impl SessionSummaryDto {
    /// 由底层 `SessionRecord` 与当前活跃运行态构造摘要 DTO（不含累计费用）。
    #[must_use]
    pub fn from_record(record: SessionRecord, is_active: bool) -> Self {
        Self::from_record_with_cost(record, is_active, None)
    }

    /// 由底层 `SessionRecord`、当前活跃运行态与可选累计费用构造摘要 DTO。
    #[must_use]
    pub fn from_record_with_cost(
        record: SessionRecord,
        is_active: bool,
        cost_micro_usd: Option<u64>,
    ) -> Self {
        Self {
            id: record.id,
            title: record.title,
            model: record.model,
            workspace_root: record.workspace_root,
            approval_mode: record.approval_mode,
            created_at_ms: record.created_at_ms,
            updated_at_ms: record.updated_at_ms,
            is_active,
            cost_micro_usd,
        }
    }
}

/// 会话级微美元费用汇总（至少含 1 条已定价步骤或压缩检查点时输出，ADR-0027）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionCostSummaryDto {
    pub total_micro_usd: u64,
    pub priced_steps: u32,
    pub unpriced_steps: u32,
    pub priced_compactions: u32,
    pub unpriced_compactions: u32,
}

/// `delete_session` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionAck {
    pub deleted: bool,
}

/// 面向前端展示的消息角色（仅投影用户与助手逻辑回合，绝不暴露独立 `tool` 消息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageRoleDto {
    User,
    Assistant,
}

/// 单轮运行的终态分类 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFinishedOutcomeDto {
    Completed,
    Cancelled,
    MaxStepsExceeded,
    Failed,
}

/// 归一化 Token 用量 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageDto {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl From<TokenUsage> for TokenUsageDto {
    fn from(usage: TokenUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            total_tokens: usage.total_tokens,
        }
    }
}

/// 历史会话详情中的单条对话消息 DTO（T-018 冻结基础字段，T-019/T-071 扩展，契约见 ADR-0011 第 4 节、ADR-0023 第 1 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageDto {
    pub id: String,
    pub role: ChatMessageRoleDto,
    pub content: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RunFinishedOutcomeDto>,
    /// 本回合全部步骤 Token 用量之和；无 Trace 的旧会话省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TraceStepDto>,
}

/// 预览或执行会话回退的入参（`preview_rewind` 与 `rewind_session` 共用，契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RewindSessionInput {
    pub session_id: String,
    pub message_id: String,
}

/// 单条受影响文件在回退时执行的磁盘动作分类（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindFileActionDto {
    Restore,
    Delete,
    Unrestorable,
}

/// 回退预览中单条受影响文件摘要（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindAffectedFileDto {
    pub display_path: String,
    pub canonical_path: String,
    pub workspace_root: String,
    pub inside_workspace: bool,
    pub action: RewindFileActionDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unrestorable_byte_len: Option<u64>,
}

/// `preview_rewind` 返回的回退影响预检结果（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindPreviewDto {
    pub session_id: String,
    pub message_id: String,
    pub target_content: String,
    pub removed_user_turns: usize,
    pub subsequent_user_turns: usize,
    pub affected_files: Vec<RewindAffectedFileDto>,
    pub has_terminal_exec: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// `rewind_session` 成功执行后的最新会话详情与文件还原统计（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindSessionResultDto {
    pub detail: SessionDetailDto,
    pub restored_prompt: String,
    pub restored_file_count: usize,
    pub deleted_file_count: usize,
    pub skipped_unrestorable_count: usize,
}

/// `get_session_detail` 返回的会话详情 DTO（契约见 ADR-0011 第 4 节、ADR-0025 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailDto {
    pub session: SessionSummaryDto,
    pub messages: Vec<ChatMessageDto>,
    pub is_active: bool,
    #[serde(default)]
    pub compactions: Vec<SessionCompactionDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_status: Option<ContextStatusDto>,
    /// 会话累计费用明细与覆盖统计；无任何已定价记录时为 `None` 并省略序列化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_summary: Option<SessionCostSummaryDto>,
}

/// 模型停止原因 DTO，与内核 `StopReason` 的 `{ kind, value? }` 序列化结构一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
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

/// 工具输出中的图片来源 DTO；URL 已清洗 userinfo 与敏感查询参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ImageSourceDto {
    Base64 { media_type: String, data: String },
    Url { url: String },
}

/// 工具输出的单个内容项 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ToolResultContentDto {
    Text { text: String },
    Image { source: ImageSourceDto },
}

/// 经脱敏的工具输出 DTO（`isError` 映射内核 `is_error`，`displayText` 承载保留安全 SGR 色彩的 UI 展示文本）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputDto {
    pub content: Vec<ToolResultContentDto>,
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
                    ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                        ToolResultContentDto::Image {
                            source: ImageSourceDto::Base64 { media_type, data },
                        }
                    }
                    ToolResultContent::Image(ImageSource::Url { url }) => {
                        ToolResultContentDto::Image {
                            source: ImageSourceDto::Url { url },
                        }
                    }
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
pub enum ToolCallStatusDto {
    Running,
    Completed,
    Error,
    Cancelled,
}

/// 单步在时间轴上的状态；`running` 仅由前端实时归并产生，历史投影不会输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStepStatusDto {
    Running,
    Completed,
    Cancelled,
    Failed,
}

/// 时间轴中单次工具调用的入参、出参与耗时（均已脱敏）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceToolCallDto {
    pub tool_use_id: String,
    pub tool_name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ToolOutputDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub status: ToolCallStatusDto,
}

/// 时间轴中单个 ReAct 步骤的投影（契约见 ADR-0011 第 4 节、ADR-0017 第 1 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceStepDto {
    pub id: String,
    pub step_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReasonDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_redacted_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub tool_calls: Vec<TraceToolCallDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub status: TraceStepStatusDto,
}
