//! OpenAI Responses (`/v1/responses`) SSE 字节流解析与事件状态机。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque, SecretString,
    StopReason, StreamBlockDelta, StreamBlockKind,
};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::{is_retryable_status, redact_message};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Default)]
struct ReasoningItemState {
    item_id: Option<String>,
    ir_index: Option<u32>,
    last_summary_index: Option<u32>,
    saw_summary_delta: bool,
    closed: bool,
}

#[derive(Debug)]
enum TextPartState {
    OutputText {
        ir_index: u32,
        saw_delta: bool,
        closed: bool,
    },
    Ignored,
}

#[derive(Debug, Default)]
struct MessageItemState {
    parts: BTreeMap<u32, TextPartState>,
}

#[derive(Debug, Default)]
struct FunctionCallItemState {
    ir_index: Option<u32>,
    call_id: String,
    name: String,
    pending_args: String,
    saw_args_delta: bool,
    closed: bool,
}

#[derive(Debug)]
enum OutputItemState {
    Reasoning(ReasoningItemState),
    Message(MessageItemState),
    FunctionCall(FunctionCallItemState),
    Ignored,
}

#[derive(Debug)]
pub(crate) struct SseDecoder {
    raw_buf: Vec<u8>,
    read_pos: usize,
    event_type: Option<String>,
    data_buf: String,
    has_data: bool,
    started_message: bool,
    next_block_index: u32,
    items: BTreeMap<u32, OutputItemState>,
    open_blocks: BTreeSet<u32>,
    has_function_call: bool,
    seen_terminal: bool,
    errored: bool,
    active_secret: Option<SecretString>,
}

#[derive(Debug, Deserialize)]
struct ResponseEnvelopePayload {
    #[serde(default)]
    response: Option<WireResponseObject>,
}

#[derive(Debug, Default, Deserialize)]
struct WireResponseObject {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output: Vec<WireOutputSummary>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    incomplete_details: Option<WireIncompleteDetails>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WireOutputSummary {
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireIncompleteDetails {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    input_tokens_details: Option<WireInputTokensDetails>,
    #[serde(default)]
    output_tokens_details: Option<WireOutputTokensDetails>,
}

#[derive(Debug, Default, Deserialize)]
struct WireInputTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct WireOutputTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OutputItemEventPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    item: WireOutputItem,
}

#[derive(Debug, Default, Deserialize)]
struct WireOutputItem {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    summary: Vec<WireSummaryPart>,
    #[serde(default)]
    encrypted_content: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    content: Vec<WireContentPart>,
}

#[derive(Debug, Default, Deserialize)]
struct WireSummaryPart {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ContentPartEventPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    content_index: u32,
    part: WireContentPart,
}

#[derive(Debug, Default, Deserialize)]
struct WireContentPart {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OutputTextDeltaPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    content_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    delta: String,
}

#[derive(Debug, Deserialize)]
struct OutputTextDonePayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    content_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    text: String,
}

#[derive(Debug, Deserialize)]
struct FunctionCallArgsDeltaPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    delta: String,
}

#[derive(Debug, Deserialize)]
struct FunctionCallArgsDonePayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct ReasoningSummaryDeltaPayload {
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    summary_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    delta: String,
}

impl SseDecoder {
    pub(crate) fn new(active_secret: Option<SecretString>) -> Self {
        Self {
            raw_buf: Vec::new(),
            read_pos: 0,
            event_type: None,
            data_buf: String::new(),
            has_data: false,
            started_message: false,
            next_block_index: 0,
            items: BTreeMap::new(),
            open_blocks: BTreeSet::new(),
            has_function_call: false,
            seen_terminal: false,
            errored: false,
            active_secret,
        }
    }

    pub(crate) fn active_secret(&self) -> Option<&SecretString> {
        self.active_secret.as_ref()
    }

    /// 推入任意边界切分的原始字节块，按 `\n` 切行确保多字节 UTF-8 与 `\r\n` 无损解码。
    pub(crate) fn push_bytes(
        &mut self,
        chunk: &[u8],
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.errored || self.seen_terminal || chunk.is_empty() {
            return;
        }
        self.raw_buf.extend_from_slice(chunk);

        while !self.errored && !self.seen_terminal {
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

    /// 底层字节流到达 EOF 时冲洗尾部缓冲并校验是否收到终止事件。
    ///
    /// 若响应在半个多字节 UTF-8 字符或半截 JSON 行处被切断，
    /// 在尚未收到终止事件时统一归类为可重试断流（`stream_disconnected`），而非协议畸形。
    pub(crate) fn finish_eof(&mut self, out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>) {
        if self.errored || self.seen_terminal {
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
            // 无换行尾部若含半截多字节 UTF-8 字节，说明连接在行中被切断，落入下方断流报错。
            if std::str::from_utf8(&line_bytes).is_ok() {
                self.process_line_bytes(&line_bytes, out);
            }
        }
        if !self.errored && !self.seen_terminal && self.has_data {
            let event_name = self.event_type.take();
            let data = std::mem::take(&mut self.data_buf);
            self.has_data = false;
            let trimmed = data.trim();
            if !trimmed.is_empty() && trimmed != "[DONE]" {
                if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                    self.dispatch_json_value(event_name.as_deref(), value, out);
                } else if event_name.as_deref() == Some("error") && !trimmed.starts_with('{') {
                    self.errored = true;
                    out.push_back(Err(CoreError::Provider {
                        code: Some("stream_error".into()),
                        message: redact_message(trimmed, self.active_secret.as_ref()),
                        retryable: false,
                        status_code: None,
                    }));
                }
            }
        }
        if !self.errored && !self.seen_terminal {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("stream_disconnected".into()),
                message: "OpenAI Responses SSE 流在收到终止事件前中断".into(),
                retryable: true,
                status_code: None,
            }));
        }
    }

    fn alloc_block_index(&mut self) -> u32 {
        let idx = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        idx
    }

    fn ensure_message_started(
        &mut self,
        response_id: Option<String>,
        model: Option<String>,
        usage: Option<PartialUsage>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if !self.started_message {
            self.started_message = true;
            out.push_back(Ok(ModelStreamEvent::MessageStart {
                response_id,
                model,
                usage,
            }));
        }
    }

    fn emit_block_start(
        &mut self,
        kind: StreamBlockKind,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) -> u32 {
        self.ensure_message_started(None, None, None, out);
        let index = self.alloc_block_index();
        self.open_blocks.insert(index);
        out.push_back(Ok(ModelStreamEvent::BlockStart { index, kind }));
        index
    }

    fn emit_block_stop(
        &mut self,
        index: u32,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.open_blocks.remove(&index) {
            out.push_back(Ok(ModelStreamEvent::BlockStop { index }));
        }
    }

    fn process_line_bytes(
        &mut self,
        line_bytes: &[u8],
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("invalid_utf8".into()),
                message: "OpenAI Responses SSE 帧包含非法 UTF-8 字节".into(),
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
            "event" => {
                self.event_type = Some(raw_value.to_owned());
            }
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

    fn dispatch_frame(&mut self, out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>) {
        let event_name = self.event_type.take();
        let data = std::mem::take(&mut self.data_buf);
        self.has_data = false;

        if self.seen_terminal {
            return;
        }

        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }

        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                self.errored = true;
                if event_name.as_deref() == Some("error") {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("stream_error".into()),
                        message: redact_message(trimmed, self.active_secret.as_ref()),
                        retryable: false,
                        status_code: None,
                    }));
                } else {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("invalid_sse_json".into()),
                        message: format!("解析 OpenAI Responses SSE JSON 负载失败: {err}"),
                        retryable: false,
                        status_code: None,
                    }));
                }
                return;
            }
        };

        self.dispatch_json_value(event_name.as_deref(), value, out);
    }

    fn dispatch_json_value(
        &mut self,
        event_name: Option<&str>,
        value: Value,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        // SSE 显式标记 `event: error` 时优先按错误帧处理，防止 JSON 负载携带非 `"error"` 的
        // 顶层 `type`（如 `"invalid_request_error"` / `"server_error"`）覆盖错误路由。
        if event_name == Some("error") {
            let target = value
                .get("error")
                .filter(|v| !v.is_null())
                .unwrap_or(&value);
            self.push_error_value(target, "stream_error", out);
            return;
        }

        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or(event_name)
            .map(str::to_owned);

        match kind.as_deref() {
            Some("response.created") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                let (response_id, model, usage) = match payload.response {
                    Some(resp) => (resp.id, resp.model, resp.usage.and_then(normalize_usage)),
                    None => (None, None, None),
                };
                self.ensure_message_started(response_id, model, usage, out);
            }
            Some("response.in_progress") => {
                // 正常流先有 response.created，此处不重复发 MessageStart；仅当漏发 created 时兜底。
                if !self.started_message
                    && let Ok(payload) = serde_json::from_value::<ResponseEnvelopePayload>(value)
                    && let Some(resp) = payload.response
                {
                    let usage = resp.usage.and_then(normalize_usage);
                    self.ensure_message_started(resp.id, resp.model, usage, out);
                }
            }
            Some("response.output_item.added") => {
                let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) else {
                    return;
                };
                self.handle_output_item_added(payload, out);
            }
            Some("response.content_part.added") => {
                let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) else {
                    return;
                };
                self.handle_content_part_added(payload, out);
            }
            Some("response.output_text.delta") => {
                let Some(payload) = self.parse_event::<OutputTextDeltaPayload>(value, out) else {
                    return;
                };
                self.handle_output_text_delta(payload, out);
            }
            Some("response.output_text.done") => {
                let Some(payload) = self.parse_event::<OutputTextDonePayload>(value, out) else {
                    return;
                };
                self.handle_output_text_done(payload, out);
            }
            Some("response.content_part.done") => {
                let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) else {
                    return;
                };
                self.handle_content_part_done(payload, out);
            }
            Some("response.function_call_arguments.delta") => {
                let Some(payload) = self.parse_event::<FunctionCallArgsDeltaPayload>(value, out)
                else {
                    return;
                };
                self.handle_function_call_args_delta(payload, out);
            }
            Some("response.function_call_arguments.done") => {
                let Some(payload) = self.parse_event::<FunctionCallArgsDonePayload>(value, out)
                else {
                    return;
                };
                self.handle_function_call_args_done(payload, out);
            }
            Some("response.reasoning_summary_text.delta") => {
                let Some(payload) = self.parse_event::<ReasoningSummaryDeltaPayload>(value, out)
                else {
                    return;
                };
                self.handle_reasoning_summary_delta(payload, out);
            }
            Some("response.output_item.done") => {
                let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) else {
                    return;
                };
                self.handle_output_item_done(payload, out);
            }
            Some("response.completed") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                self.handle_terminal(payload.response.unwrap_or_default(), false, out);
            }
            Some("response.incomplete") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                self.handle_terminal(payload.response.unwrap_or_default(), true, out);
            }
            Some("response.failed") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                let err_val = payload
                    .response
                    .and_then(|r| r.error)
                    .filter(|v| !v.is_null());
                match err_val {
                    Some(err_obj) => self.push_error_value(&err_obj, "response_failed", out),
                    None => {
                        self.errored = true;
                        out.push_back(Err(CoreError::Provider {
                            code: Some("response_failed".into()),
                            message: "OpenAI Responses 响应失败".into(),
                            retryable: false,
                            status_code: None,
                        }));
                    }
                }
            }
            Some("response.cancelled") => {
                self.errored = true;
                out.push_back(Err(CoreError::Provider {
                    code: Some("response_cancelled".into()),
                    message: "OpenAI Responses 响应被服务端取消".into(),
                    retryable: false,
                    status_code: None,
                }));
            }
            Some("error") => {
                let target = value
                    .get("error")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&value);
                self.push_error_value(target, "stream_error", out);
            }
            _ => {
                // 若兼容网关不带 type 直接发 {"error": {...}}，按错误事件处理；其余辅助/扩展事件安全忽略。
                if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
                    self.push_error_value(err_val, "stream_error", out);
                }
            }
        }
    }

    fn parse_event<T: for<'de> Deserialize<'de>>(
        &mut self,
        value: Value,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) -> Option<T> {
        match serde_json::from_value(value) {
            Ok(parsed) => Some(parsed),
            Err(err) => {
                self.errored = true;
                out.push_back(Err(CoreError::Provider {
                    code: Some("invalid_sse_event".into()),
                    message: format!("解析 OpenAI Responses SSE 事件结构失败: {err}"),
                    retryable: false,
                    status_code: None,
                }));
                None
            }
        }
    }

    fn handle_output_item_added(
        &mut self,
        payload: OutputItemEventPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let OutputItemEventPayload { output_index, item } = payload;
        match item.kind.as_str() {
            "reasoning" => {
                // 延迟发出 BlockStart：待首条 reasoning_summary_text.delta 开 Thinking，
                // 或到 output_item.done 无摘要仅含 encrypted_content 时开 RedactedThinking。
                let item_id = item.id.filter(|s| !s.is_empty());
                self.items.insert(
                    output_index,
                    OutputItemState::Reasoning(ReasoningItemState {
                        item_id,
                        ..ReasoningItemState::default()
                    }),
                );
            }
            "message" => {
                self.items.insert(
                    output_index,
                    OutputItemState::Message(MessageItemState::default()),
                );
            }
            "function_call" => {
                self.has_function_call = true;
                let call_id = item.call_id.unwrap_or_default();
                let name = item.name.unwrap_or_default();
                let initial_args = item.arguments.unwrap_or_default();
                let mut state = FunctionCallItemState {
                    ir_index: None,
                    call_id,
                    name,
                    pending_args: String::new(),
                    saw_args_delta: false,
                    closed: false,
                };
                if !state.call_id.is_empty() && !state.name.is_empty() {
                    let ir_index = self.emit_block_start(
                        StreamBlockKind::ToolUse {
                            id: state.call_id.clone(),
                            name: state.name.clone(),
                        },
                        out,
                    );
                    state.ir_index = Some(ir_index);
                    if !initial_args.is_empty() {
                        state.saw_args_delta = true;
                        out.push_back(Ok(ModelStreamEvent::BlockDelta {
                            index: ir_index,
                            delta: StreamBlockDelta::ToolInputJson(initial_args),
                        }));
                    }
                } else if !initial_args.is_empty() {
                    state.pending_args.push_str(&initial_args);
                }
                self.items
                    .insert(output_index, OutputItemState::FunctionCall(state));
            }
            _ => {
                self.items.insert(output_index, OutputItemState::Ignored);
            }
        }
    }

    fn handle_content_part_added(
        &mut self,
        payload: ContentPartEventPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let ContentPartEventPayload {
            output_index,
            content_index,
            part,
        } = payload;

        if matches!(
            self.items.get(&output_index),
            Some(
                OutputItemState::Ignored
                    | OutputItemState::Reasoning(_)
                    | OutputItemState::FunctionCall(_)
            )
        ) {
            return;
        }

        if part.kind != "output_text" {
            let entry = self
                .items
                .entry(output_index)
                .or_insert_with(|| OutputItemState::Message(MessageItemState::default()));
            if let OutputItemState::Message(msg) = entry {
                msg.parts.insert(content_index, TextPartState::Ignored);
            }
            return;
        }

        let already_exists = matches!(
            self.items.get(&output_index),
            Some(OutputItemState::Message(msg)) if msg.parts.contains_key(&content_index)
        );
        if already_exists {
            return;
        }

        let ir_index = self.emit_block_start(StreamBlockKind::Text, out);
        let mut saw_delta = false;
        if let Some(text) = part.text
            && !text.is_empty()
        {
            saw_delta = true;
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: ir_index,
                delta: StreamBlockDelta::Text(text),
            }));
        }

        let entry = self
            .items
            .entry(output_index)
            .or_insert_with(|| OutputItemState::Message(MessageItemState::default()));
        if let OutputItemState::Message(msg) = entry {
            msg.parts.insert(
                content_index,
                TextPartState::OutputText {
                    ir_index,
                    saw_delta,
                    closed: false,
                },
            );
        }
    }

    fn handle_output_text_delta(
        &mut self,
        payload: OutputTextDeltaPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let OutputTextDeltaPayload {
            output_index,
            content_index,
            delta,
        } = payload;
        if delta.is_empty() {
            return;
        }

        let existing_index = match self.items.get_mut(&output_index) {
            Some(OutputItemState::Message(msg)) => match msg.parts.get_mut(&content_index) {
                Some(TextPartState::OutputText {
                    ir_index,
                    saw_delta,
                    closed,
                }) => {
                    if *closed {
                        return;
                    }
                    *saw_delta = true;
                    Some(*ir_index)
                }
                Some(TextPartState::Ignored) => return,
                None => None,
            },
            Some(_) => return,
            None => None,
        };

        let ir_index = match existing_index {
            Some(idx) => idx,
            None => {
                let idx = self.emit_block_start(StreamBlockKind::Text, out);
                let entry = self
                    .items
                    .entry(output_index)
                    .or_insert_with(|| OutputItemState::Message(MessageItemState::default()));
                if let OutputItemState::Message(msg) = entry {
                    msg.parts.insert(
                        content_index,
                        TextPartState::OutputText {
                            ir_index: idx,
                            saw_delta: true,
                            closed: false,
                        },
                    );
                }
                idx
            }
        };

        out.push_back(Ok(ModelStreamEvent::BlockDelta {
            index: ir_index,
            delta: StreamBlockDelta::Text(delta),
        }));
    }

    fn handle_output_text_done(
        &mut self,
        payload: OutputTextDonePayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let OutputTextDonePayload {
            output_index,
            content_index,
            text,
        } = payload;
        if text.is_empty() {
            return;
        }
        if let Some(OutputItemState::Message(msg)) = self.items.get_mut(&output_index)
            && let Some(TextPartState::OutputText {
                ir_index,
                saw_delta,
                closed,
            }) = msg.parts.get_mut(&content_index)
            && !*closed
            && !*saw_delta
        {
            *saw_delta = true;
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: *ir_index,
                delta: StreamBlockDelta::Text(text),
            }));
        }
    }

    fn handle_content_part_done(
        &mut self,
        payload: ContentPartEventPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let ContentPartEventPayload {
            output_index,
            content_index,
            part,
        } = payload;

        let to_stop = if let Some(OutputItemState::Message(msg)) = self.items.get_mut(&output_index)
            && let Some(TextPartState::OutputText {
                ir_index,
                saw_delta,
                closed,
            }) = msg.parts.get_mut(&content_index)
            && !*closed
        {
            if !*saw_delta
                && let Some(text) = part.text
                && !text.is_empty()
            {
                *saw_delta = true;
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: *ir_index,
                    delta: StreamBlockDelta::Text(text),
                }));
            }
            *closed = true;
            Some(*ir_index)
        } else {
            None
        };

        if let Some(idx) = to_stop {
            self.emit_block_stop(idx, out);
        }
    }

    fn handle_function_call_args_delta(
        &mut self,
        payload: FunctionCallArgsDeltaPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let FunctionCallArgsDeltaPayload {
            output_index,
            delta,
        } = payload;
        if delta.is_empty() {
            return;
        }
        let Some(OutputItemState::FunctionCall(fc)) = self.items.get_mut(&output_index) else {
            return;
        };
        if fc.closed {
            return;
        }
        if let Some(ir_index) = fc.ir_index {
            fc.saw_args_delta = true;
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: ir_index,
                delta: StreamBlockDelta::ToolInputJson(delta),
            }));
        } else {
            fc.pending_args.push_str(&delta);
        }
    }

    fn handle_function_call_args_done(
        &mut self,
        payload: FunctionCallArgsDonePayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let FunctionCallArgsDonePayload {
            output_index,
            arguments,
        } = payload;
        let Some(OutputItemState::FunctionCall(fc)) = self.items.get_mut(&output_index) else {
            return;
        };
        if fc.closed {
            return;
        }
        if let Some(ir_index) = fc.ir_index {
            if !fc.saw_args_delta && !arguments.is_empty() {
                fc.saw_args_delta = true;
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: ir_index,
                    delta: StreamBlockDelta::ToolInputJson(arguments),
                }));
            }
        } else if fc.pending_args.is_empty() && !arguments.is_empty() {
            fc.pending_args = arguments;
        }
    }

    fn handle_reasoning_summary_delta(
        &mut self,
        payload: ReasoningSummaryDeltaPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let ReasoningSummaryDeltaPayload {
            item_id,
            output_index,
            summary_index,
            delta,
        } = payload;
        if delta.is_empty() {
            return;
        }

        let need_open = match self.items.get(&output_index) {
            Some(OutputItemState::Reasoning(r)) => {
                if r.closed {
                    return;
                }
                r.ir_index.is_none()
            }
            Some(_) => return,
            None => true,
        };

        let new_index = if need_open {
            Some(self.emit_block_start(StreamBlockKind::Thinking, out))
        } else {
            None
        };

        let entry = self
            .items
            .entry(output_index)
            .or_insert_with(|| OutputItemState::Reasoning(ReasoningItemState::default()));
        let OutputItemState::Reasoning(reasoning) = entry else {
            return;
        };
        if reasoning.item_id.is_none() {
            reasoning.item_id = item_id.filter(|s| !s.is_empty());
        }
        if let Some(idx) = new_index {
            reasoning.ir_index = Some(idx);
        }
        let Some(ir_index) = reasoning.ir_index else {
            return;
        };

        if reasoning.saw_summary_delta
            && reasoning
                .last_summary_index
                .is_some_and(|prev| prev != summary_index)
        {
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: ir_index,
                delta: StreamBlockDelta::Thinking("\n".to_owned()),
            }));
        }
        reasoning.last_summary_index = Some(summary_index);
        reasoning.saw_summary_delta = true;
        out.push_back(Ok(ModelStreamEvent::BlockDelta {
            index: ir_index,
            delta: StreamBlockDelta::Thinking(delta),
        }));
    }

    fn handle_output_item_done(
        &mut self,
        payload: OutputItemEventPayload,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let OutputItemEventPayload { output_index, item } = payload;
        match item.kind.as_str() {
            "reasoning" => self.finish_reasoning_item(output_index, item, out),
            "message" => self.finish_message_item(output_index, item, out),
            "function_call" => self.finish_function_call_item(output_index, item, out),
            _ => {}
        }
    }

    fn finish_reasoning_item(
        &mut self,
        output_index: u32,
        item: WireOutputItem,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let done_id = item.id.filter(|s| !s.is_empty());
        let encrypted_content = item.encrypted_content.filter(|s| !s.is_empty());
        let done_summary_text = join_summary_parts(&item.summary);

        let (ir_index, item_id) = match self.items.get_mut(&output_index) {
            Some(OutputItemState::Reasoning(r)) => {
                if r.closed {
                    return;
                }
                r.closed = true;
                (r.ir_index, done_id.or_else(|| r.item_id.clone()))
            }
            Some(_) => return,
            None => (None, done_id),
        };

        if let Some(idx) = ir_index {
            // 已在首条 reasoning_summary_text.delta 开启 Thinking 块，补充不透明载荷并闭合。
            if encrypted_content.is_some() || item_id.is_some() {
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: idx,
                    delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: encrypted_content.unwrap_or_default(),
                        item_id,
                    }),
                }));
            }
            self.emit_block_stop(idx, out);
            return;
        }

        // 未收到过摘要增量：若 done 携带非空摘要则兜底发 Thinking；否则仅当有 encrypted_content 时发 RedactedThinking。
        if !done_summary_text.is_empty() {
            let idx = self.emit_block_start(StreamBlockKind::Thinking, out);
            out.push_back(Ok(ModelStreamEvent::BlockDelta {
                index: idx,
                delta: StreamBlockDelta::Thinking(done_summary_text),
            }));
            if encrypted_content.is_some() || item_id.is_some() {
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: idx,
                    delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: encrypted_content.unwrap_or_default(),
                        item_id,
                    }),
                }));
            }
            self.emit_block_stop(idx, out);
        } else if let Some(enc) = encrypted_content {
            let idx = self.emit_block_start(
                StreamBlockKind::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: enc,
                        item_id,
                    },
                },
                out,
            );
            self.emit_block_stop(idx, out);
        }
    }

    fn finish_message_item(
        &mut self,
        output_index: u32,
        item: WireOutputItem,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let mut to_stop = Vec::new();
        let mut seen_parts = BTreeSet::new();

        if let Some(OutputItemState::Message(msg)) = self.items.get_mut(&output_index) {
            for (&part_idx, state) in &mut msg.parts {
                seen_parts.insert(part_idx);
                if let TextPartState::OutputText {
                    ir_index,
                    saw_delta,
                    closed,
                } = state
                    && !*closed
                {
                    if !*saw_delta
                        && let Some(done_part) = item.content.get(part_idx as usize)
                        && let Some(text) = done_part.text.as_deref().filter(|t| !t.is_empty())
                    {
                        *saw_delta = true;
                        out.push_back(Ok(ModelStreamEvent::BlockDelta {
                            index: *ir_index,
                            delta: StreamBlockDelta::Text(text.to_owned()),
                        }));
                    }
                    *closed = true;
                    to_stop.push(*ir_index);
                }
            }
        }

        for idx in to_stop {
            self.emit_block_stop(idx, out);
        }

        // 若上游跳过 content_part.added/delta 仅在 output_item.done 给文本，兜底补发。
        for (idx_usize, part) in item.content.into_iter().enumerate() {
            let Ok(part_idx) = u32::try_from(idx_usize) else {
                continue;
            };
            if seen_parts.contains(&part_idx) || part.kind != "output_text" {
                continue;
            }
            if let Some(text) = part.text.filter(|t| !t.is_empty()) {
                let ir_index = self.emit_block_start(StreamBlockKind::Text, out);
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: ir_index,
                    delta: StreamBlockDelta::Text(text),
                }));
                self.emit_block_stop(ir_index, out);
            }
        }
    }

    fn finish_function_call_item(
        &mut self,
        output_index: u32,
        item: WireOutputItem,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.has_function_call = true;
        let done_call_id = item.call_id.unwrap_or_default();
        let done_name = item.name.unwrap_or_default();
        let done_args = item.arguments.unwrap_or_default();

        let (existing_ir, call_id, name, pending_args, saw_args_delta) =
            match self.items.get_mut(&output_index) {
                Some(OutputItemState::FunctionCall(fc)) => {
                    if fc.closed {
                        return;
                    }
                    fc.closed = true;
                    let cid = if !fc.call_id.is_empty() {
                        fc.call_id.clone()
                    } else {
                        done_call_id
                    };
                    let nm = if !fc.name.is_empty() {
                        fc.name.clone()
                    } else {
                        done_name
                    };
                    (
                        fc.ir_index,
                        cid,
                        nm,
                        std::mem::take(&mut fc.pending_args),
                        fc.saw_args_delta,
                    )
                }
                Some(_) => return,
                None => (None, done_call_id, done_name, String::new(), false),
            };

        let ir_index = match existing_ir {
            Some(idx) => idx,
            None => {
                if call_id.is_empty() || name.is_empty() {
                    self.errored = true;
                    out.push_back(Err(CoreError::Provider {
                        code: Some("invalid_sse_event".into()),
                        message: format!(
                            "OpenAI Responses function_call 项 output_index={output_index} 缺少 call_id 或 name"
                        ),
                        retryable: false,
                        status_code: None,
                    }));
                    return;
                }
                self.emit_block_start(StreamBlockKind::ToolUse { id: call_id, name }, out)
            }
        };

        if !saw_args_delta {
            let fallback_args = if !pending_args.is_empty() {
                pending_args
            } else {
                done_args
            };
            if !fallback_args.is_empty() {
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: ir_index,
                    delta: StreamBlockDelta::ToolInputJson(fallback_args),
                }));
            }
        }

        self.emit_block_stop(ir_index, out);
    }

    fn handle_terminal(
        &mut self,
        resp: WireResponseObject,
        incomplete: bool,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if let Some((&output_index, _)) = self.items.iter().find(|(_, st)| {
            matches!(
                st,
                OutputItemState::FunctionCall(fc) if fc.ir_index.is_none() && !fc.closed
            )
        }) {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("invalid_sse_event".into()),
                message: format!(
                    "OpenAI Responses function_call 项 output_index={output_index} 缺少 call_id 或 name"
                ),
                retryable: false,
                status_code: None,
            }));
            return;
        }

        self.ensure_message_started(resp.id, resp.model, None, out);

        if resp
            .output
            .iter()
            .any(|item| item.kind.as_deref() == Some("function_call"))
        {
            self.has_function_call = true;
        }

        let remaining: Vec<u32> = self.open_blocks.iter().copied().collect();
        for index in remaining {
            self.emit_block_stop(index, out);
        }

        let stop_reason = if incomplete {
            let reason = resp
                .incomplete_details
                .and_then(|d| d.reason)
                .filter(|s| !s.is_empty());
            map_incomplete_reason(reason.as_deref())
        } else if self.has_function_call {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        };

        let usage = resp.usage.and_then(normalize_usage);
        out.push_back(Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(stop_reason),
            usage,
        }));
        self.seen_terminal = true;
        out.push_back(Ok(ModelStreamEvent::MessageStop));
    }

    fn push_error_value(
        &mut self,
        err_val: &Value,
        default_code: &str,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        let (code, kind, raw_msg, status_code) = match err_val {
            Value::Object(map) => {
                let code = map.get("code").and_then(value_to_code_string);
                let kind = map
                    .get("type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && *s != "error")
                    .map(str::to_owned);
                let msg = map
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| "上游 OpenAI Responses SSE 返回错误事件".into());
                let status = map
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|s| u16::try_from(s).ok());
                (code, kind, msg, status)
            }
            Value::String(s) if !s.trim().is_empty() => (None, None, s.clone(), None),
            _ => (
                None,
                None,
                "上游 OpenAI Responses SSE 返回错误事件".into(),
                None,
            ),
        };

        let retryable = status_code.is_some_and(is_retryable_status)
            || is_retryable_error_code(code.as_deref())
            || is_retryable_error_code(kind.as_deref());

        out.push_back(Err(CoreError::Provider {
            code: code.or(kind).or_else(|| Some(default_code.to_owned())),
            message: redact_message(&raw_msg, self.active_secret.as_ref()),
            retryable,
            status_code,
        }));
    }
}

fn join_summary_parts(parts: &[WireSummaryPart]) -> String {
    let mut texts = Vec::new();
    for part in parts {
        if part.kind.as_deref().is_none_or(|k| k == "summary_text")
            && let Some(text) = part.text.as_deref().filter(|t| !t.is_empty())
        {
            texts.push(text);
        }
    }
    texts.join("\n")
}

fn value_to_code_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn normalize_usage(usage: WireUsage) -> Option<PartialUsage> {
    let cache_read_tokens = usage.input_tokens_details.and_then(|d| d.cached_tokens);
    let reasoning_tokens = usage.output_tokens_details.and_then(|d| d.reasoning_tokens);
    let partial = PartialUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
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

fn map_incomplete_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("max_output_tokens") => StopReason::MaxTokens,
        Some("content_filter") => StopReason::ContentFilter,
        Some(other) => StopReason::Other(other.to_owned()),
        None => StopReason::Other("incomplete".to_owned()),
    }
}

fn is_retryable_error_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "rate_limit_exceeded"
                | "rate_limit_error"
                | "server_error"
                | "overloaded"
                | "overloaded_error"
                | "model_overloaded"
                | "too_many_requests"
                | "timeout"
                | "timeout_error"
                | "service_unavailable"
                | "api_error"
        )
    )
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent,
        PartialUsage, ProtocolKind, ReasoningConfig, ReasoningEffort, ReasoningOpaque,
        ResponseAccumulator, Role, SecretString, StopReason, StreamBlockDelta, StreamBlockKind,
        ToolResultContent,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::SseDecoder;
    use crate::OpenAiResponsesConfig;
    use crate::encode::encode_request;

    fn decode_in_chunks_with_secret(
        raw: &[u8],
        chunk_size: usize,
        secret: Option<SecretString>,
    ) -> Vec<Result<ModelStreamEvent, CoreError>> {
        let mut decoder = SseDecoder::new(secret);
        let mut queue = VecDeque::new();
        let mut items = Vec::new();
        for chunk in raw.chunks(chunk_size) {
            decoder.push_bytes(chunk, &mut queue);
            while let Some(item) = queue.pop_front() {
                items.push(item);
            }
        }
        decoder.finish_eof(&mut queue);
        while let Some(item) = queue.pop_front() {
            items.push(item);
        }
        items
    }

    fn decode_in_chunks(raw: &[u8], chunk_size: usize) -> Vec<Result<ModelStreamEvent, CoreError>> {
        decode_in_chunks_with_secret(raw, chunk_size, None)
    }

    #[test]
    fn decodes_real_shape_fixture_byte_by_byte_with_crlf_and_roundtrips_followup_request() {
        let fixture = include_str!("../tests/fixtures/reasoning_redacted_tool_stream.sse");
        let crlf_bytes = fixture.replace('\n', "\r\n").into_bytes();

        // 按 1 字节 1 片喂入，确保多字节中文 UTF-8 与 \r\n 跨任意边界切分无损。
        let items = decode_in_chunks(&crlf_bytes, 1);
        let events: Vec<ModelStreamEvent> = items
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法真实形状 fixture 不应报错");

        // response.created 仅发一次 MessageStart（后续 response.in_progress 不重复发）。
        let msg_starts: Vec<_> = events
            .iter()
            .filter(|ev| matches!(ev, ModelStreamEvent::MessageStart { .. }))
            .collect();
        assert_eq!(msg_starts.len(), 1);
        match &events[0] {
            ModelStreamEvent::MessageStart {
                response_id,
                model,
                usage,
            } => {
                assert_eq!(response_id.as_deref(), Some("resp_0199realshape"));
                assert_eq!(model.as_deref(), Some("o4-mini-2025-04-16"));
                assert_eq!(*usage, None);
            }
            other => panic!("预期首事件为 MessageStart，实际：{other:?}"),
        }

        // 验证 5 个内容块的唯一递增 IR 块 index：0=Thinking, 1=RedactedThinking, 2=Text, 3=ToolUse, 4=ToolUse
        let starts: Vec<(u32, &StreamBlockKind)> = events
            .iter()
            .filter_map(|ev| match ev {
                ModelStreamEvent::BlockStart { index, kind } => Some((*index, kind)),
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), 5);
        assert_eq!(starts[0], (0, &StreamBlockKind::Thinking));
        assert_eq!(
            starts[1],
            (
                1,
                &StreamBlockKind::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "gAAAAAB_enc_redacted_02".into(),
                        item_id: Some("rs_02redacted".into()),
                    }
                }
            )
        );
        assert_eq!(starts[2], (2, &StreamBlockKind::Text));
        assert_eq!(
            starts[3],
            (
                3,
                &StreamBlockKind::ToolUse {
                    id: "call_01read".into(),
                    name: "read_file".into(),
                }
            )
        );
        assert_eq!(
            starts[4],
            (
                4,
                &StreamBlockKind::ToolUse {
                    id: "call_02noop".into(),
                    name: "get_status".into(),
                }
            )
        );

        // 验证 index=0 的 Thinking 在 output_item.done 时发出了 ThinkingOpaque
        assert!(events.iter().any(|ev| {
            matches!(
                ev,
                ModelStreamEvent::BlockDelta {
                    index: 0,
                    delta: StreamBlockDelta::ThinkingOpaque(op)
                } if op.protocol == ProtocolKind::OpenAiResponses
                    && op.payload == "gAAAAAB_enc_summary_01"
                    && op.item_id.as_deref() == Some("rs_01summary")
            )
        }));

        // 验证终止事件携带 StopReason::ToolUse 与完整 PartialUsage
        assert!(events.iter().any(|ev| {
            *ev == ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::ToolUse),
                usage: Some(PartialUsage {
                    input_tokens: Some(1800),
                    output_tokens: Some(240),
                    cache_read_tokens: Some(1200),
                    cache_creation_tokens: None,
                    reasoning_tokens: Some(150),
                    total_tokens: Some(2040),
                }),
            }
        }));
        assert_eq!(events.last(), Some(&ModelStreamEvent::MessageStop));

        // 经由 agent-core ResponseAccumulator 收敛
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("ResponseAccumulator 推入事件失败");
        }
        let response = acc.finish().expect("ResponseAccumulator 收敛失败");
        assert_eq!(response.id.as_deref(), Some("resp_0199realshape"));
        assert_eq!(response.model.as_deref(), Some("o4-mini-2025-04-16"));
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.usage.input_tokens, 1800);
        assert_eq!(response.usage.output_tokens, 240);
        assert_eq!(response.usage.cache_read_tokens, Some(1200));
        assert_eq!(response.usage.cache_creation_tokens, None);
        assert_eq!(response.usage.reasoning_tokens, Some(150));
        assert_eq!(response.usage.total_tokens, Some(2040));

        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "先分析目录结构，再读取配置文件并列出状态。".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "gAAAAAB_enc_summary_01".into(),
                        item_id: Some("rs_01summary".into()),
                    }),
                },
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "gAAAAAB_enc_redacted_02".into(),
                        item_id: Some("rs_02redacted".into()),
                    },
                },
                ContentBlock::Text {
                    text: "我来检查工作区配置。".into(),
                },
                ContentBlock::ToolUse {
                    id: "call_01read".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "配置/设置.json" }),
                },
                ContentBlock::ToolUse {
                    id: "call_02noop".into(),
                    name: "get_status".into(),
                    input: json!({}),
                },
            ]
        );

        let serialized_resp = serde_json::to_string(&response).expect("序列化失败");
        assert!(!serialized_resp.contains('\u{FFFD}'));

        // 无损重编码为下一轮请求，并与夹具快照精确对比
        let followup = ModelRequest {
            model: "o4-mini-2025-04-16".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请检查工作区配置".into(),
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
                            tool_use_id: "call_01read".into(),
                            content: vec![
                                ToolResultContent::Text("{\"mode\":\"local\"}".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/png".into(),
                                    data: "AAAA".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "call_02noop".into(),
                            content: vec![
                                ToolResultContent::Text("服务未启动".into()),
                                ToolResultContent::Image(ImageSource::Url {
                                    url: "https://example.invalid/s.png".into(),
                                }),
                            ],
                            is_error: true,
                        },
                    ],
                },
            ],
            tools: vec![],
            max_tokens: None,
            temperature: None,
            stop_sequences: vec![],
            reasoning: Some(ReasoningConfig {
                effort: Some(ReasoningEffort::Medium),
                budget_tokens: None,
            }),
        };

        let actual_followup = encode_request(&followup, &OpenAiResponsesConfig::default())
            .expect("下一轮请求重编码应成功");
        let expected_followup: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/followup_request_expected.json"
        ))
        .expect("解析预期快照 JSON 失败");
        assert_eq!(actual_followup, expected_followup);
    }

    #[derive(Debug, Deserialize)]
    struct IncompleteCase {
        case: String,
        sse: String,
    }

    #[test]
    fn maps_completed_and_incomplete_stop_reasons_matrix() {
        let matrix: Vec<IncompleteCase> =
            serde_json::from_str(include_str!("../tests/fixtures/incomplete_matrix.json"))
                .expect("解析 incomplete 矩阵夹具失败");

        for entry in matrix {
            let events: Vec<ModelStreamEvent> = decode_in_chunks(entry.sse.as_bytes(), 5)
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .unwrap_or_else(|e| panic!("用例 {} 不应解码失败: {e}", entry.case));

            let mut acc = ResponseAccumulator::new();
            for ev in &events {
                acc.push(ev)
                    .unwrap_or_else(|e| panic!("用例 {} 推入失败: {e}", entry.case));
            }
            let resp = acc
                .finish()
                .unwrap_or_else(|e| panic!("用例 {} 收敛失败: {e}", entry.case));

            let expected = match entry.case.as_str() {
                "completed_end_turn" => StopReason::EndTurn,
                "incomplete_max_output_tokens" => StopReason::MaxTokens,
                "incomplete_content_filter" => StopReason::ContentFilter,
                "incomplete_other_reason" => StopReason::Other("turn_timeout".into()),
                "incomplete_missing_details" => StopReason::Other("incomplete".into()),
                other => panic!("未覆盖的矩阵用例: {other}"),
            };
            assert_eq!(resp.stop_reason, expected, "用例 {}", entry.case);

            if entry.case == "incomplete_max_output_tokens" {
                assert_eq!(resp.usage.reasoning_tokens, Some(300));
                assert_eq!(
                    resp.content,
                    vec![ContentBlock::Text {
                        text: "输出因长度被截断".into()
                    }]
                );
            }
        }
    }

    #[test]
    fn maps_failed_and_error_events_with_redaction() {
        let failed_raw = include_bytes!("../tests/fixtures/failed_stream.sse");
        let failed_items = decode_in_chunks(failed_raw, 7);
        let failed_err = failed_items
            .into_iter()
            .find_map(Result::err)
            .expect("response.failed 必须产出错误");
        match &failed_err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("rate_limit_exceeded"));
                assert!(*retryable);
                assert!(!message.contains("sk-proj-leak-probe-777888"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        let err_raw = include_bytes!("../tests/fixtures/error_event.sse");
        let err_items = decode_in_chunks(err_raw, 3);
        let err = err_items
            .into_iter()
            .find_map(Result::err)
            .expect("event: error 必须产出错误");
        match &err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("server_error"));
                assert!(*retryable);
                assert!(!message.contains("gw_secret_token_999"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        // 不可重试的 response.failed
        let fatal_sse = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_f2\",\"status\":\"failed\",\"error\":{\"code\":\"invalid_prompt\",\"message\":\"prompt invalid\"}}}\n\n",
        );
        let fatal_err = decode_in_chunks(fatal_sse.as_bytes(), 16)
            .into_iter()
            .find_map(Result::err)
            .expect("必须报错");
        assert!(matches!(
            fatal_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_prompt"
        ));

        // 非 JSON 的 event: error
        let plain_err_sse = "event: error\ndata: gateway failure Bearer secret_plain_tok\n\n";
        let plain_err = decode_in_chunks(plain_err_sse.as_bytes(), 8)
            .into_iter()
            .find_map(Result::err)
            .expect("纯文本 error 必须报错");
        match &plain_err {
            CoreError::Provider {
                message, retryable, ..
            } => {
                assert!(!retryable);
                assert!(!message.contains("secret_plain_tok"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // event: error 搭配非 "error" 顶层 type 且无嵌套 error 字段时，不得静默吞掉或误报为 stream_disconnected
        let typed_err_sse = concat!(
            "event: error\n",
            "data: {\"type\":\"invalid_request_error\",\"code\":\"invalid_api_key\",\"message\":\"rejected key gw-token-custom-alpha-42\"}\n\n",
        );
        let typed_err = decode_in_chunks_with_secret(
            typed_err_sse.as_bytes(),
            9,
            Some(SecretString::new("gw-token-custom-alpha-42")),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("event: error + 非 error type 必须报错");
        match &typed_err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("invalid_api_key"));
                assert!(!retryable);
                assert!(!message.contains("gw-token-custom-alpha-42"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider(invalid_api_key)，实际：{other:?}"),
        }

        // event: error 无 code 字段时回落使用非 "error" 的 type 判定重试语义
        let server_typed_err_sse = concat!(
            "event: error\n",
            "data: {\"type\":\"server_error\",\"message\":\"upstream gw-token-custom-alpha-42 busy\"}\n\n",
        );
        let server_typed_err = decode_in_chunks_with_secret(
            server_typed_err_sse.as_bytes(),
            11,
            Some(SecretString::new("gw-token-custom-alpha-42")),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("event: error + server_error 必须报错");
        match &server_typed_err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("server_error"));
                assert!(*retryable);
                assert!(!message.contains("gw-token-custom-alpha-42"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider(server_error)，实际：{other:?}"),
        }

        // response.failed 回显无前缀自定义网关令牌时经 active_secret 精确擦除
        let custom_failed_sse = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_custom_fail\",\"status\":\"failed\",\"error\":{\"code\":\"authentication_error\",\"message\":\"rejected custom token gw-token-custom-alpha-42\"}}}\n\n",
        );
        let custom_failed_err = decode_in_chunks_with_secret(
            custom_failed_sse.as_bytes(),
            7,
            Some(SecretString::new("gw-token-custom-alpha-42")),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("response.failed 必须报错");
        match &custom_failed_err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("authentication_error"));
                assert!(!retryable);
                assert!(!message.contains("gw-token-custom-alpha-42"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider(authentication_error)，实际：{other:?}"),
        }

        // EOF 无尾空行的纯文本 event: error 同样应用精确脱敏
        let eof_plain_err = "event: error\ndata: denied gw-token-custom-alpha-42";
        let eof_err = decode_in_chunks_with_secret(
            eof_plain_err.as_bytes(),
            5,
            Some(SecretString::new("gw-token-custom-alpha-42")),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("EOF 纯文本 error 必须报错");
        assert!(!format!("{eof_err}").contains("gw-token-custom-alpha-42"));
        assert!(format!("{eof_err}").contains("[REDACTED]"));
    }

    #[test]
    fn handles_reasoning_edge_cases_multiple_parts_unknown_items_and_duplicate_created() {
        let sse = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_edge\",\"model\":\"o4-mini\",\"status\":\"in_progress\"}}\n\n",
            // 重复 response.created 不应再次发 MessageStart
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_edge\",\"model\":\"o4-mini\",\"status\":\"in_progress\"}}\n\n",
            // 未知 item 类型应安全忽略
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_0\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_0\",\"type\":\"web_search_call\",\"status\":\"completed\"}}\n\n",
            // 空 reasoning item（无 summary 且无 encrypted_content）：不发出空块
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"rs_empty\",\"type\":\"reasoning\",\"summary\":[],\"encrypted_content\":null}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"rs_empty\",\"type\":\"reasoning\",\"summary\":[],\"encrypted_content\":null}}\n\n",
            // 多段 summary_index 且无 encrypted_content 仅有 item_id（store: true 场景）
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"id\":\"rs_multi\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":2,\"summary_index\":0,\"delta\":\"第一段\"}\n\n",
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":2,\"summary_index\":1,\"delta\":\"第二段\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":2,\"item\":{\"id\":\"rs_multi\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"第一段\"},{\"type\":\"summary_text\",\"text\":\"第二段\"}],\"encrypted_content\":null}}\n\n",
            // 无 delta 仅在 output_item.done 给出 summary 的兜底
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":3,\"item\":{\"id\":\"rs_done_only\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":3,\"item\":{\"id\":\"rs_done_only\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"兜底摘要\"}],\"encrypted_content\":\"enc_done_only\"}}\n\n",
            // message 内多个 content_part（content_index 0 与 1）分配独立递增 index
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":4,\"item\":{\"id\":\"msg_m\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            "event: response.content_part.added\n",
            "data: {\"type\":\"response.content_part.added\",\"output_index\":4,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":4,\"content_index\":0,\"delta\":\"甲\"}\n\n",
            "event: response.content_part.done\n",
            "data: {\"type\":\"response.content_part.done\",\"output_index\":4,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"甲\"}}\n\n",
            "event: response.content_part.added\n",
            "data: {\"type\":\"response.content_part.added\",\"output_index\":4,\"content_index\":1,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":4,\"content_index\":1,\"delta\":\"乙\"}\n\n",
            "event: response.content_part.done\n",
            "data: {\"type\":\"response.content_part.done\",\"output_index\":4,\"content_index\":1,\"part\":{\"type\":\"output_text\",\"text\":\"乙\"}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":4,\"item\":{\"id\":\"msg_m\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"甲\"},{\"type\":\"output_text\",\"text\":\"乙\"}]}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_edge\",\"model\":\"o4-mini\",\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
            "data: [DONE]\n\n",
        );

        let events: Vec<ModelStreamEvent> = decode_in_chunks(sse.as_bytes(), 11)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("边界场景不应报错");

        assert_eq!(
            events
                .iter()
                .filter(|ev| matches!(ev, ModelStreamEvent::MessageStart { .. }))
                .count(),
            1
        );

        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(resp.stop_reason, StopReason::EndTurn);
        assert_eq!(
            resp.content,
            vec![
                ContentBlock::Thinking {
                    text: "第一段\n第二段".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: String::new(),
                        item_id: Some("rs_multi".into()),
                    }),
                },
                ContentBlock::Thinking {
                    text: "兜底摘要".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_done_only".into(),
                        item_id: Some("rs_done_only".into()),
                    }),
                },
                ContentBlock::Text { text: "甲".into() },
                ContentBlock::Text { text: "乙".into() },
            ]
        );
    }

    #[test]
    fn reports_retryable_disconnect_on_premature_eof_and_classifies_malformed_frames() {
        // 1. 收到首包增量后未收到终止事件直接 EOF
        let premature = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_drop\",\"model\":\"o4-mini\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_d\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            "event: response.content_part.added\n",
            "data: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"半截\"}\n\n",
        );
        let err = decode_in_chunks(premature.as_bytes(), 13)
            .into_iter()
            .find_map(Result::err)
            .expect("提前 EOF 必须报错");
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));

        // 2. 在半个中文 UTF-8 字符处突然断连 EOF -> 应归类为 stream_disconnected 而非 invalid_utf8
        let full_line = "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"中文";
        let truncated_utf8 = &full_line.as_bytes()[..full_line.len() - 1];
        let mut combined = premature.as_bytes().to_vec();
        combined.extend_from_slice(truncated_utf8);
        let trunc_err = decode_in_chunks(&combined, 9)
            .into_iter()
            .find_map(Result::err)
            .expect("半截 UTF-8 EOF 必须报断流错");
        assert!(matches!(
            trunc_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));

        // 3. 完整行内含非法 UTF-8 字节 -> invalid_utf8 (retryable: false)
        let bad_utf8 = b"data: \xFF\xFE\n\n";
        let bad_utf8_err = decode_in_chunks(bad_utf8, 16)
            .into_iter()
            .find_map(Result::err)
            .expect("行内非法 UTF-8 必须报错");
        assert!(matches!(
            bad_utf8_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_utf8"
        ));

        // 4. 完整帧内畸形 JSON -> invalid_sse_json (retryable: false)
        let bad_json = b"event: response.created\ndata: {not-valid-json\n\n";
        let bad_json_err = decode_in_chunks(bad_json, 16)
            .into_iter()
            .find_map(Result::err)
            .expect("畸形 JSON 必须报错");
        assert!(matches!(
            bad_json_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_sse_json"
        ));

        // 5. 思考中途被 response.incomplete 截断（未发 output_item.done）也能自动闭合所有块
        let incomplete_thinking = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_it\",\"model\":\"o4-mini\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_cut\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
            "event: response.reasoning_summary_text.delta\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"summary_index\":0,\"delta\":\"思考中途截断\"}\n\n",
            "event: response.incomplete\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_it\",\"model\":\"o4-mini\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":50,\"output_tokens\":100}}}\n\n",
        );
        let events: Vec<ModelStreamEvent> = decode_in_chunks(incomplete_thinking.as_bytes(), 7)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("思考中途 incomplete 不应解码失败");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入失败");
        }
        let resp = acc
            .finish()
            .expect("未发 output_item.done 也应正常闭合收敛");
        assert_eq!(resp.stop_reason, StopReason::MaxTokens);
        assert_eq!(
            resp.content,
            vec![ContentBlock::Thinking {
                text: "思考中途截断".into(),
                opaque: None,
            }]
        );

        // 6. 无 delta 仅在 function_call_arguments.done 给出参数，且后续 output_item.done 不重复发
        let done_only_args = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_fc\",\"model\":\"o4-mini\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_d1\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
            "event: response.function_call_arguments.done\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":0,\"arguments\":\"{\\\"k\\\":1}\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_d1\",\"name\":\"lookup\",\"arguments\":\"{\\\"k\\\":1}\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_fc\",\"model\":\"o4-mini\",\"status\":\"completed\"}}\n\n",
        );
        let fc_events: Vec<ModelStreamEvent> = decode_in_chunks(done_only_args.as_bytes(), 16)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("done-only 参数不应失败");
        let mut fc_acc = ResponseAccumulator::new();
        for ev in &fc_events {
            fc_acc.push(ev).expect("推入失败");
        }
        let fc_resp = fc_acc.finish().expect("收敛失败");
        assert_eq!(fc_resp.stop_reason, StopReason::ToolUse);
        assert_eq!(
            fc_resp.content,
            vec![ContentBlock::ToolUse {
                id: "call_d1".into(),
                name: "lookup".into(),
                input: json!({ "k": 1 }),
            }]
        );
    }
}
