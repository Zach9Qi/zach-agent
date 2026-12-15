//! 上下文遥测、检查点式摘要压缩 IR 与压缩 SPI 请求/Hook 契约（ADR-0025 第 2 节）。

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::ir::{
    ContentBlock, PromptCachePolicy, ProtocolKind, ReasoningConfig, Role, SystemPrompt, TokenUsage,
    ToolDefinition,
};
use crate::records::StoredMessage;

/// 压缩重注专用的已授权活跃技能指令正文快照（纯数据结构，不含磁盘 IO 与 YAML 解析）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSkillReinjection {
    pub skill_id: String,
    pub display_name: String,
    pub content: String,
}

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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_skill_ids: Vec<String>,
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
    /// 纯权威上下文：来自最近一步正常完成的真实模型用量（扣除不回传推理 Token），
    /// 且之后无未送模新增消息、未发生小窗微裁剪漂移或硬裁剪。
    Exact,
    /// 混合估算上下文：以最近一步真实用量为锚点并叠加未送模消息估算（或小窗微裁剪漂移），
    /// 供后端自动压缩水位线与第 3 层硬裁剪护栏使用。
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
    /// 本步输出中属于隐藏推理的 Token 数（`output_tokens` 已含此项，推算下轮起点时饱和扣减）。
    #[serde(default)]
    pub reasoning_tokens: u64,
}

/// 上下文六大模块的估算 Token 分布（严格满足 6 项之和等于 `ContextTelemetry::used_tokens`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContextTokenBreakdown {
    #[serde(default)]
    pub system_tokens: u64,
    #[serde(default)]
    pub tools_tokens: u64,
    #[serde(default)]
    pub summary_tokens: u64,
    #[serde(default)]
    pub conversation_tokens: u64,
    #[serde(default)]
    pub tool_io_tokens: u64,
    #[serde(default)]
    pub media_tokens: u64,
}

impl ContextTokenBreakdown {
    /// 计算六项分摊的饱和总和。
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.system_tokens
            .saturating_add(self.tools_tokens)
            .saturating_add(self.summary_tokens)
            .saturating_add(self.conversation_tokens)
            .saturating_add(self.tool_io_tokens)
            .saturating_add(self.media_tokens)
    }
}

/// `Context::prepare` 返回的上下文水位与裁剪观测遥测。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContextTelemetry {
    pub used_tokens: u64,
    #[serde(default)]
    pub breakdown: ContextTokenBreakdown,
    pub window_tokens: u64,
    /// `window_tokens` 是否来自模型目录或用户覆写的明确对齐值（`false` 表示回退 200k 兜底窗口）。
    #[serde(default)]
    pub window_tokens_known: bool,
    pub input_budget_tokens: u64,
    pub auto_compact_threshold_tokens: u64,
    pub usage_source: ContextUsageSource,
    pub compaction_recommended: bool,
    pub applied_micro_prune: bool,
    pub applied_hard_truncate: bool,
}

/// 计算单步模型请求上下文配置指纹（覆盖协议、双段不可变系统提示与完整工具定义，128 位 FNV-1a 十六进制串）。
///
/// 用于跨轮与刷新时校验协议、工作区工具集或系统提示两段是否发生变化，变化时立即失效旧用量锚点；
/// `SystemPrompt.cache_key` 仅用于协议缓存路由，不参与指纹计算。
#[must_use]
pub fn compute_context_fingerprint(
    protocol: ProtocolKind,
    system: Option<&SystemPrompt>,
    tools: &[ToolDefinition],
) -> String {
    const FNV_OFFSET_BASIS_128: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const FNV_PRIME_128: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    fn update_bytes(hash: &mut u128, bytes: &[u8]) {
        for &byte in bytes {
            *hash ^= u128::from(byte);
            *hash = hash.wrapping_mul(FNV_PRIME_128);
        }
    }

    fn update_len_prefixed(hash: &mut u128, bytes: &[u8]) {
        update_bytes(hash, &(bytes.len() as u64).to_le_bytes());
        update_bytes(hash, bytes);
    }

    let mut hash = FNV_OFFSET_BASIS_128;
    let protocol_tag = match protocol {
        ProtocolKind::AnthropicMessages => "anthropic_messages",
        ProtocolKind::OpenAiResponses => "openai_responses",
        ProtocolKind::OpenAiChatCompletions => "openai_chat_completions",
    };
    update_len_prefixed(&mut hash, protocol_tag.as_bytes());

    match system.filter(|prompt| !prompt.is_empty()) {
        Some(prompt) => {
            update_bytes(&mut hash, &[1]);
            for segment in [prompt.static_text(), prompt.session_text()] {
                match segment {
                    Some(text) => {
                        update_bytes(&mut hash, &[1]);
                        update_len_prefixed(&mut hash, text.as_bytes());
                    }
                    None => update_bytes(&mut hash, &[0]),
                }
            }
        }
        None => update_bytes(&mut hash, &[0]),
    }

    update_bytes(&mut hash, &(tools.len() as u64).to_le_bytes());
    for tool in tools {
        update_len_prefixed(&mut hash, tool.name.as_bytes());
        update_len_prefixed(&mut hash, tool.description.as_bytes());
        let schema_json = serde_json::to_string(&tool.input_schema).unwrap_or_default();
        update_len_prefixed(&mut hash, schema_json.as_bytes());
        let strict_tag = match tool.strict {
            None => 0u8,
            Some(false) => 1u8,
            Some(true) => 2u8,
        };
        update_bytes(&mut hash, &[strict_tag]);
    }

    format!("{hash:032x}")
}

/// 传给 `Context::compact` 的会话摘要压缩请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRequest {
    pub session_id: String,
    pub protocol: ProtocolKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemPrompt>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>,
    /// 主对话生效的推理强度配置：Forked 压缩原样透传以避免修改 `thinking` 击穿前缀缓存（ADR-0033 第 3 节）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningConfig>,
    /// 主对话生效的提示词缓存策略：Forked 压缩沿用同级 TTL 复用热缓存，兜底路径强制切为 `Disabled`。
    #[serde(default)]
    pub cache_policy: PromptCachePolicy,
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

/// 从 `load_skill` 工具入参中提取去首尾空白后的非空技能 ID。
#[must_use]
pub fn extract_load_skill_name(input: &serde_json::Value) -> Option<&str> {
    input
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn push_lru_skill_id(order: &mut Vec<String>, skill_id: &str) {
    let trimmed = skill_id.trim();
    if trimmed.is_empty() {
        return;
    }
    order.retain(|existing| existing != trimmed);
    order.push(trimmed.to_owned());
}

/// 依据基线活跃技能（LRU 从旧到新）与增量历史中最新成功配对的 `load_skill` 调用，同步计算活跃技能 ID 列表。
#[must_use]
pub fn sync_active_skill_ids(initial_ids: &[String], messages: &[StoredMessage]) -> Vec<String> {
    let mut order = Vec::with_capacity(initial_ids.len());
    for id in initial_ids {
        push_lru_skill_id(&mut order, id);
    }
    if messages.is_empty() {
        return order;
    }

    let mut ordered: Vec<&StoredMessage> = messages.iter().collect();
    ordered.sort_by_key(|msg| msg.seq);

    let mut pending_load_skills: HashMap<&str, &str> = HashMap::new();
    for msg in ordered {
        match msg.message.role {
            Role::Assistant => {
                for block in &msg.message.content {
                    if let ContentBlock::ToolUse { id, name, input } = block
                        && name == "load_skill"
                        && let Some(skill_id) = extract_load_skill_name(input)
                    {
                        pending_load_skills.insert(id.as_str(), skill_id);
                    }
                }
            }
            Role::User | Role::Tool => {
                for block in &msg.message.content {
                    if let ContentBlock::ToolResult {
                        tool_use_id,
                        is_error,
                        ..
                    } = block
                        && !*is_error
                        && let Some(skill_id) = pending_load_skills.remove(tool_use_id.as_str())
                    {
                        push_lru_skill_id(&mut order, skill_id);
                    }
                }
            }
        }
    }
    order
}
