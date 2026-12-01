//! OpenAI Chat Completions SSE 字节流解析与块边界合成状态机。
//!
//! Chat Completions 流没有显式块边界，本模块按 ADR-0007 为推理、正文与每个工具调用合成
//! 递增且互不冲突的 IR `BlockStart`/`BlockStop`：IR `index` 由适配器分配，
//! 与上游 `tool_calls[i].index` 无关。

use std::collections::{BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, SecretString, StopReason, StreamBlockDelta,
    StreamBlockKind,
};
use serde::Deserialize;
use serde_json::Value;

use crate::redact_message;

/// 当前处于流式输出中的推理或正文块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentKind {
    Thinking,
    Text,
}

#[derive(Debug)]
struct ToolSlot {
    /// 上游 `tool_calls[i].index`；部分兼容网关省略该字段时为 `None`。
    upstream_index: Option<u32>,
    /// 上游给出的调用 id；缺失时开块用合成 id，但不回写此字段，以免误判后续分片的 id 冲突。
    id: Option<String>,
    name: String,
    /// 已开启的 IR 块 index；在拿到工具名之前为 `None`，参数先缓冲在 `pending_args`。
    ir_index: Option<u32>,
    pending_args: String,
}

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    raw_buf: Vec<u8>,
    read_pos: usize,
    data_buf: String,
    has_data: bool,
    started: bool,
    next_index: u32,
    open_blocks: BTreeSet<u32>,
    current_content: Option<(ContentKind, u32)>,
    tool_slots: Vec<ToolSlot>,
    done: bool,
    errored: bool,
    /// 当前请求的密钥，仅用于从上游回显的错误消息里按原文擦除；`SecretString` 的 Debug 固定脱敏、Drop 清零。
    redaction_secret: Option<SecretString>,
}

#[derive(Debug, Deserialize)]
struct WireChunk {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    // 部分兼容网关在用量分片里发送 `"choices": null`，用 Option 同时容忍缺省与 null。
    #[serde(default)]
    choices: Option<Vec<WireChoice>>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct WireChoice {
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    delta: Option<WireDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    /// 官方拒答文本；作为可见正文并入 `Text` 块，避免产出无任何提示的空回复。
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct WireToolCallDelta {
    #[serde(default)]
    index: Option<u32>,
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

#[derive(Debug, Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<WirePromptDetails>,
    #[serde(default)]
    completion_tokens_details: Option<WireCompletionDetails>,
}

#[derive(Debug, Deserialize)]
struct WirePromptDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WireCompletionDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

type EventQueue = VecDeque<Result<ModelStreamEvent, CoreError>>;

impl SseDecoder {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 创建解码器，并让 SSE 内嵌错误按 `secret` 原文擦除（网关自定义密钥不一定命中 `sk-`/`Bearer` 模式）。
    pub(crate) fn with_redaction(secret: Option<SecretString>) -> Self {
        Self {
            redaction_secret: secret,
            ..Self::default()
        }
    }

    /// 推入任意边界切分的原始字节块，按 `\n` 切行确保多字节 UTF-8 与 `\r\n` 无损解码。
    pub(crate) fn push_bytes(&mut self, chunk: &[u8], out: &mut EventQueue) {
        if self.errored || self.done || chunk.is_empty() {
            return;
        }
        self.raw_buf.extend_from_slice(chunk);

        while !self.errored && !self.done {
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

    /// 底层字节流到达 EOF 时冲洗尾部缓冲并校验是否完整收到 `data: [DONE]`。
    pub(crate) fn finish_eof(&mut self, out: &mut EventQueue) {
        if self.errored || self.done {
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
        if !self.errored && !self.done && self.has_data {
            self.dispatch_frame(out);
        }
        if !self.errored && !self.done {
            self.fail(
                out,
                CoreError::Provider {
                    code: Some("stream_disconnected".into()),
                    message: "Chat Completions SSE 流在收到 [DONE] 前中断".into(),
                    retryable: true,
                    status_code: None,
                },
            );
        }
    }

    /// 本 crate 两处密钥明文暴露点之一（另一处为 `build_headers`），仅用于错误消息原文擦除。
    pub(crate) fn redaction_secret(&self) -> Option<&str> {
        self.redaction_secret.as_ref().map(SecretString::expose)
    }

    fn fail(&mut self, out: &mut EventQueue, err: CoreError) {
        self.errored = true;
        out.push_back(Err(err));
    }

    fn process_line_bytes(&mut self, line_bytes: &[u8], out: &mut EventQueue) {
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            self.fail(
                out,
                CoreError::Provider {
                    code: Some("invalid_utf8".into()),
                    message: "Chat Completions SSE 帧包含非法 UTF-8 字节".into(),
                    retryable: false,
                    status_code: None,
                },
            );
            return;
        };

        if line.is_empty() {
            if self.has_data {
                self.dispatch_frame(out);
            }
            return;
        }
        // 以冒号开头的是 SSE 注释（网关心跳，如 `: OPENROUTER PROCESSING`）。
        if line.starts_with(':') {
            return;
        }

        let (field, raw_value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        if field == "data" {
            if self.has_data {
                self.data_buf.push('\n');
            }
            self.data_buf.push_str(raw_value);
            self.has_data = true;
        }
    }

    fn dispatch_frame(&mut self, out: &mut EventQueue) {
        let data = std::mem::take(&mut self.data_buf);
        self.has_data = false;

        let trimmed = data.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == "[DONE]" {
            self.handle_done(out);
            return;
        }

        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                self.fail(
                    out,
                    CoreError::Provider {
                        code: Some("invalid_sse_json".into()),
                        message: format!("解析 Chat Completions SSE JSON 负载失败: {err}"),
                        retryable: false,
                        status_code: None,
                    },
                );
                return;
            }
        };

        if let Some(error) = value.get("error").filter(|e| !e.is_null()) {
            let err = map_stream_error(error, self.redaction_secret());
            self.fail(out, err);
            return;
        }

        let chunk = match serde_json::from_value::<WireChunk>(value) {
            Ok(chunk) => chunk,
            Err(err) => {
                self.fail(
                    out,
                    CoreError::Provider {
                        code: Some("invalid_sse_event".into()),
                        message: format!("解析 Chat Completions 流式分片失败: {err}"),
                        retryable: false,
                        status_code: None,
                    },
                );
                return;
            }
        };
        self.handle_chunk(chunk, out);
    }

    fn handle_chunk(&mut self, chunk: WireChunk, out: &mut EventQueue) {
        if !self.started {
            self.started = true;
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id: chunk.id,
                model: chunk.model,
                usage: None,
            }));
        }

        let mut stop_reason = None;
        // 仅消费首个候选（n = 1）；其余候选不进入单步响应。
        for choice in chunk
            .choices
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.index.unwrap_or(0) == 0)
        {
            if let Some(delta) = choice.delta {
                self.handle_delta(delta, out);
                if self.errored {
                    return;
                }
            }
            if let Some(reason) = choice.finish_reason.as_deref() {
                stop_reason = Some(map_finish_reason(reason));
            }
        }

        let usage = chunk.usage.map(map_usage);
        if stop_reason.is_some() || usage.is_some() {
            out.push_back(Ok(ModelStreamEvent::MessageDelta { stop_reason, usage }));
        }
    }

    fn handle_delta(&mut self, delta: WireDelta, out: &mut EventQueue) {
        if let Some(reasoning) = delta.reasoning_content.filter(|s| !s.is_empty()) {
            let index = self.ensure_content_block(ContentKind::Thinking, out);
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::Thinking(reasoning),
            }));
        }
        for text in [delta.content, delta.refusal]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
        {
            let index = self.ensure_content_block(ContentKind::Text, out);
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::Text(text),
            }));
        }
        for tool_call in delta.tool_calls.unwrap_or_default() {
            self.handle_tool_call(tool_call, out);
        }
    }

    /// 返回当前同类推理/正文块的 IR index；类型切换时先闭合旧块再开启新块。
    fn ensure_content_block(&mut self, kind: ContentKind, out: &mut EventQueue) -> u32 {
        if let Some((current_kind, index)) = self.current_content {
            if current_kind == kind {
                return index;
            }
            self.close_block(index, out);
        }
        let index = self.open_block(
            match kind {
                ContentKind::Thinking => StreamBlockKind::Thinking,
                ContentKind::Text => StreamBlockKind::Text,
            },
            out,
        );
        self.current_content = Some((kind, index));
        index
    }

    fn open_block(&mut self, kind: StreamBlockKind, out: &mut EventQueue) -> u32 {
        let index = self.next_index;
        self.next_index = self.next_index.saturating_add(1);
        self.open_blocks.insert(index);
        out.push_back(Ok(ModelStreamEvent::BlockStart { index, kind }));
        index
    }

    fn close_block(&mut self, index: u32, out: &mut EventQueue) {
        if self.open_blocks.remove(&index) {
            out.push_back(Ok(ModelStreamEvent::BlockStop { index }));
        }
    }

    fn handle_tool_call(&mut self, tool_call: WireToolCallDelta, out: &mut EventQueue) {
        let function = tool_call.function.unwrap_or_default();
        let id = tool_call.id.filter(|s| !s.is_empty());
        let name = function.name.filter(|s| !s.is_empty());

        let slot_pos = match tool_call.index {
            // 取同一上游 index 的最近槽位；若新分片带有与之不同的 id，说明上游复用了 index，另开新调用。
            Some(upstream) => self
                .tool_slots
                .iter()
                .rposition(|slot| slot.upstream_index == Some(upstream))
                // 只有同时带 name（像新调用的开头）的分片才因 id 不同另开槽位；
                // 不带 name 的续片即使 id 不同（部分代理回填分片级 id）也续接原调用。
                .filter(|&pos| match (&self.tool_slots[pos].id, &id) {
                    (Some(existing), Some(incoming)) => existing == incoming || name.is_none(),
                    _ => true,
                }),
            // 省略 index 的网关：携带新 id/name 视为新调用，否则续接最近一个调用。
            None if id.is_some() || name.is_some() => self
                .tool_slots
                .iter()
                .position(|slot| id.is_some() && slot.id == id),
            None => self.tool_slots.len().checked_sub(1),
        };
        let slot_pos = slot_pos.unwrap_or_else(|| {
            self.tool_slots.push(ToolSlot {
                upstream_index: tool_call.index,
                id: None,
                name: String::new(),
                ir_index: None,
                pending_args: String::new(),
            });
            self.tool_slots.len() - 1
        });

        let slot = &mut self.tool_slots[slot_pos];
        if slot.id.is_none() {
            slot.id = id;
        }
        if slot.ir_index.is_none()
            && let Some(name) = name
        {
            slot.name = name;
        }
        if let Some(args) = function.arguments.filter(|s| !s.is_empty()) {
            slot.pending_args.push_str(&args);
        }

        if slot.ir_index.is_none() && !slot.name.is_empty() {
            let synthesized_id = slot
                .id
                .clone()
                .unwrap_or_else(|| synthesize_tool_call_id(slot_pos));
            let name = slot.name.clone();
            let index = self.open_block(
                StreamBlockKind::ToolUse {
                    id: synthesized_id,
                    name,
                },
                out,
            );
            self.tool_slots[slot_pos].ir_index = Some(index);
        }

        let slot = &mut self.tool_slots[slot_pos];
        if let Some(index) = slot.ir_index
            && !slot.pending_args.is_empty()
        {
            let args = std::mem::take(&mut slot.pending_args);
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index,
                delta: StreamBlockDelta::ToolInputJson(args),
            }));
        }
    }

    /// 收到 `[DONE]`：按 IR index 升序闭合全部未闭合块，再发 `MessageStop`。
    fn handle_done(&mut self, out: &mut EventQueue) {
        if self.tool_slots.iter().any(|slot| slot.ir_index.is_none()) {
            self.fail(
                out,
                CoreError::Provider {
                    code: Some("invalid_tool_call".into()),
                    message: "Chat Completions 流中的工具调用直到 [DONE] 仍缺少函数名".into(),
                    retryable: false,
                    status_code: None,
                },
            );
            return;
        }
        if !self.started {
            self.started = true;
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id: None,
                model: None,
                usage: None,
            }));
        }
        let open: Vec<u32> = self.open_blocks.iter().copied().collect();
        for index in open {
            self.close_block(index, out);
        }
        self.current_content = None;
        self.done = true;
        out.push_back(Ok(ModelStreamEvent::MessageStop));
    }
}

fn synthesize_tool_call_id(position: usize) -> String {
    format!("call_synth_{position}")
}

fn map_finish_reason(wire: &str) -> StopReason {
    match wire {
        "stop" => StopReason::EndTurn,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        "content_filter" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_owned()),
    }
}

/// 按 ADR-0007 映射为稀疏 `PartialUsage`：上游未给出的字段保持 `None`，`cache_creation_tokens` 无对应字段。
fn map_usage(usage: WireUsage) -> PartialUsage {
    PartialUsage {
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        cache_read_tokens: usage.prompt_tokens_details.and_then(|d| d.cached_tokens),
        cache_creation_tokens: None,
        reasoning_tokens: usage
            .completion_tokens_details
            .and_then(|d| d.reasoning_tokens),
        total_tokens: usage.total_tokens,
    }
}

fn value_as_code(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// 映射 SSE 内嵌 `{"error": ...}`：`code` 优先、回退 `type`，消息统一脱敏。
fn map_stream_error(error: &Value, active_secret: Option<&str>) -> CoreError {
    let (code, kind, raw_msg) = match error {
        Value::String(msg) => (None, None, msg.clone()),
        Value::Object(obj) => (
            value_as_code(obj.get("code")),
            value_as_code(obj.get("type")),
            obj.get("message")
                .and_then(Value::as_str)
                .map_or_else(|| "上游 SSE 返回错误".to_owned(), str::to_owned),
        ),
        other => (None, None, other.to_string()),
    };
    let retryable =
        is_retryable_error_code(code.as_deref()) || is_retryable_error_code(kind.as_deref());
    CoreError::Provider {
        code: code.or(kind),
        message: redact_message(&raw_msg, active_secret),
        retryable,
        status_code: None,
    }
}

fn is_retryable_error_code(code: Option<&str>) -> bool {
    let Some(code) = code else {
        return false;
    };
    if let Ok(status) = code.parse::<u16>() {
        return crate::is_retryable_status(status);
    }
    matches!(
        code,
        "server_error"
            | "api_error"
            | "rate_limit_exceeded"
            | "rate_limit_error"
            | "overloaded_error"
            | "service_unavailable"
            | "timeout"
            | "timeout_error"
    )
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent,
        PartialUsage, ResponseAccumulator, Role, StopReason, StreamBlockDelta, StreamBlockKind,
        ToolResultContent,
    };
    use serde_json::{Value, json};

    use agent_core::SecretString;

    use super::SseDecoder;
    use crate::encode::{EncodeOptions, encode_request};
    use crate::{MaxTokensField, SystemRole};

    const FIXTURE: &str = include_str!("../tests/fixtures/reasoning_multi_tool_calls_stream.sse");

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

    fn first_err(raw: &[u8], chunk_size: usize) -> CoreError {
        decode_in_chunks(raw, chunk_size)
            .into_iter()
            .find_map(Result::err)
            .expect("预期解码出错")
    }

    fn accumulate(events: &[ModelStreamEvent]) -> agent_core::ModelResponse {
        let mut acc = ResponseAccumulator::new();
        for ev in events {
            acc.push(ev).expect("ResponseAccumulator 推入失败");
        }
        acc.finish().expect("ResponseAccumulator 收敛失败")
    }

    fn chunk(delta: &Value, finish_reason: Option<&str>) -> String {
        let payload = json!({
            "id": "chatcmpl-unit",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4.1",
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }],
        });
        format!("data: {payload}\n\n")
    }

    /// 把 tool_calls[].function.arguments 字符串解析为 JSON 值后再比较，规避 serde_json 键序特性差异。
    fn normalize_arguments(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map.iter_mut() {
                    if key == "arguments"
                        && let Value::String(raw) = inner
                    {
                        *inner = serde_json::from_str(raw).expect("arguments 必须是合法 JSON");
                    } else {
                        normalize_arguments(inner);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(normalize_arguments),
            _ => {}
        }
    }

    #[test]
    fn decodes_real_shape_fixture_byte_by_byte_with_crlf_and_roundtrips_followup_request() {
        let crlf_bytes = FIXTURE
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .into_bytes();
        let events: Vec<ModelStreamEvent> = decode_in_chunks(&crlf_bytes, 1)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("真实形状 fixture 不应报错");

        assert_eq!(
            events[0],
            ModelStreamEvent::MessageStart {
                response_id: Some("chatcmpl-B9xRealShape01".into()),
                model: Some("gpt-4.1-2025-04-14".into()),
                usage: None,
            }
        );
        assert_eq!(
            events[1],
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            }
        );
        // 推理切换到正文时先闭合推理块，再以新的 IR index 开启文本块。
        let stop0 = events
            .iter()
            .position(|e| *e == ModelStreamEvent::BlockStop { index: 0 })
            .expect("必须闭合推理块 0");
        assert_eq!(
            events[stop0 + 1],
            ModelStreamEvent::BlockStart {
                index: 1,
                kind: StreamBlockKind::Text,
            }
        );
        assert!(
            !events.iter().any(|e| matches!(
                e,
                ModelStreamEvent::BlockDelta {
                    delta: StreamBlockDelta::ThinkingOpaque(_),
                    ..
                }
            )),
            "Chat Completions 推理不得发出 ThinkingOpaque"
        );
        // 上游 tool_calls[i].index 0/1 映射为不与文本/推理冲突的 IR index 2/3。
        assert!(events.contains(&ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::ToolUse {
                id: "call_read_01Hq9".into(),
                name: "read_file".into(),
            },
        }));
        assert!(events.contains(&ModelStreamEvent::BlockStart {
            index: 3,
            kind: StreamBlockKind::ToolUse {
                id: "call_list_02Zk7".into(),
                name: "list_dir".into(),
            },
        }));

        // finish_reason 与 usage 分处两个分片，各自产出互不冲刷的稀疏 MessageDelta。
        let deltas: Vec<&ModelStreamEvent> = events
            .iter()
            .filter(|e| matches!(e, ModelStreamEvent::MessageDelta { .. }))
            .collect();
        assert_eq!(
            deltas,
            vec![
                &ModelStreamEvent::MessageDelta {
                    stop_reason: Some(StopReason::ToolUse),
                    usage: None,
                },
                &ModelStreamEvent::MessageDelta {
                    stop_reason: None,
                    usage: Some(PartialUsage {
                        input_tokens: Some(1520),
                        output_tokens: Some(230),
                        cache_read_tokens: Some(1024),
                        cache_creation_tokens: None,
                        reasoning_tokens: Some(96),
                        total_tokens: Some(1750),
                    }),
                },
            ]
        );

        // [DONE] 时按 index 升序闭合全部未闭合块，再发 MessageStop。
        let tail = &events[events.len() - 4..];
        assert_eq!(
            tail,
            &[
                ModelStreamEvent::BlockStop { index: 1 },
                ModelStreamEvent::BlockStop { index: 2 },
                ModelStreamEvent::BlockStop { index: 3 },
                ModelStreamEvent::MessageStop,
            ]
        );

        let response = accumulate(&events);
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.id.as_deref(), Some("chatcmpl-B9xRealShape01"));
        assert_eq!(response.usage.input_tokens, 1520);
        assert_eq!(response.usage.output_tokens, 230);
        assert_eq!(response.usage.cache_read_tokens, Some(1024));
        assert_eq!(response.usage.cache_creation_tokens, None);
        assert_eq!(response.usage.reasoning_tokens, Some(96));
        assert_eq!(response.usage.total_tokens, Some(1750));
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "先检查工作区配置文件，再核对编码边界与目录结构。".into(),
                    opaque: None,
                },
                ContentBlock::Text {
                    text: "我将读取配置文件并列出目录。".into(),
                },
                ContentBlock::ToolUse {
                    id: "call_read_01Hq9".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "配置/设置.json", "full": true }),
                },
                ContentBlock::ToolUse {
                    id: "call_list_02Zk7".into(),
                    name: "list_dir".into(),
                    input: json!({}),
                },
            ]
        );
        let serialized = serde_json::to_string(&response).expect("序列化失败");
        assert!(
            !serialized.contains('\u{FFFD}'),
            "出现 U+FFFD：{serialized}"
        );

        let followup = ModelRequest {
            model: "gpt-4.1-2025-04-14".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请检查配置并列出目录".into(),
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
                            tool_use_id: "call_read_01Hq9".into(),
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
                            tool_use_id: "call_list_02Zk7".into(),
                            content: vec![ToolResultContent::Text("目录无读取权限".into())],
                            is_error: true,
                        },
                    ],
                },
            ],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: None,
        };
        let options = EncodeOptions {
            system_role: SystemRole::Developer,
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            include_usage: true,
        };
        let mut encoded = encode_request(&followup, &options).expect("往返重编码失败");
        let mut expected: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/reasoning_multi_tool_followup_expected.json"
        ))
        .expect("解析 expected fixture 失败");
        normalize_arguments(&mut encoded);
        normalize_arguments(&mut expected);
        assert_eq!(encoded, expected);
    }

    #[test]
    fn maps_finish_reasons_including_function_call_and_unknown_other() {
        let cases = [
            ("stop", StopReason::EndTurn),
            ("tool_calls", StopReason::ToolUse),
            ("function_call", StopReason::ToolUse),
            ("length", StopReason::MaxTokens),
            ("content_filter", StopReason::ContentFilter),
            (
                "insufficient_system_resource",
                StopReason::Other("insufficient_system_resource".into()),
            ),
        ];
        for (wire, expected) in cases {
            let sse = format!(
                "{}{}data: [DONE]\n\n",
                chunk(&json!({ "role": "assistant", "content": "好" }), None),
                chunk(&json!({}), Some(wire)),
            );
            let response = accumulate(&decode_ok(&sse, 7));
            assert_eq!(response.stop_reason, expected, "wire={wire}");
        }
    }

    #[test]
    fn maps_sse_error_payloads_with_redaction_and_retryability() {
        let err = first_err(include_bytes!("../tests/fixtures/stream_error.sse"), 11);
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("server_error"));
                assert!(retryable);
                assert_eq!(status_code, None);
                assert!(message.contains("The server had an error"));
                assert!(
                    !message.contains("LeakedToken0123456789"),
                    "未脱敏：{message}"
                );
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        let invalid = "data: {\"error\":{\"message\":\"Invalid 'messages[1].content'\",\"type\":\"invalid_request_error\",\"param\":\"messages\",\"code\":\"invalid_value\"}}\n\n";
        match first_err(invalid.as_bytes(), 5) {
            CoreError::Provider {
                code, retryable, ..
            } => {
                assert_eq!(code.as_deref(), Some("invalid_value"));
                assert!(!retryable);
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        let rate_limited = "data: {\"error\":{\"message\":\"Rate limit reached\",\"type\":\"requests\",\"code\":\"rate_limit_exceeded\"}}\n\n";
        assert!(matches!(
            first_err(rate_limited.as_bytes(), 3),
            CoreError::Provider {
                retryable: true,
                ..
            }
        ));

        // 兼容网关以纯字符串或数值 code 返回错误。
        let string_err = "data: {\"error\":\"upstream exploded: Bearer gw_plain_token_xyz\"}\n\n";
        match first_err(string_err.as_bytes(), 4) {
            CoreError::Provider { message, .. } => {
                assert!(message.contains("upstream exploded"));
                assert!(!message.contains("gw_plain_token_xyz"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
        let numeric_code = "data: {\"error\":{\"message\":\"busy\",\"code\":503}}\n\n";
        match first_err(numeric_code.as_bytes(), 4) {
            CoreError::Provider {
                code, retryable, ..
            } => {
                assert_eq!(code.as_deref(), Some("503"));
                assert!(retryable);
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
    }

    #[test]
    fn eof_without_done_is_retryable_and_malformed_frames_are_fatal() {
        let truncated = chunk(&json!({ "role": "assistant", "content": "半截" }), None);
        assert!(matches!(
            first_err(truncated.as_bytes(), 9),
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                status_code: None,
                ..
            } if c == "stream_disconnected"
        ));

        // 末尾无空行直接 EOF 的 [DONE] 帧也要被冲洗并识别。
        let done_without_blank = format!(
            "{}data: [DONE]",
            chunk(&json!({ "content": "完成" }), Some("stop"))
        );
        let events = decode_ok(&done_without_blank, 6);
        assert_eq!(events.last(), Some(&ModelStreamEvent::MessageStop));

        let invalid_utf8: &[u8] = b"data: \xFF\xFE\n\n";
        assert!(matches!(
            first_err(invalid_utf8, 3),
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_utf8"
        ));

        let malformed = b"data: {not json\n\n";
        assert!(matches!(
            first_err(malformed, 4),
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_sse_json"
        ));

        // [DONE] 之后的多余帧被忽略，不得触发 MessageStop 后事件。
        let after_done = format!(
            "{}data: [DONE]\n\n{}",
            chunk(&json!({ "content": "a" }), Some("stop")),
            chunk(&json!({ "content": "b" }), None),
        );
        let events = decode_ok(&after_done, 8);
        assert_eq!(events.last(), Some(&ModelStreamEvent::MessageStop));
        assert_eq!(
            accumulate(&events).content,
            vec![ContentBlock::Text { text: "a".into() }]
        );
    }

    #[test]
    fn usage_mapping_is_sparse_and_may_share_chunk_with_finish_reason() {
        let combined = concat!(
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\n",
            "data: [DONE]\n\n",
        );
        let events = decode_ok(combined, 10);
        let deltas: Vec<&ModelStreamEvent> = events
            .iter()
            .filter(|e| matches!(e, ModelStreamEvent::MessageDelta { .. }))
            .collect();
        assert_eq!(
            deltas,
            vec![&ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: Some(PartialUsage {
                    input_tokens: Some(7),
                    output_tokens: Some(3),
                    ..PartialUsage::default()
                }),
            }]
        );
        let response = accumulate(&events);
        assert_eq!(response.usage.input_tokens, 7);
        assert_eq!(response.usage.output_tokens, 3);
        assert_eq!(response.usage.cache_read_tokens, None);
        assert_eq!(response.usage.reasoning_tokens, None);
        assert_eq!(response.usage.total_tokens, None);

        // details 为 null 时不得填出 Some(0)。
        let null_details = concat!(
            "data: {\"id\":\"c2\",\"choices\":null,\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1,\"total_tokens\":6,\"prompt_tokens_details\":null,\"completion_tokens_details\":null}}\n\n",
            "data: [DONE]\n\n",
        );
        let events = decode_ok(null_details, 12);
        assert!(events.contains(&ModelStreamEvent::MessageDelta {
            stop_reason: None,
            usage: Some(PartialUsage {
                input_tokens: Some(5),
                output_tokens: Some(1),
                total_tokens: Some(6),
                ..PartialUsage::default()
            }),
        }));
    }

    #[test]
    fn alternating_reasoning_and_text_get_distinct_increasing_indices() {
        let sse = format!(
            "{}{}{}{}data: [DONE]\n\n",
            chunk(&json!({ "role": "assistant", "content": "先说" }), None),
            chunk(&json!({ "reasoning_content": "再想" }), None),
            chunk(
                &json!({ "content": "后说", "reasoning_content": null }),
                None
            ),
            chunk(&json!({}), Some("stop")),
        );
        let events = decode_ok(&sse, 13);
        let starts: Vec<(u32, StreamBlockKind)> = events
            .iter()
            .filter_map(|e| match e {
                ModelStreamEvent::BlockStart { index, kind } => Some((*index, kind.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            starts,
            vec![
                (0, StreamBlockKind::Text),
                (1, StreamBlockKind::Thinking),
                (2, StreamBlockKind::Text),
            ]
        );
        let response = accumulate(&events);
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Text {
                    text: "先说".into()
                },
                ContentBlock::Thinking {
                    text: "再想".into(),
                    opaque: None,
                },
                ContentBlock::Text {
                    text: "后说".into()
                },
            ]
        );
    }

    #[test]
    fn tool_call_fragments_buffer_until_named_and_fallback_missing_ids() {
        // 首片只有 id 与部分参数、名称在第二片才到；另一调用缺 id 与 index。
        let sse = format!(
            "{}{}{}{}{}data: [DONE]\n\n",
            chunk(
                &json!({ "role": "assistant", "content": null, "tool_calls": [
                    { "index": 0, "id": "call_late_name", "type": "function", "function": { "arguments": "{\"q\":" } }
                ]}),
                None
            ),
            chunk(
                &json!({ "tool_calls": [
                    { "index": 0, "function": { "name": "search", "arguments": "\"中文" } }
                ]}),
                None
            ),
            chunk(
                &json!({ "tool_calls": [
                    { "index": 0, "function": { "arguments": "\"}" } }
                ]}),
                None
            ),
            chunk(
                &json!({ "tool_calls": [
                    { "type": "function", "function": { "name": "pwd", "arguments": "" } }
                ]}),
                None
            ),
            chunk(&json!({}), Some("tool_calls")),
        );
        let response = accumulate(&decode_ok(&sse, 1));
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.content.len(), 2, "实际：{:?}", response.content);
        assert_eq!(
            response.content[0],
            ContentBlock::ToolUse {
                id: "call_late_name".into(),
                name: "search".into(),
                input: json!({ "q": "中文" }),
            }
        );
        match &response.content[1] {
            ContentBlock::ToolUse { id, name, input } => {
                assert!(!id.is_empty(), "缺失 id 时必须合成非空 id");
                assert_eq!(name, "pwd");
                assert_eq!(input, &json!({}));
            }
            other => panic!("预期 ToolUse，实际：{other:?}"),
        }

        // 直到 [DONE] 都没有名称的工具调用属于畸形上游，返回不可重试错误。
        let nameless = format!(
            "{}data: [DONE]\n\n",
            chunk(
                &json!({ "tool_calls": [{ "index": 0, "id": "call_x", "function": { "arguments": "{}" } }] }),
                Some("tool_calls")
            ),
        );
        assert!(matches!(
            first_err(nameless.as_bytes(), 16),
            CoreError::Provider {
                retryable: false,
                ..
            }
        ));
    }

    #[test]
    fn ignores_secondary_choices_heartbeats_and_empty_deltas() {
        let sse = concat!(
            ": ping\n\n",
            "data: {\"id\":\"c3\",\"model\":\"m\",\"choices\":[{\"index\":1,\"delta\":{\"content\":\"候选二\"},\"finish_reason\":null},{\"index\":0,\"delta\":{\"content\":\"候选一\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c3\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"c3\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let events = decode_ok(sse, 2);
        let response = accumulate(&events);
        assert_eq!(
            response.content,
            vec![ContentBlock::Text {
                text: "候选一".into()
            }]
        );
        let start_count = events
            .iter()
            .filter(|e| matches!(e, ModelStreamEvent::MessageStart { .. }))
            .count();
        assert_eq!(start_count, 1, "MessageStart 只能发出一次");
    }

    #[test]
    fn reused_upstream_index_with_new_id_opens_separate_tool_block() {
        // 部分自托管服务对每个并行调用都发 index 0，只靠不同 id 区分。
        let sse = format!(
            "{}{}{}{}data: [DONE]\n\n",
            chunk(
                &json!({ "tool_calls": [
                    { "index": 0, "id": "call_a", "type": "function", "function": { "name": "f", "arguments": "{\"x\":" } }
                ]}),
                None
            ),
            chunk(
                &json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "1}" } }] }),
                None
            ),
            chunk(
                &json!({ "tool_calls": [
                    { "index": 0, "id": "call_b", "type": "function", "function": { "name": "g", "arguments": "{\"y\":2}" } }
                ]}),
                None
            ),
            chunk(&json!({}), Some("tool_calls")),
        );
        let response = accumulate(&decode_ok(&sse, 5));
        assert_eq!(
            response.content,
            vec![
                ContentBlock::ToolUse {
                    id: "call_a".into(),
                    name: "f".into(),
                    input: json!({ "x": 1 }),
                },
                ContentBlock::ToolUse {
                    id: "call_b".into(),
                    name: "g".into(),
                    input: json!({ "y": 2 }),
                },
            ]
        );
    }

    #[test]
    fn refusal_delta_is_kept_as_visible_text() {
        let sse = format!(
            "{}{}{}data: [DONE]\n\n",
            chunk(
                &json!({ "role": "assistant", "content": null, "refusal": "抱歉，" }),
                None
            ),
            chunk(&json!({ "refusal": "我无法协助。" }), None),
            chunk(&json!({}), Some("stop")),
        );
        let response = accumulate(&decode_ok(&sse, 4));
        assert_eq!(
            response.content,
            vec![ContentBlock::Text {
                text: "抱歉，我无法协助。".into()
            }]
        );
        assert_eq!(response.stop_reason, StopReason::EndTurn);
    }

    #[test]
    fn sse_error_scrubs_active_non_pattern_secret() {
        let secret = "gw-plain-secret-999";
        let sse = format!(
            "{}data: {}\n\n",
            chunk(&json!({ "content": "首帧" }), None),
            json!({ "error": { "message": format!("invalid token: {secret}"), "type": "invalid_request_error" } }),
        );
        let mut decoder = SseDecoder::with_redaction(Some(SecretString::new(secret)));
        let mut queue = VecDeque::new();
        decoder.push_bytes(sse.as_bytes(), &mut queue);
        let err = queue
            .into_iter()
            .find_map(Result::err)
            .expect("SSE error 必须映射为 Err");
        let text = format!("{err} {err:?}");
        assert!(!text.contains(secret), "SSE 错误泄露了网关密钥：{text}");
        assert!(text.contains("[REDACTED]"), "预期出现脱敏占位：{text}");
        assert!(
            format!("{decoder:?}").contains("[REDACTED]")
                && !format!("{decoder:?}").contains(secret)
        );
    }

    #[test]
    fn continuation_fragment_with_different_id_but_no_name_stays_on_same_call() {
        // 有的代理在每个分片上回填分片级 id；不带 name 的续片不能被当成新调用。
        let sse = format!(
            "{}{}{}data: [DONE]\n\n",
            chunk(
                &json!({ "tool_calls": [
                    { "index": 0, "id": "call_a", "type": "function", "function": { "name": "f", "arguments": "{\"x\":" } }
                ]}),
                None
            ),
            chunk(
                &json!({ "tool_calls": [{ "index": 0, "id": "call_a_1", "function": { "arguments": "1}" } }] }),
                None
            ),
            chunk(&json!({}), Some("tool_calls")),
        );
        let response = accumulate(&decode_ok(&sse, 6));
        assert_eq!(
            response.content,
            vec![ContentBlock::ToolUse {
                id: "call_a".into(),
                name: "f".into(),
                input: json!({ "x": 1 }),
            }]
        );
    }
}
