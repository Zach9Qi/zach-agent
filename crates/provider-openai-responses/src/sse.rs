//! OpenAI Responses SSE 字节流解析与事件状态机。
//!
//! Responses 以“输出项（`output_index`）+ 内容分片（`content_index`）”两级寻址，
//! 这里为每个文本分片、函数调用与推理项分配唯一递增的 IR 块 `index`。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque, StopReason,
    StreamBlockDelta, StreamBlockKind,
};
use serde_json::Value;

use crate::redact_tokens;

type EventQueue = VecDeque<Result<ModelStreamEvent, CoreError>>;

/// 推理摘要多段（`summary_index`）合并为单个 IR `Thinking` 文本时的分隔符。
const SUMMARY_SEPARATOR: &str = "\n\n";

#[derive(Debug)]
enum ItemState {
    /// 推理项延迟开块：首条摘要增量开 `Thinking`，仅有加密载荷到 done 时开 `RedactedThinking`。
    Reasoning {
        item_id: Option<String>,
        index: Option<u32>,
        last_summary_index: Option<u64>,
    },
    FunctionCall {
        index: u32,
        args_streamed: bool,
    },
    Message,
    Ignored,
}

#[derive(Debug)]
struct TextPart {
    index: u32,
    streamed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    raw_buf: Vec<u8>,
    read_pos: usize,
    event_type: Option<String>,
    data_buf: String,
    has_data: bool,
    next_index: u32,
    started: bool,
    items: BTreeMap<u64, ItemState>,
    text_parts: BTreeMap<(u64, u64), TextPart>,
    /// 已开过文本分片的 `output_index`；不依赖 `output_item.added`，网关省略 added 时也能避免 done 重复回填。
    text_outputs: BTreeSet<u64>,
    open_blocks: BTreeSet<u32>,
    saw_function_call: bool,
    finished: bool,
    errored: bool,
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn non_empty_owned(value: &Value, key: &str) -> Option<String> {
    str_field(value, key)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

impl SseDecoder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 推入任意边界切分的原始字节块，按 `\n` 切行确保多字节 UTF-8 与 `\r\n` 无损解码。
    pub(crate) fn push_bytes(&mut self, chunk: &[u8], out: &mut EventQueue) {
        if self.is_done() || chunk.is_empty() {
            return;
        }
        self.raw_buf.extend_from_slice(chunk);

        while !self.is_done() {
            let unread = &self.raw_buf[self.read_pos..];
            let Some(rel_nl) = unread.iter().position(|&b| b == b'\n') else {
                break;
            };
            let line_end = self.read_pos + rel_nl;
            let mut slice = &self.raw_buf[self.read_pos..line_end];
            if slice.last() == Some(&b'\r') {
                slice = &slice[..slice.len() - 1];
            }
            let line_bytes = slice.to_vec();
            self.read_pos = line_end + 1;
            self.process_line_bytes(&line_bytes, out);
        }

        if self.read_pos == self.raw_buf.len() {
            self.raw_buf.clear();
            self.read_pos = 0;
        } else if self.read_pos >= 4096 {
            self.raw_buf.drain(..self.read_pos);
            self.read_pos = 0;
        }
    }

    /// 底层字节流到达 EOF 时冲洗尾部缓冲，并校验是否收到终止事件。
    pub(crate) fn finish_eof(&mut self, out: &mut EventQueue) {
        if self.is_done() {
            return;
        }
        if self.read_pos < self.raw_buf.len() {
            let mut tail = &self.raw_buf[self.read_pos..];
            if tail.last() == Some(&b'\r') {
                tail = &tail[..tail.len() - 1];
            }
            let line_bytes = tail.to_vec();
            self.raw_buf.clear();
            self.read_pos = 0;
            self.process_line_bytes(&line_bytes, out);
        }
        if !self.is_done() && self.has_data {
            self.dispatch_frame(out);
        }
        if !self.is_done() {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("stream_disconnected".into()),
                message: "Responses SSE 流在收到终止事件前中断".into(),
                retryable: true,
                status_code: None,
            }));
        }
    }

    fn is_done(&self) -> bool {
        self.finished || self.errored
    }

    fn process_line_bytes(&mut self, line_bytes: &[u8], out: &mut EventQueue) {
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("invalid_utf8".into()),
                message: "Responses SSE 帧包含非法 UTF-8 字节".into(),
                retryable: false,
                status_code: None,
            }));
            return;
        };

        if line.is_empty() {
            if self.has_data {
                self.dispatch_frame(out);
            } else {
                self.event_type = None;
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }

        let (field, raw_value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event_type = Some(raw_value.to_owned()),
            "data" => {
                if self.has_data {
                    self.data_buf.push('\n');
                }
                self.data_buf.push_str(raw_value);
                self.has_data = true;
            }
            _ => {}
        }
    }

    fn dispatch_frame(&mut self, out: &mut EventQueue) {
        let event_name = self.event_type.take();
        let data = std::mem::take(&mut self.data_buf);
        self.has_data = false;

        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                self.errored = true;
                out.push_back(Err(CoreError::Provider {
                    code: Some("invalid_sse_json".into()),
                    message: format!("解析 Responses SSE JSON 负载失败: {err}"),
                    retryable: false,
                    status_code: None,
                }));
                return;
            }
        };

        let kind = str_field(&value, "type")
            .or(event_name.as_deref())
            .unwrap_or("")
            .to_owned();
        match kind.as_str() {
            "response.created" => self.handle_created(&value, out),
            "response.output_item.added" => self.handle_item_added(&value, out),
            "response.output_item.done" => self.handle_item_done(&value, out),
            "response.content_part.added" => self.handle_part_added(&value, out),
            "response.content_part.done" => self.handle_part_done(&value, out),
            "response.output_text.delta" | "response.refusal.delta" => {
                self.handle_text_delta(&value, out);
            }
            "response.output_text.done" | "response.refusal.done" => {
                self.handle_text_done(&value, out);
            }
            "response.function_call_arguments.delta" => self.handle_args_delta(&value, out),
            "response.function_call_arguments.done" => self.handle_args_done(&value, out),
            "response.reasoning_summary_text.delta" => self.handle_summary_delta(&value, out),
            "response.completed" => {
                let stop = if self.saw_function_call || output_has_function_call(&value) {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                };
                self.finish_response(&value, stop, out);
            }
            "response.incomplete" => {
                let reason = value
                    .get("response")
                    .and_then(|r| r.get("incomplete_details"))
                    .and_then(|d| str_field(d, "reason"))
                    .unwrap_or("unknown");
                let stop = match reason {
                    "max_output_tokens" => StopReason::MaxTokens,
                    "content_filter" => StopReason::ContentFilter,
                    other => StopReason::Other(other.to_owned()),
                };
                self.finish_response(&value, stop, out);
            }
            "response.failed" => {
                let error = value.get("response").and_then(|r| r.get("error"));
                self.push_upstream_error(error, "上游 Responses 响应失败", out);
            }
            "error" => {
                // 官方把 code/message 放在顶层，部分网关包在 `error` 对象里。
                let error = value
                    .get("error")
                    .filter(|e| e.is_object())
                    .unwrap_or(&value);
                self.push_upstream_error(Some(error), "上游 SSE 返回错误事件", out);
            }
            _ => {}
        }
    }

    fn open_block(&mut self, kind: StreamBlockKind, out: &mut EventQueue) -> u32 {
        let index = self.next_index;
        self.next_index += 1;
        self.open_blocks.insert(index);
        out.push_back(Ok(ModelStreamEvent::BlockStart { index, kind }));
        index
    }

    fn close_block(&mut self, index: u32, out: &mut EventQueue) {
        if self.open_blocks.remove(&index) {
            out.push_back(Ok(ModelStreamEvent::BlockStop { index }));
        }
    }

    fn push_delta(index: u32, delta: StreamBlockDelta, out: &mut EventQueue) {
        out.push_back(Ok(ModelStreamEvent::BlockDelta { index, delta }));
    }

    fn emit_message_start(&mut self, response: Option<&Value>, out: &mut EventQueue) {
        if self.started {
            return;
        }
        self.started = true;
        out.push_back(Ok(ModelStreamEvent::MessageStart {
            response_id: response.and_then(|r| non_empty_owned(r, "id")),
            model: response.and_then(|r| non_empty_owned(r, "model")),
            usage: None,
        }));
    }

    fn handle_created(&mut self, value: &Value, out: &mut EventQueue) {
        self.emit_message_start(value.get("response"), out);
    }

    fn handle_item_added(&mut self, value: &Value, out: &mut EventQueue) {
        let (Some(output_index), Some(item)) =
            (u64_field(value, "output_index"), value.get("item"))
        else {
            return;
        };
        let state = match str_field(item, "type") {
            Some("reasoning") => ItemState::Reasoning {
                item_id: non_empty_owned(item, "id"),
                index: None,
                last_summary_index: None,
            },
            Some("function_call") => self.open_function_call(item, out),
            Some("message") => ItemState::Message,
            _ => ItemState::Ignored,
        };
        self.items.insert(output_index, state);
    }

    fn open_function_call(&mut self, item: &Value, out: &mut EventQueue) -> ItemState {
        self.saw_function_call = true;
        let call_id = str_field(item, "call_id").unwrap_or_default().to_owned();
        let name = str_field(item, "name").unwrap_or_default().to_owned();
        let index = self.open_block(StreamBlockKind::ToolUse { id: call_id, name }, out);
        let prefilled = non_empty_owned(item, "arguments");
        let args_streamed = prefilled.is_some();
        if let Some(args) = prefilled {
            Self::push_delta(index, StreamBlockDelta::ToolInputJson(args), out);
        }
        ItemState::FunctionCall {
            index,
            args_streamed,
        }
    }

    fn handle_item_done(&mut self, value: &Value, out: &mut EventQueue) {
        let (Some(output_index), Some(item)) =
            (u64_field(value, "output_index"), value.get("item"))
        else {
            return;
        };
        let state = self.items.remove(&output_index);
        match str_field(item, "type") {
            Some("reasoning") => self.finish_reasoning(item, state, out),
            Some("function_call") => {
                let (index, args_streamed) = match state {
                    Some(ItemState::FunctionCall {
                        index,
                        args_streamed,
                    }) => (index, args_streamed),
                    _ => match self.open_function_call(item, out) {
                        ItemState::FunctionCall {
                            index,
                            args_streamed,
                        } => (index, args_streamed),
                        _ => return,
                    },
                };
                if !args_streamed && let Some(args) = non_empty_owned(item, "arguments") {
                    Self::push_delta(index, StreamBlockDelta::ToolInputJson(args), out);
                }
                self.close_block(index, out);
            }
            Some("message") => {
                let had_parts = self.text_outputs.remove(&output_index);
                let open: Vec<(u64, u64)> = self
                    .text_parts
                    .keys()
                    .filter(|(oi, _)| *oi == output_index)
                    .copied()
                    .collect();
                for key in open {
                    self.finish_text_part(key, None, out);
                }
                if !had_parts {
                    // 网关未下发分片事件时，从完整 item 内容回填文本块。
                    let parts = item.get("content").and_then(Value::as_array);
                    for part in parts.into_iter().flatten() {
                        if let Some(text) = part_text(part) {
                            let index = self.open_block(StreamBlockKind::Text, out);
                            Self::push_delta(index, StreamBlockDelta::Text(text), out);
                            self.close_block(index, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn finish_reasoning(&mut self, item: &Value, state: Option<ItemState>, out: &mut EventQueue) {
        let (state_id, opened) = match state {
            Some(ItemState::Reasoning { item_id, index, .. }) => (item_id, index),
            _ => (None, None),
        };
        let encrypted = non_empty_owned(item, "encrypted_content");
        let item_id = non_empty_owned(item, "id").or(state_id);
        let opaque = (encrypted.is_some() || item_id.is_some()).then(|| ReasoningOpaque {
            protocol: ProtocolKind::OpenAiResponses,
            payload: encrypted.clone().unwrap_or_default(),
            item_id: item_id.clone(),
        });

        if let Some(index) = opened {
            if let Some(op) = opaque {
                Self::push_delta(index, StreamBlockDelta::ThinkingOpaque(op), out);
            }
            self.close_block(index, out);
            return;
        }

        let summary_text = item
            .get("summary")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| str_field(p, "text"))
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(SUMMARY_SEPARATOR)
            })
            .unwrap_or_default();
        if !summary_text.is_empty() {
            let index = self.open_block(StreamBlockKind::Thinking, out);
            Self::push_delta(index, StreamBlockDelta::Thinking(summary_text), out);
            if let Some(op) = opaque {
                Self::push_delta(index, StreamBlockDelta::ThinkingOpaque(op), out);
            }
            self.close_block(index, out);
        } else if let Some(op) = opaque {
            let index = self.open_block(StreamBlockKind::RedactedThinking { opaque: op }, out);
            self.close_block(index, out);
        }
    }

    fn text_part_key(value: &Value) -> Option<(u64, u64)> {
        Some((
            u64_field(value, "output_index")?,
            u64_field(value, "content_index").unwrap_or(0),
        ))
    }

    fn ensure_text_part(&mut self, key: (u64, u64), out: &mut EventQueue) -> u32 {
        if let Some(part) = self.text_parts.get(&key) {
            return part.index;
        }
        self.text_outputs.insert(key.0);
        let index = self.open_block(StreamBlockKind::Text, out);
        self.text_parts.insert(
            key,
            TextPart {
                index,
                streamed: false,
            },
        );
        index
    }

    fn emit_text(&mut self, key: (u64, u64), text: &str, out: &mut EventQueue) {
        let index = self.ensure_text_part(key, out);
        if let Some(part) = self.text_parts.get_mut(&key) {
            part.streamed = true;
        }
        if !text.is_empty() {
            Self::push_delta(index, StreamBlockDelta::Text(text.to_owned()), out);
        }
    }

    /// 闭合文本分片；若全程没有增量而 done 负载带完整文本，先补发一次。
    fn finish_text_part(&mut self, key: (u64, u64), full_text: Option<&str>, out: &mut EventQueue) {
        let Some(part) = self.text_parts.remove(&key) else {
            return;
        };
        if !part.streamed
            && let Some(text) = full_text.filter(|t| !t.is_empty())
        {
            Self::push_delta(part.index, StreamBlockDelta::Text(text.to_owned()), out);
        }
        self.close_block(part.index, out);
    }

    fn handle_part_added(&mut self, value: &Value, out: &mut EventQueue) {
        let Some(key) = Self::text_part_key(value) else {
            return;
        };
        let Some(part) = value.get("part") else {
            return;
        };
        if !matches!(str_field(part, "type"), Some("output_text" | "refusal")) {
            return;
        }
        self.ensure_text_part(key, out);
        if let Some(text) = part_text(part) {
            self.emit_text(key, &text, out);
        }
    }

    fn handle_part_done(&mut self, value: &Value, out: &mut EventQueue) {
        let Some(key) = Self::text_part_key(value) else {
            return;
        };
        let full = value.get("part").and_then(part_text);
        self.finish_text_part(key, full.as_deref(), out);
    }

    fn handle_text_delta(&mut self, value: &Value, out: &mut EventQueue) {
        let Some(key) = Self::text_part_key(value) else {
            return;
        };
        let delta = str_field(value, "delta").unwrap_or_default().to_owned();
        self.emit_text(key, &delta, out);
    }

    fn handle_text_done(&mut self, value: &Value, out: &mut EventQueue) {
        let Some(key) = Self::text_part_key(value) else {
            return;
        };
        let already = self.text_parts.get(&key).is_some_and(|p| p.streamed);
        if !already {
            let text = str_field(value, "text")
                .or_else(|| str_field(value, "refusal"))
                .unwrap_or_default()
                .to_owned();
            self.emit_text(key, &text, out);
        }
    }

    fn function_call_slot(&mut self, value: &Value) -> Option<(u32, &mut bool)> {
        let output_index = u64_field(value, "output_index")?;
        match self.items.get_mut(&output_index) {
            Some(ItemState::FunctionCall {
                index,
                args_streamed,
            }) => Some((*index, args_streamed)),
            _ => None,
        }
    }

    fn handle_args_delta(&mut self, value: &Value, out: &mut EventQueue) {
        let delta = str_field(value, "delta").unwrap_or_default().to_owned();
        let Some((index, args_streamed)) = self.function_call_slot(value) else {
            return;
        };
        *args_streamed = true;
        if !delta.is_empty() {
            Self::push_delta(index, StreamBlockDelta::ToolInputJson(delta), out);
        }
    }

    fn handle_args_done(&mut self, value: &Value, out: &mut EventQueue) {
        let arguments = non_empty_owned(value, "arguments");
        let Some((index, args_streamed)) = self.function_call_slot(value) else {
            return;
        };
        if *args_streamed {
            return;
        }
        *args_streamed = true;
        if let Some(args) = arguments {
            Self::push_delta(index, StreamBlockDelta::ToolInputJson(args), out);
        }
    }

    fn handle_summary_delta(&mut self, value: &Value, out: &mut EventQueue) {
        let Some(output_index) = u64_field(value, "output_index") else {
            return;
        };
        let summary_index = u64_field(value, "summary_index").unwrap_or(0);
        let delta = str_field(value, "delta").unwrap_or_default().to_owned();
        let entry = self
            .items
            .entry(output_index)
            .or_insert_with(|| ItemState::Reasoning {
                item_id: non_empty_owned(value, "item_id"),
                index: None,
                last_summary_index: None,
            });
        let ItemState::Reasoning {
            index,
            last_summary_index,
            ..
        } = entry
        else {
            return;
        };
        let opened = *index;
        let separator = matches!(*last_summary_index, Some(prev) if prev != summary_index);
        *last_summary_index = Some(summary_index);

        let block = match opened {
            Some(i) => i,
            None => {
                let i = self.open_block(StreamBlockKind::Thinking, out);
                if let Some(ItemState::Reasoning { index, .. }) = self.items.get_mut(&output_index)
                {
                    *index = Some(i);
                }
                i
            }
        };
        if separator {
            Self::push_delta(
                block,
                StreamBlockDelta::Thinking(SUMMARY_SEPARATOR.to_owned()),
                out,
            );
        }
        if !delta.is_empty() {
            Self::push_delta(block, StreamBlockDelta::Thinking(delta), out);
        }
    }

    fn finish_response(&mut self, value: &Value, stop: StopReason, out: &mut EventQueue) {
        let response = value.get("response");
        self.emit_message_start(response, out);
        // 截断（incomplete）或网关省略 done 事件时仍有未闭合块，按 index 升序补发闭合。
        let open: Vec<u32> = self.open_blocks.iter().copied().collect();
        for index in open {
            self.close_block(index, out);
        }
        self.text_parts.clear();
        self.text_outputs.clear();
        self.items.clear();
        let usage = response
            .and_then(|r| r.get("usage"))
            .filter(|u| u.is_object())
            .map(normalize_usage);
        out.push_back(Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(stop),
            usage,
        }));
        out.push_back(Ok(ModelStreamEvent::MessageStop));
        self.finished = true;
    }

    fn push_upstream_error(&mut self, error: Option<&Value>, fallback: &str, out: &mut EventQueue) {
        self.errored = true;
        let code =
            error.and_then(|e| non_empty_owned(e, "code").or_else(|| non_empty_owned(e, "type")));
        let raw_msg = error
            .and_then(|e| non_empty_owned(e, "message"))
            .unwrap_or_else(|| fallback.to_owned());
        let retryable = is_retryable_error_code(code.as_deref());
        out.push_back(Err(CoreError::Provider {
            code,
            message: redact_tokens(&raw_msg),
            retryable,
            status_code: None,
        }));
    }
}

fn part_text(part: &Value) -> Option<String> {
    non_empty_owned(part, "text").or_else(|| non_empty_owned(part, "refusal"))
}

fn output_has_function_call(value: &Value) -> bool {
    value
        .get("response")
        .and_then(|r| r.get("output"))
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| str_field(item, "type") == Some("function_call"))
        })
}

/// Responses 的 `input_tokens` 已含缓存命中、`output_tokens` 已含推理 token，与 IR 统一口径一致，直接透传。
fn normalize_usage(usage: &Value) -> PartialUsage {
    PartialUsage {
        input_tokens: u64_field(usage, "input_tokens"),
        output_tokens: u64_field(usage, "output_tokens"),
        cache_read_tokens: usage
            .get("input_tokens_details")
            .and_then(|d| u64_field(d, "cached_tokens")),
        cache_creation_tokens: None,
        reasoning_tokens: usage
            .get("output_tokens_details")
            .and_then(|d| u64_field(d, "reasoning_tokens")),
        total_tokens: u64_field(usage, "total_tokens"),
    }
}

fn is_retryable_error_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "server_error"
                | "internal_error"
                | "rate_limit_exceeded"
                | "rate_limit_error"
                | "server_is_overloaded"
                | "overloaded_error"
                | "timeout"
        )
    )
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelResponse,
        ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningConfig, ReasoningEffort,
        ReasoningOpaque, ResponseAccumulator, Role, StopReason, StreamBlockDelta, StreamBlockKind,
        ToolDefinition, ToolResultContent,
    };
    use serde_json::{Value, json};

    use super::SseDecoder;
    use crate::encode::{EncodeOptions, encode_request};

    fn decode_in_chunks(raw: &[u8], chunk_size: usize) -> Vec<Result<ModelStreamEvent, CoreError>> {
        let mut decoder = SseDecoder::new();
        let mut queue = VecDeque::new();
        let mut items = Vec::new();
        for chunk in raw.chunks(chunk_size) {
            decoder.push_bytes(chunk, &mut queue);
            items.extend(queue.drain(..));
        }
        decoder.finish_eof(&mut queue);
        items.extend(queue.drain(..));
        items
    }

    fn decode_ok(raw: &str, chunk_size: usize) -> Vec<ModelStreamEvent> {
        decode_in_chunks(raw.as_bytes(), chunk_size)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法 SSE 不应报错")
    }

    fn accumulate(events: &[ModelStreamEvent]) -> ModelResponse {
        let mut acc = ResponseAccumulator::new();
        for ev in events {
            acc.push(ev).expect("ResponseAccumulator 推入事件失败");
        }
        acc.finish().expect("ResponseAccumulator 收敛失败")
    }

    fn first_err(raw: &[u8], chunk_size: usize) -> CoreError {
        decode_in_chunks(raw, chunk_size)
            .into_iter()
            .find_map(Result::err)
            .expect("预期解码报错")
    }

    fn sse(events: &[Value]) -> String {
        events
            .iter()
            .map(|ev| {
                let kind = ev["type"].as_str().expect("事件必须带 type");
                format!("event: {kind}\ndata: {ev}\n\n")
            })
            .collect()
    }

    fn opaque(payload: &str, item_id: &str) -> ReasoningOpaque {
        ReasoningOpaque {
            protocol: ProtocolKind::OpenAiResponses,
            payload: payload.into(),
            item_id: Some(item_id.into()),
        }
    }

    #[test]
    fn decodes_real_shape_fixture_byte_by_byte_with_crlf_and_roundtrips_followup_request() {
        let fixture = include_str!("../tests/fixtures/reasoning_tool_call_stream.sse");
        let crlf = fixture.replace('\n', "\r\n");
        let events = decode_ok(&crlf, 1);

        // response.created 与 response.in_progress 只产生一次 MessageStart。
        let starts: Vec<&ModelStreamEvent> = events
            .iter()
            .filter(|e| matches!(e, ModelStreamEvent::MessageStart { .. }))
            .collect();
        assert_eq!(
            starts,
            vec![&ModelStreamEvent::MessageStart {
                response_id: Some("resp_0199realshape".into()),
                model: Some("gpt-5-2025-08-07".into()),
                usage: None,
            }]
        );

        // 每个输出项/内容分片分配唯一递增 index，推理块延迟开启并选对类型。
        let block_starts: Vec<(u32, StreamBlockKind)> = events
            .iter()
            .filter_map(|e| match e {
                ModelStreamEvent::BlockStart { index, kind } => Some((*index, kind.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            block_starts,
            vec![
                (0, StreamBlockKind::Thinking),
                (
                    1,
                    StreamBlockKind::RedactedThinking {
                        opaque: opaque("gAAAAABpEncOpaque02==", "rs_02opaque"),
                    }
                ),
                (2, StreamBlockKind::Text),
                (
                    3,
                    StreamBlockKind::ToolUse {
                        id: "call_read_01".into(),
                        name: "read_file".into(),
                    }
                ),
                (
                    4,
                    StreamBlockKind::ToolUse {
                        id: "call_list_02".into(),
                        name: "list_workspace".into(),
                    }
                ),
            ]
        );

        // encrypted_content 在 output_item.done 以 ThinkingOpaque 补到块闭合前。
        let stop0 = events
            .iter()
            .position(|e| *e == ModelStreamEvent::BlockStop { index: 0 })
            .expect("必须闭合 index 0");
        assert_eq!(
            events[stop0 - 1],
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(opaque(
                    "gAAAAABpEncSummary01==",
                    "rs_01summary"
                )),
            }
        );

        // 用量归一化：cached_tokens -> cache_read_tokens，reasoning_tokens 与 total_tokens 透传。
        let tail = &events[events.len() - 2..];
        assert_eq!(
            tail,
            &[
                ModelStreamEvent::MessageDelta {
                    stop_reason: Some(StopReason::ToolUse),
                    usage: Some(PartialUsage {
                        input_tokens: Some(2048),
                        output_tokens: Some(412),
                        cache_read_tokens: Some(1536),
                        cache_creation_tokens: None,
                        reasoning_tokens: Some(256),
                        total_tokens: Some(2460),
                    }),
                },
                ModelStreamEvent::MessageStop,
            ]
        );

        let response = accumulate(&events);
        let serialized = serde_json::to_string(&response).expect("序列化响应失败");
        assert!(
            !serialized.contains('\u{FFFD}'),
            "多字节中文出现替换字符：{serialized}"
        );
        assert_eq!(response.id.as_deref(), Some("resp_0199realshape"));
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.usage.input_tokens, 2048);
        assert_eq!(response.usage.reasoning_tokens, Some(256));
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "先读取工作区配置，再列出目录。\n\n注意编码边界。".into(),
                    opaque: Some(opaque("gAAAAABpEncSummary01==", "rs_01summary")),
                },
                ContentBlock::RedactedThinking {
                    opaque: opaque("gAAAAABpEncOpaque02==", "rs_02opaque"),
                },
                ContentBlock::Text {
                    text: "我先读取配置/设置.json。".into(),
                },
                ContentBlock::ToolUse {
                    id: "call_read_01".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "配置/设置.json" }),
                },
                ContentBlock::ToolUse {
                    id: "call_list_02".into(),
                    name: "list_workspace".into(),
                    input: json!({}),
                },
            ]
        );

        // 收敛结果作为下一轮 Assistant 历史重新编码，与期望线格式逐字段一致。
        let followup = ModelRequest {
            model: "gpt-5-2025-08-07".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请检查配置并列出工作区".into(),
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: response.content,
                },
                Message {
                    role: Role::Tool,
                    content: vec![
                        ContentBlock::ToolResult {
                            tool_use_id: "call_read_01".into(),
                            content: vec![
                                ToolResultContent::Text("读取成功：主题=dark".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/png".into(),
                                    data: "iVBORw0KGgo=".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "call_list_02".into(),
                            content: vec![ToolResultContent::Text("无权限".into())],
                            is_error: true,
                        },
                    ],
                },
            ],
            tools: vec![
                ToolDefinition {
                    name: "read_file".into(),
                    description: "读取文件".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"],
                        "additionalProperties": false
                    }),
                    strict: Some(true),
                },
                ToolDefinition {
                    name: "list_workspace".into(),
                    description: "列出工作区".into(),
                    input_schema: json!({ "type": "object", "properties": {} }),
                    strict: None,
                },
            ],
            max_tokens: Some(2048),
            temperature: None,
            stop_sequences: vec![],
            reasoning: Some(ReasoningConfig {
                effort: Some(ReasoningEffort::Medium),
                budget_tokens: None,
            }),
        };
        let encoded = encode_request(&followup, &EncodeOptions::default()).expect("重编码失败");
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/followup_request_expected.json"
        ))
        .expect("解析期望 fixture 失败");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn maps_incomplete_reasons_closes_open_blocks_and_normalizes_partial_usage() {
        let len_events = decode_ok(
            include_str!("../tests/fixtures/incomplete_max_output_tokens.sse"),
            3,
        );
        let len_resp = accumulate(&len_events);
        assert_eq!(len_resp.stop_reason, StopReason::MaxTokens);
        assert_eq!(
            len_resp.content,
            vec![ContentBlock::Text {
                text: "输出被截断在".into()
            }]
        );
        assert_eq!(len_resp.usage.output_tokens, 32);
        assert_eq!(len_resp.usage.reasoning_tokens, Some(24));
        assert_eq!(len_resp.usage.cache_read_tokens, Some(0));

        let filter_events = decode_ok(
            include_str!("../tests/fixtures/incomplete_content_filter.sse"),
            5,
        );
        let filter_resp = accumulate(&filter_events);
        assert_eq!(filter_resp.stop_reason, StopReason::ContentFilter);
        assert!(filter_resp.content.is_empty());
        assert_eq!(filter_resp.usage.input_tokens, 40);
        // 上游未给 details 时不臆造缓存/推理计数。
        assert_eq!(filter_resp.usage.cache_read_tokens, None);
        assert_eq!(filter_resp.usage.reasoning_tokens, None);
        assert_eq!(filter_resp.usage.total_tokens, Some(40));

        let unknown = sse(&[json!({
            "type": "response.incomplete",
            "response": {
                "id": "resp_unknown",
                "model": "gpt-5",
                "status": "incomplete",
                "incomplete_details": { "reason": "turn_limit" },
                "usage": null
            }
        })]);
        let unknown_events = decode_ok(&unknown, 4);
        // 未收到 response.created 时由终止事件补发 MessageStart，保留响应 id。
        assert!(matches!(
            &unknown_events[0],
            ModelStreamEvent::MessageStart { response_id: Some(id), .. } if id == "resp_unknown"
        ));
        let unknown_resp = accumulate(&unknown_events);
        assert_eq!(
            unknown_resp.stop_reason,
            StopReason::Other("turn_limit".into())
        );
        assert_eq!(unknown_resp.usage.input_tokens, 0);
    }

    #[test]
    fn maps_response_failed_and_error_events_to_redacted_provider_errors() {
        let failed = first_err(
            include_str!("../tests/fixtures/response_failed.sse").as_bytes(),
            1,
        );
        match failed {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("server_error"));
                assert!(retryable, "server_error 应可重试");
                assert_eq!(status_code, None);
                assert!(!message.contains("leakedFailedKey123"), "未脱敏：{message}");
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        let top_level_error = sse(&[json!({
            "type": "error",
            "code": "invalid_prompt",
            "message": "Invalid prompt, key sk-proj-abcdef123456 rejected",
            "param": null,
            "sequence_number": 3
        })]);
        match first_err(top_level_error.as_bytes(), 6) {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("invalid_prompt"));
                assert!(!retryable);
                assert!(!message.contains("abcdef123456"), "未脱敏：{message}");
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        // 部分网关把错误包在 `error` 对象里。
        let nested_error = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_exceeded\",\"message\":\"slow down\"}}\n\n";
        match first_err(nested_error.as_bytes(), 9) {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("rate_limit_exceeded"));
                assert_eq!(message, "slow down");
                assert!(retryable);
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
    }

    #[test]
    fn reports_truncated_eof_invalid_utf8_and_malformed_json() {
        let truncated = sse(&[
            json!({"type": "response.created", "response": {"id": "resp_cut", "model": "gpt-5"}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": {"id": "msg_1", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "response.content_part.added", "output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": ""}}),
            json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "半截"}),
        ]);
        assert!(matches!(
            first_err(truncated.as_bytes(), 7),
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                status_code: None,
                ..
            } if c == "stream_disconnected"
        ));

        let invalid_utf8: &[u8] = b"event: response.created\ndata: \xFF\xFE\n\n";
        assert!(matches!(
            first_err(invalid_utf8, 5),
            CoreError::Provider { code: Some(ref c), retryable: false, .. } if c == "invalid_utf8"
        ));

        let malformed = b"event: response.created\ndata: {oops\n\n";
        assert!(matches!(
            first_err(malformed, 5),
            CoreError::Provider { code: Some(ref c), retryable: false, .. } if c == "invalid_sse_json"
        ));

        // 终止事件之后到达的多余帧与 [DONE] 一律忽略，不产生额外事件。
        let mut after_done = include_str!("../tests/fixtures/text_completed.sse").to_owned();
        after_done.push_str("data: [DONE]\n\n");
        after_done.push_str(&sse(&[json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "多余"})]));
        let events = decode_ok(&after_done, 11);
        assert_eq!(events.last(), Some(&ModelStreamEvent::MessageStop));
        assert_eq!(
            accumulate(&events).content,
            vec![ContentBlock::Text {
                text: "配置已读取完毕".into()
            }]
        );
    }

    #[test]
    fn falls_back_to_done_payloads_and_ignores_unknown_items_for_gateways() {
        // 网关只发 output_item.done（无增量、无 added）、夹带未知 item 类型与多行 data。
        let raw = format!(
            "{}{}{}",
            sse(&[
                json!({"type": "response.created", "response": {"id": "resp_gw", "model": "gpt-5"}}),
                json!({"type": "response.output_item.added", "output_index": 0, "item": {"id": "ws_1", "type": "web_search_call", "status": "in_progress"}}),
                json!({"type": "response.web_search_call.searching", "output_index": 0, "item_id": "ws_1"}),
                json!({"type": "response.output_item.done", "output_index": 0, "item": {"id": "ws_1", "type": "web_search_call", "status": "completed"}}),
                json!({"type": "response.output_item.done", "output_index": 1, "item": {"id": "rs_gw", "type": "reasoning", "encrypted_content": "enc_gw", "summary": [{"type": "summary_text", "text": "网关摘要"}]}}),
                json!({"type": "response.output_item.done", "output_index": 2, "item": {"id": "msg_gw", "type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "网关正文"}]}}),
                json!({"type": "response.output_item.done", "output_index": 3, "item": {"id": "fc_gw", "type": "function_call", "call_id": "call_gw", "name": "pwd", "arguments": "{\"deep\":true}"}}),
            ]),
            ": keep-alive\n",
            concat!(
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\n",
                "data: \"response\":{\"id\":\"resp_gw\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":9,\"output_tokens\":3}}}\n\n",
            ),
        );
        let events = decode_ok(&raw, 13);
        let response = accumulate(&events);
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "网关摘要".into(),
                    opaque: Some(opaque("enc_gw", "rs_gw")),
                },
                ContentBlock::Text {
                    text: "网关正文".into()
                },
                ContentBlock::ToolUse {
                    id: "call_gw".into(),
                    name: "pwd".into(),
                    input: json!({ "deep": true }),
                },
            ]
        );
    }

    #[test]
    fn stateful_reasoning_without_encrypted_content_keeps_item_id() {
        let raw = sse(&[
            json!({"type": "response.created", "response": {"id": "resp_st", "model": "gpt-5"}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": {"id": "rs_sum", "type": "reasoning", "summary": []}}),
            json!({"type": "response.reasoning_summary_text.delta", "item_id": "rs_sum", "output_index": 0, "summary_index": 0, "delta": "有状态摘要"}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": {"id": "rs_sum", "type": "reasoning", "summary": [{"type": "summary_text", "text": "有状态摘要"}]}}),
            json!({"type": "response.output_item.added", "output_index": 1, "item": {"id": "rs_bare", "type": "reasoning", "summary": []}}),
            json!({"type": "response.output_item.done", "output_index": 1, "item": {"id": "rs_bare", "type": "reasoning", "summary": []}}),
            json!({"type": "response.output_item.added", "output_index": 2, "item": {"id": "msg_st", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "response.output_text.delta", "item_id": "msg_st", "output_index": 2, "content_index": 0, "delta": "无 part.added 也能开块"}),
            json!({"type": "response.output_item.done", "output_index": 2, "item": {"id": "msg_st", "type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "无 part.added 也能开块"}]}}),
            json!({"type": "response.completed", "response": {"id": "resp_st", "status": "completed", "output": [{"type": "message"}], "usage": {"input_tokens": 5, "output_tokens": 2}}}),
        ]);
        let response = accumulate(&decode_ok(&raw, 17));
        assert_eq!(response.stop_reason, StopReason::EndTurn);
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "有状态摘要".into(),
                    opaque: Some(opaque("", "rs_sum")),
                },
                ContentBlock::RedactedThinking {
                    opaque: opaque("", "rs_bare"),
                },
                ContentBlock::Text {
                    text: "无 part.added 也能开块".into()
                },
            ]
        );
    }

    #[test]
    fn message_without_item_added_is_not_backfilled_twice_after_part_done() {
        // 网关省略 output_item.added，但下发了增量与 content_part.done；item done 不得再回填一遍。
        let raw = sse(&[
            json!({"type": "response.created", "response": {"id": "resp_noadd", "model": "gpt-5"}}),
            json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "你好"}),
            json!({"type": "response.content_part.done", "output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": "你好"}}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": {"id": "msg_noadd", "type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "你好"}]}}),
            json!({"type": "response.completed", "response": {"id": "resp_noadd", "status": "completed", "output": [], "usage": {"input_tokens": 3, "output_tokens": 1}}}),
        ]);
        let response = accumulate(&decode_ok(&raw, 5));
        assert_eq!(
            response.content,
            vec![ContentBlock::Text {
                text: "你好".into()
            }]
        );
    }
}
