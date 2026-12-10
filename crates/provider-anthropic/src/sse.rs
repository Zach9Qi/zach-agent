//! Anthropic Messages SSE 字节流解析与事件状态机。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque, SecretString,
    StopReason, StreamBlockDelta, StreamBlockKind,
};
use provider_common::{
    SseEventDecoder, SseFrame, SseLineFramer, build_normalized_provider_error, invalid_utf8_error,
    parse_sse_json_frame, stream_disconnected_error, value_to_code_string,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    framer: SseLineFramer,
    pending_signatures: BTreeMap<u32, String>,
    fallback_tool_inputs: BTreeMap<u32, String>,
    ignored_blocks: BTreeSet<u32>,
    seen_message_stop: bool,
    errored: bool,
}

#[derive(Debug, Deserialize)]
struct MessageStartPayload {
    message: MessageStartBody,
}

#[derive(Debug, Deserialize)]
struct MessageStartBody {
    id: Option<String>,
    model: Option<String>,
    usage: Option<WireUsage>,
}

#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ContentBlockStartPayload {
    index: u32,
    content_block: WireStartBlock,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireStartBlock {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
        #[serde(default)]
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct ContentBlockDeltaPayload {
    index: u32,
    delta: WireDelta,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireDelta {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        thinking: String,
    },
    SignatureDelta {
        signature: String,
    },
    InputJsonDelta {
        partial_json: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct ContentBlockStopPayload {
    index: u32,
}

#[derive(Debug, Deserialize)]
struct MessageDeltaPayload {
    #[serde(default)]
    delta: MessageDeltaBody,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Default, Deserialize)]
struct MessageDeltaBody {
    stop_reason: Option<String>,
}

impl SseDecoder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn dispatch_frame(
        &mut self,
        frame: SseFrame,
        at_eof: bool,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let SseFrame {
            event: event_name,
            data,
        } = frame;

        let trimmed = data.trim();
        if trimmed.is_empty() || (trimmed == "[DONE]" && self.seen_message_stop) {
            return;
        }

        let value = match parse_sse_json_frame(
            trimmed,
            event_name.as_deref(),
            at_eof,
            "Anthropic",
            active_secret,
        ) {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(err) => {
                self.errored = true;
                out.push_back(Err(err));
                return;
            }
        };

        if event_name.as_deref() == Some("error")
            || value.get("error").is_some_and(|v| !v.is_null())
        {
            self.handle_error_event(&value, active_secret, out);
            return;
        }

        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or(event_name.as_deref())
            .unwrap_or("");

        match kind {
            "ping" => {}
            "message_start" => match serde_json::from_value::<MessageStartPayload>(value) {
                Ok(payload) => {
                    let usage = payload.message.usage.map(normalize_start_usage);
                    out.push_back(Ok(ModelStreamEvent::MessageStart {
                        response_id: payload.message.id,
                        model: payload.message.model,
                        usage,
                    }));
                }
                Err(err) => self.push_decode_error("message_start", err, out),
            },
            "content_block_start" => {
                match serde_json::from_value::<ContentBlockStartPayload>(value) {
                    Ok(payload) => self.handle_block_start(payload, out),
                    Err(err) => self.push_decode_error("content_block_start", err, out),
                }
            }
            "content_block_delta" => {
                match serde_json::from_value::<ContentBlockDeltaPayload>(value) {
                    Ok(payload) => self.handle_block_delta(payload, out),
                    Err(err) => self.push_decode_error("content_block_delta", err, out),
                }
            }
            "content_block_stop" => {
                match serde_json::from_value::<ContentBlockStopPayload>(value) {
                    Ok(payload) => {
                        if self.ignored_blocks.remove(&payload.index) {
                            return;
                        }
                        if let Some(sig) = self.pending_signatures.remove(&payload.index)
                            && !sig.is_empty()
                        {
                            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                                index: payload.index,
                                delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                                    protocol: ProtocolKind::AnthropicMessages,
                                    payload: sig,
                                    item_id: None,
                                }),
                            }));
                        }
                        if let Some(fallback_json) =
                            self.fallback_tool_inputs.remove(&payload.index)
                        {
                            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                                index: payload.index,
                                delta: StreamBlockDelta::ToolInputJson(fallback_json),
                            }));
                        }
                        out.push_back(Ok(ModelStreamEvent::BlockStop {
                            index: payload.index,
                        }));
                    }
                    Err(err) => self.push_decode_error("content_block_stop", err, out),
                }
            }
            "message_delta" => match serde_json::from_value::<MessageDeltaPayload>(value) {
                Ok(payload) => {
                    let stop_reason = payload.delta.stop_reason.as_deref().map(map_stop_reason);
                    // 仅填实际出现的 output_tokens，未重发的输入与缓存字段保持 None，
                    // 防止冲刷 message_start 产出的归一化总输入与缓存计数。
                    let usage = payload
                        .usage
                        .and_then(|u| u.output_tokens)
                        .map(|output_tokens| PartialUsage {
                            output_tokens: Some(output_tokens),
                            ..PartialUsage::default()
                        });
                    out.push_back(Ok(ModelStreamEvent::MessageDelta { stop_reason, usage }));
                }
                Err(err) => self.push_decode_error("message_delta", err, out),
            },
            "message_stop" => {
                self.seen_message_stop = true;
                out.push_back(Ok(ModelStreamEvent::MessageStop));
            }
            "error" => {
                self.handle_error_event(&value, active_secret, out);
            }
            _ => {}
        }
    }

    fn handle_error_event(
        &mut self,
        value: &Value,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        let has_nested_error = value.get("error").is_some_and(|v| !v.is_null());
        let err_target = value.get("error").filter(|v| !v.is_null()).unwrap_or(value);
        let (code, kind, raw_msg) = match err_target {
            Value::Object(map) => {
                let code = map.get("code").and_then(value_to_code_string);
                let kind = map
                    .get("type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && (has_nested_error || *s != "error"))
                    .map(str::to_owned);
                let msg = map
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("上游 SSE 返回错误事件")
                    .to_owned();
                (code, kind, msg)
            }
            Value::String(s) if !s.trim().is_empty() => (None, None, s.clone()),
            _ => (None, None, "上游 SSE 返回错误事件".into()),
        };
        let retryable =
            is_retryable_error_type(kind.as_deref()) || is_retryable_error_type(code.as_deref());
        out.push_back(Err(build_normalized_provider_error(
            None,
            code,
            kind,
            Some("stream_error"),
            &raw_msg,
            retryable,
            active_secret,
        )));
    }

    fn handle_block_start(
        &mut self,
        payload: ContentBlockStartPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let index = payload.index;
        match payload.content_block {
            WireStartBlock::Text { text } => {
                out.push_back(Ok(ModelStreamEvent::BlockStart {
                    index,
                    kind: StreamBlockKind::Text,
                }));
                if !text.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index,
                        delta: StreamBlockDelta::Text(text),
                    }));
                }
            }
            WireStartBlock::Thinking {
                thinking,
                signature,
            } => {
                out.push_back(Ok(ModelStreamEvent::BlockStart {
                    index,
                    kind: StreamBlockKind::Thinking,
                }));
                if !thinking.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index,
                        delta: StreamBlockDelta::Thinking(thinking),
                    }));
                }
                if let Some(sig) = signature
                    && !sig.is_empty()
                {
                    self.pending_signatures
                        .entry(index)
                        .or_default()
                        .push_str(&sig);
                }
            }
            WireStartBlock::RedactedThinking { data } => {
                out.push_back(Ok(ModelStreamEvent::BlockStart {
                    index,
                    kind: StreamBlockKind::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: data,
                            item_id: None,
                        },
                    },
                }));
            }
            WireStartBlock::ToolUse { id, name, input } => {
                out.push_back(Ok(ModelStreamEvent::BlockStart {
                    index,
                    kind: StreamBlockKind::ToolUse { id, name },
                }));
                if input.as_object().is_some_and(|obj| !obj.is_empty())
                    && let Ok(serialized) = serde_json::to_string(&input)
                {
                    self.fallback_tool_inputs.insert(index, serialized);
                }
            }
            WireStartBlock::Other => {
                // 屏蔽同 index 的后续增量与闭合事件，防止下游 ResponseAccumulator 因未开启块报错。
                self.ignored_blocks.insert(index);
            }
        }
    }

    fn handle_block_delta(
        &mut self,
        payload: ContentBlockDeltaPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let index = payload.index;
        if self.ignored_blocks.contains(&index) {
            return;
        }
        match payload.delta {
            WireDelta::TextDelta { text } => {
                if !text.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index,
                        delta: StreamBlockDelta::Text(text),
                    }));
                }
            }
            WireDelta::ThinkingDelta { thinking } => {
                if !thinking.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index,
                        delta: StreamBlockDelta::Thinking(thinking),
                    }));
                }
            }
            WireDelta::SignatureDelta { signature } => {
                // Anthropic 可能把签名拆成多条 signature_delta，先缓冲到块闭合前一次性合成 ThinkingOpaque。
                self.pending_signatures
                    .entry(index)
                    .or_default()
                    .push_str(&signature);
            }
            WireDelta::InputJsonDelta { partial_json } => {
                self.fallback_tool_inputs.remove(&index);
                if !partial_json.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index,
                        delta: StreamBlockDelta::ToolInputJson(partial_json),
                    }));
                }
            }
            WireDelta::Other => {}
        }
    }

    fn push_decode_error(
        &mut self,
        event: &str,
        err: serde_json::Error,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        out.push_back(Err(CoreError::Provider {
            code: Some("invalid_sse_event".into()),
            message: format!("解析 Anthropic SSE 事件 `{event}` 失败: {err}"),
            retryable: false,
            status_code: None,
        }));
    }
}

impl SseEventDecoder for SseDecoder {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.errored || self.seen_message_stop || chunk.is_empty() {
            return;
        }
        self.framer.push_chunk(chunk);
        while !self.errored && !self.seen_message_stop {
            match self.framer.next_frame() {
                Ok(Some(frame)) => self.dispatch_frame(frame, false, active_secret, out),
                Ok(None) => break,
                Err(_) => {
                    self.errored = true;
                    out.push_back(Err(invalid_utf8_error("Anthropic")));
                    break;
                }
            }
        }
    }

    fn finish_eof(
        &mut self,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.errored || self.seen_message_stop {
            return;
        }
        if let Some(frame) = self.framer.finish_eof() {
            self.dispatch_frame(frame, true, active_secret, out);
        }
        if !self.errored && !self.seen_message_stop {
            self.errored = true;
            out.push_back(Err(stream_disconnected_error(
                "Anthropic SSE 流在收到 message_stop 前中断",
            )));
        }
    }
}

fn normalize_start_usage(usage: WireUsage) -> PartialUsage {
    let has_any_input = usage.input_tokens.is_some()
        || usage.cache_read_input_tokens.is_some()
        || usage.cache_creation_input_tokens.is_some();
    let input_tokens = has_any_input.then(|| {
        usage
            .input_tokens
            .unwrap_or(0)
            .saturating_add(usage.cache_read_input_tokens.unwrap_or(0))
            .saturating_add(usage.cache_creation_input_tokens.unwrap_or(0))
    });
    PartialUsage {
        input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_input_tokens,
        cache_creation_tokens: usage.cache_creation_input_tokens,
        reasoning_tokens: None,
        total_tokens: None,
    }
}

fn map_stop_reason(wire: &str) -> StopReason {
    match wire {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::ContentFilter,
        "pause_turn" => StopReason::PauseTurn,
        "model_context_window_exceeded" | "context_window_exceeded" | "context_length_exceeded" => {
            StopReason::ContextWindowExceeded
        }
        other => StopReason::Other(other.to_owned()),
    }
}

fn is_retryable_error_type(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("overloaded_error" | "rate_limit_error" | "api_error" | "timeout_error")
    )
}

#[cfg(test)]
#[path = "tests/sse.rs"]
mod tests;
