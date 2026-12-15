//! 会话管理、消息历史、回退预检与 Token 用量 DTO。

use agent_core::{ApprovalMode, SessionRecord, TokenUsage};
use serde::{Deserialize, Serialize};

use super::attachments::{ImageAttachmentInput, SessionAttachmentDto};
use super::compaction::{ContextStatusDto, SessionCompactionDto};
use super::trace::TraceStepDto;

/// 发起单轮对话的入参。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SendMessageInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub session_id: Option<String>,
    pub content: String,
    /// 仅新建会话（`sessionId == null`）时允许携带初始工作区目录路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub workspace_root: Option<String>,
    /// 仅新建会话（`sessionId == null`）时允许携带初始审批模式；省略时取 `policy.defaultMode`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable, as = "Option<crate::ts_export::ApprovalModeProxy>"))]
    pub approval_mode: Option<ApprovalMode>,
    /// 新建会话时绑定角色预设，或继续已有会话时校验归属预设一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub preset_id: Option<String>,
    /// 随本轮消息新上传的图片附件列表；省略或空时按纯文本处理。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<ImageAttachmentInput>>")
    )]
    pub attachments: Vec<ImageAttachmentInput>,
    /// 本轮由用户显式点名的技能 ID 列表（如 `/skill:<id>`）；允许触发 `manual_only` 技能并在本轮 `RuntimeContext` 块中强化激活。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<Vec<String>>"))]
    pub explicit_skills: Vec<String>,
}

/// `send_message` 立即返回的启动确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct StartRunAck {
    pub session_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub workspace_root: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub approval_mode: ApprovalMode,
    /// 本轮会话生效角色预设 ID；通用无预设模式省略序列化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub preset_id: Option<String>,
    /// 本轮原子落盘的新图片附件权威编号与元数据；无新图时省略序列化。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<SessionAttachmentDto>>")
    )]
    pub attachments: Vec<SessionAttachmentDto>,
}

/// 取消指定会话当前运行的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct CancelRunInput {
    pub session_id: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub run_id: Option<String>,
}

/// `cancel_run` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct CancelRunAck {
    pub accepted: bool,
}

/// 从已落盘历史检查点续跑指定会话的入参（ADR-0034 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ResumeSessionInput {
    pub session_id: String,
}

/// 跳过指定会话活跃运行当前重试退避等待的入参（ADR-0034 第 3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SkipRetryWaitInput {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub run_id: Option<String>,
}

/// `skip_retry_wait` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SkipRetryWaitAck {
    pub accepted: bool,
}

/// 按会话 ID 查询或删除的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionIdInput {
    pub session_id: String,
}

/// 重命名会话的入参（契约见 ADR-0011 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct RenameSessionInput {
    pub session_id: String,
    pub title: String,
}

/// 绑定、切换或清空会话工作区的入参（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SetSessionWorkspaceInput {
    pub session_id: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub workspace_root: Option<String>,
}

/// 修改指定会话持久审批模式的入参（契约见 ADR-0028 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SetSessionApprovalModeInput {
    pub session_id: String,
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub approval_mode: ApprovalMode,
}

/// 左栏与详情复用的会话摘要 DTO（契约见 ADR-0011 第 4 节、ADR-0012 第 5 节、ADR-0028 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionSummaryDto {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub workspace_root: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub approval_mode: ApprovalMode,
    /// 会话绑定的角色预设 ID；未绑定角色预设的通用会话省略序列化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub preset_id: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub updated_at_ms: i64,
    pub is_active: bool,
    /// 会话已落库步骤与压缩检查点的累计费用（微美元）；至少含 1 条已定价记录时为 `Some`，严格区分免费 `Some(0)` 与未知 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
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
            preset_id: record.preset_id,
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
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionCostSummaryDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_micro_usd: u64,
    pub priced_steps: u32,
    pub unpriced_steps: u32,
    pub priced_compactions: u32,
    pub unpriced_compactions: u32,
}

/// `delete_session` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct DeleteSessionAck {
    pub deleted: bool,
}

/// 面向前端展示的消息角色（仅投影用户与助手逻辑回合，绝不暴露独立 `tool` 消息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "ChatMessageRole", export_to = "chat/")
)]
pub enum ChatMessageRoleDto {
    User,
    Assistant,
}

/// 单轮运行的终态分类 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "RunFinishedOutcome", export_to = "chat/")
)]
pub enum RunFinishedOutcomeDto {
    Completed,
    Cancelled,
    MaxStepsExceeded,
    Failed,
}

/// 归一化 Token 用量 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct TokenUsageDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub input_tokens: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub output_tokens: u64,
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
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ChatMessageDto {
    pub id: String,
    pub role: ChatMessageRoleDto,
    pub content: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub status: Option<RunFinishedOutcomeDto>,
    /// 本回合全部步骤 Token 用量之和；无 Trace 的旧会话省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub usage: Option<TokenUsageDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<Vec<TraceStepDto>>"))]
    pub steps: Vec<TraceStepDto>,
    /// 本条用户消息附带的图片附件列表；无附件时省略序列化。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<SessionAttachmentDto>>")
    )]
    pub attachments: Vec<SessionAttachmentDto>,
}

/// 预览或执行会话回退的入参（`preview_rewind` 与 `rewind_session` 共用，契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct RewindSessionInput {
    pub session_id: String,
    pub message_id: String,
}

/// 单条受影响文件在回退时执行的磁盘动作分类（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "RewindFileAction", export_to = "chat/")
)]
pub enum RewindFileActionDto {
    Restore,
    Delete,
    Unrestorable,
}

/// 回退预览中单条受影响文件摘要（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct RewindAffectedFileDto {
    pub display_path: String,
    pub canonical_path: String,
    pub workspace_root: String,
    pub inside_workspace: bool,
    pub action: RewindFileActionDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub unrestorable_byte_len: Option<u64>,
}

/// `preview_rewind` 返回的回退影响预检结果（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct RewindPreviewDto {
    pub session_id: String,
    pub message_id: String,
    pub target_content: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub removed_user_turns: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub subsequent_user_turns: usize,
    pub affected_files: Vec<RewindAffectedFileDto>,
    pub has_terminal_exec: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub blocked_reason: Option<String>,
}

/// `rewind_session` 成功执行后的最新会话详情与文件还原统计（契约见 ADR-0023 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct RewindSessionResultDto {
    pub detail: SessionDetailDto,
    pub restored_prompt: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub restored_file_count: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub deleted_file_count: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub skipped_unrestorable_count: usize,
}

/// `get_session_detail` 返回的会话详情 DTO（契约见 ADR-0011 第 4 节、ADR-0025 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionDetailDto {
    pub session: SessionSummaryDto,
    pub messages: Vec<ChatMessageDto>,
    pub is_active: bool,
    /// 当前会话末回合是否满足检查点续跑条件（ADR-0034 第 4 节）。
    #[serde(default)]
    pub resumable: bool,
    #[serde(default)]
    pub compactions: Vec<SessionCompactionDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub context_status: Option<ContextStatusDto>,
    /// 会话累计费用明细与覆盖统计；无任何已定价记录时为 `None` 并省略序列化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cost_summary: Option<SessionCostSummaryDto>,
}
