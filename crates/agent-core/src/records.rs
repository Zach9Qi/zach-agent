//! 会话、消息、Trace、文件快照与回合终态等持久化记录 IR。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ir::{ApprovalMode, Message, RunOutcome, StopReason, TokenUsage, ToolOutput};

/// 持久化会话元数据记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub approval_mode: ApprovalMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// 校验可选角色预设 ID：允许 `None`，`Some` 不得为空/纯空白或包含控制字符（含 `\0`）。
pub fn validate_optional_preset_id(preset_id: Option<&str>) -> Result<(), crate::CoreError> {
    if let Some(id) = preset_id {
        if id.trim().is_empty() {
            return Err(crate::CoreError::InvalidInput {
                message: "preset_id 不能为空或纯空白".into(),
            });
        }
        if id.chars().any(char::is_control) {
            return Err(crate::CoreError::InvalidInput {
                message: "preset_id 不能包含控制字符".into(),
            });
        }
    }
    Ok(())
}

/// 持久化消息记录（承载协议无关 IR）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    pub session_id: String,
    pub seq: u64,
    pub message: Message,
    pub created_at_ms: i64,
}

/// Trace 中单次工具调用的结局（ADR-0011 第 1 节）。
///
/// 与出参 `ToolOutput.is_error` 相互独立：取消路径发给模型的出参仍可能带 `is_error`，
/// 时间轴只按本字段区分“真实报错”与“被用户停止打断”。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceToolStatus {
    Completed,
    Error,
    Cancelled,
}

/// Trace 中单次工具调用的入参、出参、耗时与结局记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceToolRecord {
    pub tool_use_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub output: ToolOutput,
    pub duration_ms: u64,
    pub status: TraceToolStatus,
}

/// Trace 中单次模型调用尝试（Attempt）的结局状态（ADR-0034 第 3 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceAttemptStatus {
    Completed,
    Failed,
    Cancelled,
}

/// 单步内一次模型调用尝试的观测记录（与失败 `Attempt` 隔离，不写 `messages` 表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceAttemptRecord {
    pub attempt_index: u32,
    pub model: String,
    pub status: TraceAttemptStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    #[serde(default)]
    pub had_partial_output: bool,
    pub created_at_ms: i64,
}

/// 单步 Trace 的终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStepStatus {
    Completed,
    Cancelled,
    Failed,
}

impl TraceStepStatus {
    /// 与 SQLite `traces.status` 列一致的稳定字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    /// 解析存储层字符串；未知值返回 `None` 由调用方决定如何报错。
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// 单步执行的观测 Trace 记录，服务步骤时间轴、成本统计与跨轮上下文水位恢复。
///
/// `id` 固定为 `{run_id}:step:{step_index}`；`turn_seq` 为本轮锚定的 `Role::User` 消息序号，
/// 用于重启后按轮归并而不跨轮混排。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEntry {
    pub id: String,
    pub session_id: String,
    pub run_id: String,
    pub turn_seq: u64,
    pub step_index: u32,
    pub status: TraceStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 本步发出模型请求时使用的配置模型名（经 `before_model` 钩子改写后落定，不受上游带日期返回名覆写）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    pub usage: TokenUsage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<TraceToolRecord>,
    /// 本步已落盘助手消息的 `messages.seq`；未落盘助手消息或中止步为 `None`（ADR-0025 第 2 节）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_through_seq: Option<u64>,
    /// 本步模型请求前是否触发第 3 层确定性硬裁剪（ADR-0025 第 2 节）。
    #[serde(default)]
    pub context_hard_truncated: bool,
    /// 本步执行时所基于的最新压缩检查点 ID（ADR-0025 第 2 节）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_compaction_id: Option<String>,
    /// 本步发往模型的上下文配置指纹（覆盖协议、系统指令与工具定义），用于跨轮校验锚点有效性。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_fingerprint: Option<String>,
    /// 本步模型调用的实际费用（微美元）；未配置模型定价或调用在返回用量前失败时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
    /// 本步模型调用各次尝试的时间轴明细（未发生重试/失败时为空；ADR-0034 第 3 节）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<TraceAttemptRecord>,
    pub created_at_ms: i64,
}

/// 将多条已定价记录的微美元费用饱和累加；无任何已定价记录时返回 `None`，免费 `$0` 返回 `Some(0)`。
#[must_use]
pub fn sum_recorded_cost_micro_usd(costs: impl IntoIterator<Item = u64>) -> Option<u64> {
    costs.into_iter().fold(None, |acc, cost| {
        Some(acc.unwrap_or(0).saturating_add(cost))
    })
}

/// 内置文件工具变更前的文件原状快照（ADR-0023 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum FileSnapshotPreState {
    /// 写入前文件不存在（回退时删除新建文件）。
    Absent,
    /// 写入前文件原始二进制字节（无损保真，支持非 UTF-8 与任意换行符）。
    Bytes(Vec<u8>),
    /// 覆写前目标文件超过快照上限（2 MiB），仅登记告警标记、回退时跳过不改盘。
    Oversized { byte_len: u64 },
}

/// 单次内置文件工具写盘成功后上报的变更前快照载荷（ADR-0023 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedFileChange {
    pub workspace_root: String,
    pub canonical_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    pub inside_workspace: bool,
    pub path_key: String,
    pub pre_state: FileSnapshotPreState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_parents: Vec<String>,
}

/// 持久化于存储层的单条文件变更前快照记录（同会话同轮同 `path_key` 唯一，ADR-0023 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSnapshotRecord {
    pub id: String,
    pub session_id: String,
    pub turn_seq: u64,
    pub run_id: String,
    pub workspace_root: String,
    pub canonical_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    pub inside_workspace: bool,
    pub path_key: String,
    pub pre_state: FileSnapshotPreState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_parents: Vec<String>,
    pub created_at_ms: i64,
}

/// 持久化于存储层的单轮显式终态记录（同会话同轮唯一，ADR-0024 第 2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcomeRecord {
    pub session_id: String,
    pub turn_seq: u64,
    pub run_id: String,
    pub outcome: RunOutcome,
    pub finished_at_ms: i64,
}

/// 待随用户消息原子落盘的新增图片附件入参（ADR-0031）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAttachment {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// 用户消息待落盘或关联的单个图片附件入参：`BlobRef` 引用已预暂存的原件，`Inline` 随消息直接落盘（ADR-0031）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserAttachmentInput {
    BlobRef { sha256: String },
    Inline(NewAttachment),
}

/// 持久化于存储层的图片附件元数据记录（ADR-0031）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAttachmentRecord {
    pub sha256: String,
    pub media_type: String,
    pub byte_size: u64,
    pub width: u32,
    pub height: u32,
    pub created_at_ms: i64,
}

/// 附件生命周期清理结果统计（按空间配额 LRU 与启动期孤儿/`.tmp` 清扫）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentCleanupReport {
    pub deleted_attachments: u64,
    pub deleted_blobs: u64,
    pub reclaimed_bytes: u64,
    pub deleted_orphan_files: u64,
}
