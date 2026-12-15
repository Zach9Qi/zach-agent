//! 流式模型事件收敛器 `ResponseAccumulator`。
//!
//! 消费协议无关的 `ModelStreamEvent` 序列，按块 `index` 拼装完整内容块，
//! 并按 ADR-0007 字段级最新非 `None` 规则合并 `PartialUsage`。

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::error::{CoreError, ProviderRecoveryAction};
use crate::ir::{
    ContentBlock, ModelResponse, ModelStreamEvent, PartialUsage, ReasoningOpaque, StopReason,
    StreamBlockDelta, StreamBlockKind, TokenUsage,
};

#[derive(Debug)]
enum BlockBuilder {
    Text {
        text: String,
    },
    Thinking {
        text: String,
        opaque: Option<ReasoningOpaque>,
    },
    RedactedThinking {
        opaque: ReasoningOpaque,
    },
    ToolUse {
        id: String,
        name: String,
        input_json: String,
    },
}

#[derive(Debug)]
struct BlockSlot {
    builder: BlockBuilder,
    stopped: bool,
}

/// 将连续的 `ModelStreamEvent` 收敛为单步完整 `ModelResponse`。
#[derive(Debug, Default)]
pub struct ResponseAccumulator {
    response_id: Option<String>,
    model: Option<String>,
    usage: PartialUsage,
    stop_reason: Option<StopReason>,
    // 使用 BTreeMap 按 index 升序收纳，兼容稀疏/交错增量并防止异常大 index 引发 Vec OOM。
    blocks: BTreeMap<u32, BlockSlot>,
    message_stopped: bool,
}

impl ResponseAccumulator {
    /// 创建空的流式响应收敛器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入一条流式事件；若出现协议帧违规（如重复开启、类型不匹配或 `MessageStop` 后多余事件），
    /// 返回 `CoreError::Provider { recovery: ProviderRecoveryAction::Fatal, .. }`。
    pub fn push(&mut self, event: &ModelStreamEvent) -> Result<(), CoreError> {
        if self.message_stopped {
            return Err(non_retryable_provider_error(
                "收到 MessageStop 后仍出现多余流式事件",
            ));
        }

        match event {
            ModelStreamEvent::MessageStart {
                response_id,
                model,
                usage,
            } => {
                if let Some(id) = response_id {
                    self.response_id = Some(id.clone());
                }
                if let Some(m) = model {
                    self.model = Some(m.clone());
                }
                if let Some(u) = usage {
                    merge_partial_usage(&mut self.usage, *u);
                }
            }
            ModelStreamEvent::BlockStart { index, kind } => {
                if self.blocks.contains_key(index) {
                    return Err(non_retryable_provider_error(format!(
                        "重复开启流式内容块 index={index}"
                    )));
                }
                let builder = match kind {
                    StreamBlockKind::Text => BlockBuilder::Text {
                        text: String::new(),
                    },
                    StreamBlockKind::Thinking => BlockBuilder::Thinking {
                        text: String::new(),
                        opaque: None,
                    },
                    StreamBlockKind::RedactedThinking { opaque } => {
                        BlockBuilder::RedactedThinking {
                            opaque: opaque.clone(),
                        }
                    }
                    StreamBlockKind::ToolUse { id, name } => BlockBuilder::ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input_json: String::new(),
                    },
                };
                self.blocks.insert(
                    *index,
                    BlockSlot {
                        builder,
                        stopped: false,
                    },
                );
            }
            ModelStreamEvent::BlockDelta { index, delta } => {
                let Some(slot) = self.blocks.get_mut(index) else {
                    return Err(non_retryable_provider_error(format!(
                        "收到未开启内容块的增量 index={index}"
                    )));
                };
                if slot.stopped {
                    return Err(non_retryable_provider_error(format!(
                        "内容块 index={index} 已闭合后仍收到增量"
                    )));
                }
                match (&mut slot.builder, delta) {
                    (BlockBuilder::Text { text }, StreamBlockDelta::Text(chunk)) => {
                        text.push_str(chunk);
                    }
                    (BlockBuilder::Thinking { text, .. }, StreamBlockDelta::Thinking(chunk)) => {
                        text.push_str(chunk);
                    }
                    (
                        BlockBuilder::Thinking { opaque, .. },
                        StreamBlockDelta::ThinkingOpaque(op),
                    ) => {
                        *opaque = Some(op.clone());
                    }
                    (
                        BlockBuilder::ToolUse { input_json, .. },
                        StreamBlockDelta::ToolInputJson(chunk),
                    ) => {
                        input_json.push_str(chunk);
                    }
                    _ => {
                        return Err(non_retryable_provider_error(format!(
                            "内容块 index={index} 的增量类型与块类型不匹配"
                        )));
                    }
                }
            }
            ModelStreamEvent::BlockStop { index } => {
                let Some(slot) = self.blocks.get_mut(index) else {
                    return Err(non_retryable_provider_error(format!(
                        "尝试闭合未开启的内容块 index={index}"
                    )));
                };
                if slot.stopped {
                    return Err(non_retryable_provider_error(format!(
                        "重复闭合流式内容块 index={index}"
                    )));
                }
                slot.stopped = true;
            }
            ModelStreamEvent::MessageDelta { stop_reason, usage } => {
                if let Some(reason) = stop_reason {
                    self.stop_reason = Some(reason.clone());
                }
                if let Some(u) = usage {
                    merge_partial_usage(&mut self.usage, *u);
                }
            }
            ModelStreamEvent::MessageStop => {
                self.message_stopped = true;
            }
        }
        Ok(())
    }

    /// 在模型流结束时校验完整性并收敛为 `ModelResponse`。
    ///
    /// - 未收到 `MessageStop` 或仍有块未闭合：返回 `CoreError::Provider { recovery: ProviderRecoveryAction::TransientTransport, .. }`；
    /// - 工具入参为空串 `""` 时解析为空对象 `{}`；非空畸形 JSON 返回 `recovery: ProviderRecoveryAction::Fatal`。
    pub fn finish(self) -> Result<ModelResponse, CoreError> {
        // 先校验流终止与块闭合，确保半路断流产生的残缺 JSON 归类为可重试断流而非畸形 JSON。
        if !self.message_stopped {
            return Err(retryable_provider_error(
                "模型流在收到 MessageStop 前提前中断",
            ));
        }
        for (index, slot) in &self.blocks {
            if !slot.stopped {
                return Err(retryable_provider_error(format!(
                    "模型流结束时内容块 index={index} 尚未闭合"
                )));
            }
        }

        let mut content = Vec::with_capacity(self.blocks.len());
        let mut has_tool_use = false;
        for (index, slot) in self.blocks {
            match slot.builder {
                BlockBuilder::Text { text } => {
                    content.push(ContentBlock::Text { text });
                }
                BlockBuilder::Thinking { text, opaque } => {
                    content.push(ContentBlock::Thinking { text, opaque });
                }
                BlockBuilder::RedactedThinking { opaque } => {
                    content.push(ContentBlock::RedactedThinking { opaque });
                }
                BlockBuilder::ToolUse {
                    id,
                    name,
                    input_json,
                } => {
                    has_tool_use = true;
                    let input = if input_json.is_empty() {
                        Value::Object(Map::new())
                    } else {
                        serde_json::from_str::<Value>(&input_json).map_err(|err| {
                            non_retryable_provider_error(format!(
                                "工具 `{name}` (index={index}) 入参 JSON 畸形: {err}"
                            ))
                        })?
                    };
                    content.push(ContentBlock::ToolUse { id, name, input });
                }
            }
        }

        let stop_reason = self.stop_reason.unwrap_or(if has_tool_use {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        });

        let usage = TokenUsage {
            input_tokens: self.usage.input_tokens.unwrap_or(0),
            output_tokens: self.usage.output_tokens.unwrap_or(0),
            cache_read_tokens: self.usage.cache_read_tokens,
            cache_creation_tokens: self.usage.cache_creation_tokens,
            reasoning_tokens: self.usage.reasoning_tokens,
            total_tokens: self.usage.total_tokens,
        };

        Ok(ModelResponse {
            id: self.response_id,
            model: self.model,
            content,
            stop_reason,
            usage,
        })
    }
}

/// 按 ADR-0007 冻结规则执行字段级“最新非 `None` 覆盖”合并，不盲目相加也不以 `None` 冲刷旧值。
fn merge_partial_usage(acc: &mut PartialUsage, delta: PartialUsage) {
    if delta.input_tokens.is_some() {
        acc.input_tokens = delta.input_tokens;
    }
    if delta.output_tokens.is_some() {
        acc.output_tokens = delta.output_tokens;
    }
    if delta.cache_read_tokens.is_some() {
        acc.cache_read_tokens = delta.cache_read_tokens;
    }
    if delta.cache_creation_tokens.is_some() {
        acc.cache_creation_tokens = delta.cache_creation_tokens;
    }
    if delta.reasoning_tokens.is_some() {
        acc.reasoning_tokens = delta.reasoning_tokens;
    }
    if delta.total_tokens.is_some() {
        acc.total_tokens = delta.total_tokens;
    }
}

fn non_retryable_provider_error(message: impl Into<String>) -> CoreError {
    CoreError::Provider {
        code: None,
        message: message.into(),
        recovery: ProviderRecoveryAction::Fatal,
        retry_after_ms: None,
        status_code: None,
    }
}

fn retryable_provider_error(message: impl Into<String>) -> CoreError {
    CoreError::Provider {
        code: None,
        message: message.into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: None,
    }
}
