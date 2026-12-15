//! OpenAI Chat Completions SSE 字节流解析与事件状态机。

use std::collections::{BTreeMap, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProviderRecoveryAction, SecretString, StopReason,
    StreamBlockDelta, StreamBlockKind,
};
use provider_common::{
    SseEventDecoder, SseFrame, SseLineFramer, deserialize_null_default, invalid_utf8_error,
    is_context_window_exceeded_error, is_openai_error_context_overflow, parse_sse_error,
    parse_sse_json_frame, stream_disconnected_error,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default)]
struct ToolBlockState {
    ir_index: Option<u32>,
    id: String,
    name: String,
    pending_args: String,
}

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    framer: SseLineFramer,
    started_message: bool,
    next_block_index: u32,
    thinking_block: Option<u32>,
    text_block: Option<u32>,
    tool_blocks: BTreeMap<u32, ToolBlockState>,
    open_blocks: Vec<u32>,
    pending_choice_error: Option<Value>,
    seen_done: bool,
    errored: bool,
}

#[derive(Debug, Deserialize)]
struct ChunkPayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    choices: Vec<WireChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct WireChoice {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    index: u32,
    #[serde(default)]
    delta: Option<WireDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    stop_reason: Option<Value>,
    #[serde(default)]
    finish_details: Option<WireFinishDetails>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
struct WireFinishDetails {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct WireToolCallDelta {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    index: u32,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<WireFunctionDelta>,
}

#[derive(Debug, Default, Deserialize)]
struct WireFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<WirePromptTokensDetails>,
    /// 兼容 DeepSeek 等网关直接在顶层上报的缓存命中计数。
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens_details: Option<WireCompletionTokensDetails>,
}

#[derive(Debug, Default, Deserialize)]
struct WirePromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct WireCompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl SseDecoder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn alloc_block_index(&mut self) -> u32 {
        let idx = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        idx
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

        if self.seen_done {
            return;
        }

        let trimmed = data.trim();
        if trimmed.is_empty() {
            return;
        }

        if trimmed == "[DONE]" {
            self.finish_done(out);
            return;
        }

        let value = match parse_sse_json_frame(
            trimmed,
            event_name.as_deref(),
            at_eof,
            "OpenAI Chat Completions",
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

        if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
            self.push_embedded_error(err_val, active_secret, out);
            return;
        }
        if event_name.as_deref() == Some("error") {
            self.push_embedded_error(&value, active_secret, out);
            return;
        }
        if let Some((choice_err, length_overflow)) = extract_primary_choice_error(&value) {
            if at_eof || !length_overflow {
                self.push_embedded_error(choice_err, active_secret, out);
                return;
            }
            self.pending_choice_error = Some(choice_err.clone());
        }
        if at_eof {
            // EOF 尾部未遇 [DONE] 的普通 chunk 不再补发事件，统一落入 stream_disconnected。
            return;
        }

        let payload: ChunkPayload = match serde_json::from_value(value) {
            Ok(p) => p,
            Err(err) => {
                self.errored = true;
                out.push_back(Err(CoreError::Provider {
                    code: Some("invalid_sse_event".into()),
                    message: format!("解析 OpenAI Chat Completions SSE 分片结构失败: {err}"),
                    recovery: ProviderRecoveryAction::Fatal,
                    retry_after_ms: None,
                    status_code: None,
                }));
                return;
            }
        };

        if !self.started_message {
            self.started_message = true;
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id: payload.id,
                model: payload.model,
                usage: None,
            }));
        }

        let mut stop_reason = None;
        if let Some(choice) = payload.choices.into_iter().find(|c| c.index == 0) {
            stop_reason = map_choice_stop_reason(&choice);
            if let Some(delta) = choice.delta {
                self.handle_delta(delta, out);
            }
        }

        let usage = payload.usage.and_then(normalize_usage);
        if stop_reason.is_some() || usage.is_some() {
            out.push_back(Ok(ModelStreamEvent::MessageDelta { stop_reason, usage }));
        }
    }

    fn handle_delta(
        &mut self,
        delta: WireDelta,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        // 兼容网关流式推理块：映射为 StreamBlockKind::Thinking，绝不发 ThinkingOpaque。
        if let Some(reasoning) = delta.reasoning_content
            && !reasoning.is_empty()
        {
            let index = match self.thinking_block {
                Some(idx) => idx,
                None => {
                    let idx = self.alloc_block_index();
                    self.thinking_block = Some(idx);
                    self.open_blocks.push(idx);
                    out.push_back(Ok(ModelStreamEvent::BlockStart {
                        index: idx,
                        kind: StreamBlockKind::Thinking,
                    }));
                    idx
                }
            };
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::Thinking(reasoning),
            }));
        }

        if let Some(content) = delta.content
            && !content.is_empty()
        {
            let index = match self.text_block {
                Some(idx) => idx,
                None => {
                    let idx = self.alloc_block_index();
                    self.text_block = Some(idx);
                    self.open_blocks.push(idx);
                    out.push_back(Ok(ModelStreamEvent::BlockStart {
                        index: idx,
                        kind: StreamBlockKind::Text,
                    }));
                    idx
                }
            };
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::Text(content),
            }));
        }

        if let Some(tool_calls) = delta.tool_calls {
            for tc in tool_calls {
                self.handle_tool_call_delta(tc, out);
            }
        }
    }

    fn handle_tool_call_delta(
        &mut self,
        tc: WireToolCallDelta,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let WireToolCallDelta {
            index: upstream_index,
            id,
            function,
        } = tc;
        let (fn_name, fn_args) = match function {
            Some(f) => (f.name, f.arguments),
            None => (None, None),
        };

        // 若某些非标准网关复用相同 upstream_index 开启新工具调用（携带了不同 id），重置该槽位分配新 IR index。
        let reused_for_new_tool = self.tool_blocks.get(&upstream_index).is_some_and(|st| {
            st.ir_index.is_some()
                && id
                    .as_deref()
                    .is_some_and(|new_id| !new_id.is_empty() && new_id != st.id)
        });
        if reused_for_new_tool {
            self.tool_blocks.remove(&upstream_index);
        }

        let needs_start = match self.tool_blocks.get(&upstream_index) {
            Some(st) => st.ir_index.is_none(),
            None => true,
        };

        if needs_start {
            let state = self.tool_blocks.entry(upstream_index).or_default();
            if let Some(new_id) = id
                && !new_id.is_empty()
                && state.id.is_empty()
            {
                state.id = new_id;
            }
            if let Some(new_name) = fn_name
                && !new_name.is_empty()
                && state.name.is_empty()
            {
                state.name = new_name;
            }
            if let Some(args) = fn_args
                && !args.is_empty()
            {
                state.pending_args.push_str(&args);
            }

            if !state.id.is_empty() && !state.name.is_empty() {
                let block_id = state.id.clone();
                let block_name = state.name.clone();
                let buffered_args = std::mem::take(&mut state.pending_args);

                let ir_index = self.alloc_block_index();
                if let Some(st) = self.tool_blocks.get_mut(&upstream_index) {
                    st.ir_index = Some(ir_index);
                }
                self.open_blocks.push(ir_index);

                out.push_back(Ok(ModelStreamEvent::BlockStart {
                    index: ir_index,
                    kind: StreamBlockKind::ToolUse {
                        id: block_id,
                        name: block_name,
                    },
                }));
                if !buffered_args.is_empty() {
                    out.push_back(Ok(ModelStreamEvent::BlockDelta {
                        index: ir_index,
                        delta: StreamBlockDelta::ToolInputJson(buffered_args),
                    }));
                }
            }
        } else if let Some(ir_index) = self
            .tool_blocks
            .get(&upstream_index)
            .and_then(|st| st.ir_index)
            && let Some(args) = fn_args
            && !args.is_empty()
        {
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: ir_index,
                delta: StreamBlockDelta::ToolInputJson(args),
            }));
        }
    }

    fn finish_done(&mut self, out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>) {
        if let Some((&upstream_index, _)) = self
            .tool_blocks
            .iter()
            .find(|(_, st)| st.ir_index.is_none())
        {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("invalid_sse_event".into()),
                message: format!(
                    "OpenAI Chat Completions 工具调用分片 index={upstream_index} 缺少 id 或 function.name"
                ),
                recovery: ProviderRecoveryAction::Fatal,
                retry_after_ms: None,
                status_code: None,
            }));
            return;
        }

        if !self.started_message {
            self.started_message = true;
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id: None,
                model: None,
                usage: None,
            }));
        }

        for index in self.open_blocks.drain(..) {
            out.push_back(Ok(ModelStreamEvent::BlockStop { index }));
        }
        self.pending_choice_error = None;
        self.seen_done = true;
        out.push_back(Ok(ModelStreamEvent::MessageStop));
    }

    fn push_embedded_error(
        &mut self,
        err_val: &Value,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        out.push_back(Err(parse_sse_error(
            err_val,
            None,
            "上游 SSE 返回错误事件",
            false,
            active_secret,
        )));
    }
}

impl SseEventDecoder for SseDecoder {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.errored || self.seen_done || chunk.is_empty() {
            return;
        }
        self.framer.push_chunk(chunk);
        while !self.errored && !self.seen_done {
            match self.framer.next_frame() {
                Ok(Some(frame)) => self.dispatch_frame(frame, false, active_secret, out),
                Ok(None) => break,
                Err(_) => {
                    self.errored = true;
                    out.push_back(Err(invalid_utf8_error("OpenAI Chat Completions")));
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
        if self.errored || self.seen_done {
            return;
        }
        if let Some(frame) = self.framer.finish_eof() {
            self.dispatch_frame(frame, true, active_secret, out);
        }
        if !self.errored && !self.seen_done {
            if let Some(err_val) = self.pending_choice_error.take() {
                self.push_embedded_error(&err_val, active_secret, out);
            } else {
                self.errored = true;
                out.push_back(Err(stream_disconnected_error(
                    "OpenAI Chat Completions SSE 流在收到 [DONE] 前中断",
                )));
            }
        }
    }
}

fn normalize_usage(usage: WireUsage) -> Option<PartialUsage> {
    let cache_read_tokens = usage
        .prompt_tokens_details
        .and_then(|d| d.cached_tokens)
        .or(usage.prompt_cache_hit_tokens);
    let reasoning_tokens = usage
        .completion_tokens_details
        .and_then(|d| d.reasoning_tokens);
    let partial = PartialUsage {
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        cache_read_tokens,
        cache_creation_tokens: None,
        reasoning_tokens,
        total_tokens: usage.total_tokens,
    };
    let has_any = partial.input_tokens.is_some()
        || partial.output_tokens.is_some()
        || partial.cache_read_tokens.is_some()
        || partial.reasoning_tokens.is_some()
        || partial.total_tokens.is_some();
    has_any.then_some(partial)
}

fn extract_primary_choice_error(value: &Value) -> Option<(&Value, bool)> {
    let choices = value.get("choices").and_then(Value::as_array)?;
    let primary = choices.iter().find(|c| {
        c.get("index")
            .is_none_or(|idx| idx.is_null() || idx.as_u64() == Some(0))
    })?;
    let err_val = primary.get("error").filter(|v| !v.is_null())?;
    let is_length_overflow = primary.get("finish_reason").and_then(Value::as_str) == Some("length")
        && is_openai_error_context_overflow(err_val);
    Some((err_val, is_length_overflow))
}

fn is_choice_length_overflow(choice: &WireChoice) -> bool {
    let stop_reason_overflow = choice
        .stop_reason
        .as_ref()
        .and_then(Value::as_str)
        .is_some_and(|s| is_context_window_exceeded_error(None, Some(s), None, s));
    let details_overflow = choice.finish_details.as_ref().is_some_and(|fd| {
        fd.kind
            .as_deref()
            .is_some_and(|k| is_context_window_exceeded_error(None, Some(k), None, k))
            || fd
                .reason
                .as_deref()
                .is_some_and(|r| is_context_window_exceeded_error(None, Some(r), None, r))
    });
    let error_overflow = choice
        .error
        .as_ref()
        .filter(|v| !v.is_null())
        .is_some_and(is_openai_error_context_overflow);
    stop_reason_overflow || details_overflow || error_overflow
}

fn map_choice_stop_reason(choice: &WireChoice) -> Option<StopReason> {
    let reason = choice.finish_reason.as_deref().filter(|s| !s.is_empty())?;
    if reason == "length" && is_choice_length_overflow(choice) {
        return Some(StopReason::ContextWindowExceeded);
    }
    Some(map_finish_reason(reason))
}

fn map_finish_reason(wire: &str) -> StopReason {
    match wire {
        "stop" => StopReason::EndTurn,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        "content_filter" => StopReason::ContentFilter,
        other => {
            if is_context_window_exceeded_error(None, Some(other), None, other) {
                StopReason::ContextWindowExceeded
            } else {
                StopReason::Other(other.to_owned())
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/sse.rs"]
mod tests;
