//! 覆盖三大模型协议的协议无关中间表示（IR）与生命周期事件。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 上游模型协议类别，用于标记不透明推理载荷的来源并在跨协议切换时鉴权。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    AnthropicMessages,
    OpenAiChatCompletions,
    OpenAiResponses,
}

/// 三大协议共同支持的全局通用推理强度档位（单一真相源，跨协议切换自动适配）。
pub const UNIVERSAL_REASONING_EFFORTS: &[ReasoningEffort] = &[
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::XHigh,
    ReasoningEffort::Max,
];

impl ProtocolKind {
    /// 返回该协议除“默认”外可选的推理强度档位（单一真相源，ADR-0014 决策 2）。
    #[must_use]
    pub const fn supported_reasoning_efforts(self) -> &'static [ReasoningEffort] {
        match self {
            Self::AnthropicMessages => UNIVERSAL_REASONING_EFFORTS,
            Self::OpenAiChatCompletions | Self::OpenAiResponses => &[
                ReasoningEffort::Off,
                ReasoningEffort::Minimal,
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::XHigh,
                ReasoningEffort::Max,
            ],
        }
    }
}

/// 会话消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

/// 协议无关推理强度七值并集（ADR-0014 决策 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    #[serde(rename = "none")]
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

/// 模型推理配置；`ModelRequest.reasoning` 为 `None` 表示“模型默认”，适配器不发送推理参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningConfig {
    pub effort: ReasoningEffort,
}

/// 图片数据来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImageSource {
    Base64 { media_type: String, data: String },
    Url { url: String },
}

/// 工具执行结果的单个内容项（文本或图片）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ToolResultContent {
    Text(String),
    Image(ImageSource),
}

/// 单次工具调用返回的结构化输出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: Vec<ToolResultContent>,
    pub is_error: bool,
}

impl ToolOutput {
    /// 统一遍历输出内容项，对文本与图片 URL 分别执行变换，Base64 图片原样保留。
    #[must_use]
    pub fn map_text_and_url<FText, FUrl>(&self, mut map_text: FText, mut map_url: FUrl) -> Self
    where
        FText: FnMut(&str) -> String,
        FUrl: FnMut(&str) -> String,
    {
        let content = self
            .content
            .iter()
            .map(|item| match item {
                ToolResultContent::Text(text) => ToolResultContent::Text(map_text(text)),
                ToolResultContent::Image(ImageSource::Url { url }) => {
                    ToolResultContent::Image(ImageSource::Url { url: map_url(url) })
                }
                ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: media_type.clone(),
                        data: data.clone(),
                    })
                }
            })
            .collect();
        Self {
            content,
            is_error: self.is_error,
        }
    }
}

/// 带源协议标记的不透明推理载荷（如 Anthropic `signature`/`data`、Responses `encrypted_content`）。
///
/// 跨协议不可互用：仅当目标适配器协议与 `protocol` 一致时才允许出站回传。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningOpaque {
    pub protocol: ProtocolKind,
    pub payload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// 消息内的多模态与推理内容块。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        source: ImageSource,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Vec<ToolResultContent>,
        is_error: bool,
    },
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opaque: Option<ReasoningOpaque>,
    },
    RedactedThinking {
        opaque: ReasoningOpaque,
    },
}

/// 单条协议无关消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

/// 暴露给模型的工具契约定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

/// 发送给 `ModelProvider` 的协议无关请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningConfig>,
}

/// 模型生成结束原因，覆盖三大协议已知枚举并以 `Other` 承接未知扩展值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    ContentFilter,
    PauseTurn,
    ContextWindowExceeded,
    Other(String),
}

/// 归一化后的完整 Token 用量。
///
/// 统一口径：`input_tokens` 为总输入（含缓存读写），`output_tokens` 为总输出（含推理）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TokenUsage {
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

/// 流式事件中携带的部分 Token 用量；未重发的字段必须保持 `None` 以防覆盖先前的有效计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PartialUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

/// 流式内容块的开启类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamBlockKind {
    Text,
    Thinking,
    RedactedThinking { opaque: ReasoningOpaque },
    ToolUse { id: String, name: String },
}

/// 流式内容块的增量分片。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum StreamBlockDelta {
    Text(String),
    Thinking(String),
    ThinkingOpaque(ReasoningOpaque),
    ToolInputJson(String),
}

/// 模型协议适配器向上层内核输出的统一流式事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ModelStreamEvent {
    MessageStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<PartialUsage>,
    },
    BlockStart {
        index: u32,
        kind: StreamBlockKind,
    },
    BlockDelta {
        index: u32,
        delta: StreamBlockDelta,
    },
    BlockStop {
        index: u32,
    },
    MessageDelta {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReason>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<PartialUsage>,
    },
    MessageStop,
}

/// 单个模型步骤收敛后的完整响应快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub content: Vec<ContentBlock>,
    pub stop_reason: StopReason,
    pub usage: TokenUsage,
}

/// 审批风险等级，按低到高有序排列以便多 Hook 汇聚取高。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// 向人工或上层宿主发起的工具执行审批请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub session_id: String,
    pub step_index: u32,
    pub tool_use_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub reason: String,
    pub risk_level: RiskLevel,
}

/// 审批处理结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Deny { reason: String },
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

/// 持久化会话元数据记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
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

/// 单步 Trace 的终态；旧版数据缺省视为 `Completed`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStepStatus {
    #[default]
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

/// 单步执行的观测 Trace 记录，服务步骤时间轴与成本统计。
///
/// `id` 固定为 `{run_id}:step:{step_index}`；`turn_seq` 为本轮锚定的 `Role::User` 消息序号，
/// 用于重启后按轮归并而不跨轮混排。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEntry {
    pub id: String,
    pub session_id: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub turn_seq: u64,
    pub step_index: u32,
    #[serde(default)]
    pub status: TraceStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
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
    pub created_at_ms: i64,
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
