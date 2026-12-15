//! 覆盖三大模型协议的协议无关中间表示（IR）与生命周期事件。

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::compaction::{
    ActiveSkillReinjection, CompactionDetails, CompactionRecord, CompactionTriggerKind,
    ContextTelemetry, ContextUsageSource, LastStepUsage,
};
pub use crate::records::{
    AttachmentCleanupReport, CapturedFileChange, FileSnapshotPreState, FileSnapshotRecord,
    NewAttachment, SessionAttachmentRecord, SessionRecord, StoredMessage, TraceAttemptRecord,
    TraceAttemptStatus, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
    TurnOutcomeRecord,
};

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

/// 工具返回的轻量化图片引用，统一按 SHA-256 外置去重存储，严禁携带原始 Base64 载荷或宿主机绝对路径（ADR-0031）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolImageRef {
    pub sha256: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
}

/// 工具执行结果的单个内容项（文本、外置图片引用或运行期水化图片）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ToolResultContent {
    Text(String),
    Image(ImageSource),
    ImageRef(ToolImageRef),
}

fn redact_tool_image_ref(img_ref: &ToolImageRef) -> ToolImageRef {
    img_ref.clone()
}

fn map_tool_result_item<FText, FUrl>(
    item: &ToolResultContent,
    map_text: &mut FText,
    map_url: &mut FUrl,
    strip_base64: bool,
) -> ToolResultContent
where
    FText: FnMut(&str) -> String,
    FUrl: FnMut(&str) -> String,
{
    match item {
        ToolResultContent::Text(text) => ToolResultContent::Text(map_text(text)),
        ToolResultContent::Image(ImageSource::Url { url }) => {
            ToolResultContent::Image(ImageSource::Url { url: map_url(url) })
        }
        ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
            if strip_base64 {
                ToolResultContent::Text(format!("[image omitted: {media_type}]"))
            } else {
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: media_type.clone(),
                    data: data.clone(),
                })
            }
        }
        ToolResultContent::ImageRef(img_ref) => {
            ToolResultContent::ImageRef(redact_tool_image_ref(img_ref))
        }
    }
}

/// 单次工具调用返回的结构化输出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: Vec<ToolResultContent>,
    pub is_error: bool,
    /// 可选 UI 展示文本（如保留安全 SGR 色彩的终端输出），仅供前端展示与 Trace 落盘，绝不拼入发往模型的 `ToolResult`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
}

impl ToolOutput {
    fn map_inner<FText, FUrl, FDisplay>(
        &self,
        mut map_text: FText,
        mut map_url: FUrl,
        mut map_display: FDisplay,
        strip_base64: bool,
    ) -> Self
    where
        FText: FnMut(&str) -> String,
        FUrl: FnMut(&str) -> String,
        FDisplay: FnMut(&str) -> String,
    {
        let content = self
            .content
            .iter()
            .map(|item| map_tool_result_item(item, &mut map_text, &mut map_url, strip_base64))
            .collect();
        let display_text = self.display_text.as_deref().map(&mut map_display);
        Self {
            content,
            is_error: self.is_error,
            display_text,
        }
    }

    /// 统一遍历输出内容项与展示文本执行变换（保留 `ToolImageRef` 结构供 DTO 再转换）。
    #[must_use]
    pub fn map_text_and_url_with_display<FText, FUrl, FDisplay>(
        &self,
        map_text: FText,
        map_url: FUrl,
        map_display: FDisplay,
    ) -> Self
    where
        FText: FnMut(&str) -> String,
        FUrl: FnMut(&str) -> String,
        FDisplay: FnMut(&str) -> String,
    {
        self.map_inner(map_text, map_url, map_display, false)
    }

    /// 统一执行落盘前脱敏并剥离任何残余内联 `Base64` 图片，覆盖文本、`display_text` 与 URL。
    #[must_use]
    pub fn sanitize_for_persistence<FText, FUrl, FDisplay>(
        &self,
        map_text: FText,
        map_url: FUrl,
        map_display: FDisplay,
    ) -> Self
    where
        FText: FnMut(&str) -> String,
        FUrl: FnMut(&str) -> String,
        FDisplay: FnMut(&str) -> String,
    {
        self.map_inner(map_text, map_url, map_display, true)
    }

    /// 统一遍历输出内容项、`ToolImageRef` 与展示文本执行文本与 URL 变换。
    #[must_use]
    pub fn map_text_and_url<FText, FUrl>(&self, mut map_text: FText, mut map_url: FUrl) -> Self
    where
        FText: FnMut(&str) -> String,
        FUrl: FnMut(&str) -> String,
    {
        let content = self
            .content
            .iter()
            .map(|item| map_tool_result_item(item, &mut map_text, &mut map_url, false))
            .collect();
        let display_text = self.display_text.as_deref().map(&mut map_text);
        Self {
            content,
            is_error: self.is_error,
            display_text,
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
    /// 轮次运行时上下文块（本地日期、审批模式变更、显式技能点名等）：
    /// 仅附着在 `Role::User` 消息随消息落盘以保持历史前缀 Append-Only 稳定，
    /// 出站由三协议编码为文本块，前端会话投影自动隐藏（ADR-0033 第 1 节）。
    RuntimeContext {
        text: String,
    },
    Image {
        source: ImageSource,
    },
    /// 持久化图片附件引用锚点；送模前必须由运行期 Hook 水化。
    ImageRef {
        sha256: String,
        media_type: String,
        #[serde(default)]
        byte_size: u64,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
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
    pub system: Option<SystemPrompt>,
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
    #[serde(default)]
    pub cache_policy: PromptCachePolicy,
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

mod approval;
mod events;
mod image;
mod image_outbound;
mod system_prompt;

pub use approval::*;
pub use events::*;
pub use image::*;
pub use image_outbound::*;
pub use system_prompt::*;

/// 检查单条工具输出中是否仍残留内联 `ImageSource::Base64` 载荷。
#[must_use]
pub fn tool_output_contains_inline_base64(output: &ToolOutput) -> bool {
    output
        .content
        .iter()
        .any(|item| matches!(item, ToolResultContent::Image(ImageSource::Base64 { .. })))
}

/// 检查单条消息及其嵌套 `ToolResult` 中是否仍残留内联 `ImageSource::Base64` 载荷。
#[must_use]
pub fn message_contains_inline_base64(message: &Message) -> bool {
    message.content.iter().any(|block| match block {
        ContentBlock::Image {
            source: ImageSource::Base64 { .. },
        } => true,
        ContentBlock::ToolResult { content, .. } => content
            .iter()
            .any(|item| matches!(item, ToolResultContent::Image(ImageSource::Base64 { .. }))),
        _ => false,
    })
}

/// 拒绝向持久化层写入任何内联 `ImageSource::Base64` 消息。
pub fn validate_no_inline_base64_messages(
    messages: &[StoredMessage],
) -> Result<(), crate::CoreError> {
    for msg in messages {
        if message_contains_inline_base64(&msg.message) {
            return Err(crate::CoreError::InvalidInput {
                message: format!("消息 `{}` 包含禁止持久化的内联 Base64 图片载荷", msg.id),
            });
        }
    }
    Ok(())
}

/// 拒绝向 Trace 持久化层写入任何内联 `ImageSource::Base64` 工具输出。
pub fn validate_no_inline_base64_traces(entries: &[TraceEntry]) -> Result<(), crate::CoreError> {
    for entry in entries {
        if entry
            .tool_calls
            .iter()
            .any(|call| tool_output_contains_inline_base64(&call.output))
        {
            return Err(crate::CoreError::InvalidInput {
                message: format!(
                    "Trace `{}` 包含禁止持久化的内联 Base64 工具图片载荷",
                    entry.id
                ),
            });
        }
    }
    Ok(())
}
