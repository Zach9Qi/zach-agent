//! OpenAI Chat Completions SSE 字节流解析与事件状态机。

use std::collections::{BTreeMap, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, StopReason, StreamBlockDelta, StreamBlockKind,
};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::{is_retryable_status, redact_tokens};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Default)]
struct ToolBlockState {
    ir_index: Option<u32>,
    id: String,
    name: String,
    pending_args: String,
}

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    raw_buf: Vec<u8>,
    read_pos: usize,
    event_type: Option<String>,
    data_buf: String,
    has_data: bool,
    started_message: bool,
    next_block_index: u32,
    thinking_block: Option<u32>,
    text_block: Option<u32>,
    tool_blocks: BTreeMap<u32, ToolBlockState>,
    open_blocks: Vec<u32>,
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

    /// 推入任意边界切分的原始字节块，按 `\n` 切行确保多字节 UTF-8 与 `\r\n` 无损解码。
    pub(crate) fn push_bytes(
        &mut self,
        chunk: &[u8],
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.errored || self.seen_done || chunk.is_empty() {
            return;
        }
        self.raw_buf.extend_from_slice(chunk);

        while !self.errored && !self.seen_done {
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
    ///
    /// 若 `Connection: close` 响应在半个多字节 UTF-8 字符或半截 JSON 行处被切断，
    /// 在尚未收到 `[DONE]` 时统一归类为可重试断流（`stream_disconnected`），而非协议畸形。
    pub(crate) fn finish_eof(&mut self, out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>) {
        if self.errored || self.seen_done {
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
        if !self.errored && !self.seen_done && self.has_data {
            let event_name = self.event_type.take();
            let data = std::mem::take(&mut self.data_buf);
            self.has_data = false;
            let trimmed = data.trim();
            if trimmed == "[DONE]" {
                self.finish_done(out);
            } else if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
                    self.push_embedded_error(err_val, out);
                } else if event_name.as_deref() == Some("error") {
                    self.push_embedded_error(&value, out);
                }
            }
        }
        if !self.errored && !self.seen_done {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("stream_disconnected".into()),
                message: "OpenAI Chat Completions SSE 流在收到 [DONE] 前中断".into(),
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

    fn process_line_bytes(
        &mut self,
        line_bytes: &[u8],
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            self.errored = true;
            out.push_back(Err(CoreError::Provider {
                code: Some("invalid_utf8".into()),
                message: "OpenAI Chat Completions SSE 帧包含非法 UTF-8 字节".into(),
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

        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                self.errored = true;
                if event_name.as_deref() == Some("error") {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("stream_error".into()),
                        message: redact_tokens(trimmed),
                        retryable: false,
                        status_code: None,
                    }));
                } else {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("invalid_sse_json".into()),
                        message: format!("解析 OpenAI Chat Completions SSE JSON 负载失败: {err}"),
                        retryable: false,
                        status_code: None,
                    }));
                }
                return;
            }
        };

        if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
            self.push_embedded_error(err_val, out);
            return;
        }
        if event_name.as_deref() == Some("error") {
            self.push_embedded_error(&value, out);
            return;
        }

        let payload: ChunkPayload = match serde_json::from_value(value) {
            Ok(p) => p,
            Err(err) => {
                self.errored = true;
                out.push_back(Err(CoreError::Provider {
                    code: Some("invalid_sse_event".into()),
                    message: format!("解析 OpenAI Chat Completions SSE 分片结构失败: {err}"),
                    retryable: false,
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
            if let Some(delta) = choice.delta {
                self.handle_delta(delta, out);
            }
            if let Some(reason) = choice.finish_reason.as_deref().filter(|s| !s.is_empty()) {
                stop_reason = Some(map_finish_reason(reason));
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
                retryable: false,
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
        self.seen_done = true;
        out.push_back(Ok(ModelStreamEvent::MessageStop));
    }

    fn push_embedded_error(
        &mut self,
        err_val: &Value,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        let (code, kind, raw_msg, status_code) = match err_val {
            Value::Object(map) => {
                let code = map.get("code").and_then(value_to_code_string);
                let kind = map
                    .get("type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let msg = map
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| "上游 SSE 返回错误事件".into());
                let status = map
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|s| u16::try_from(s).ok());
                (code, kind, msg, status)
            }
            Value::String(s) if !s.trim().is_empty() => (None, None, s.clone(), None),
            _ => (None, None, "上游 SSE 返回错误事件".into(), None),
        };

        let retryable = status_code.is_some_and(is_retryable_status)
            || is_retryable_error_code(code.as_deref())
            || is_retryable_error_code(kind.as_deref());

        out.push_back(Err(CoreError::Provider {
            code: code.or(kind),
            message: redact_tokens(&raw_msg),
            retryable,
            status_code,
        }));
    }
}

fn value_to_code_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn normalize_usage(usage: WireUsage) -> Option<PartialUsage> {
    let cache_read_tokens = usage.prompt_tokens_details.and_then(|d| d.cached_tokens);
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

fn map_finish_reason(wire: &str) -> StopReason {
    match wire {
        "stop" => StopReason::EndTurn,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        "content_filter" => StopReason::ContentFilter,
        other => StopReason::Other(other.to_owned()),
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
        PartialUsage, ResponseAccumulator, Role, StopReason, StreamBlockDelta, StreamBlockKind,
        ToolResultContent,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::SseDecoder;
    use crate::OpenAiChatConfig;
    use crate::encode::encode_request;

    fn decode_in_chunks(raw: &[u8], chunk_size: usize) -> Vec<Result<ModelStreamEvent, CoreError>> {
        let mut decoder = SseDecoder::new();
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

    #[test]
    fn decodes_real_shape_fixture_byte_by_byte_with_crlf_and_roundtrips_followup_request() {
        let fixture = include_str!("../tests/fixtures/reasoning_multi_tool_stream.sse");
        let crlf_bytes = fixture.replace('\n', "\r\n").into_bytes();

        // 按 1 字节 1 片喂入，确保多字节中文 UTF-8 与 \r\n 跨任意分片无损。
        let items = decode_in_chunks(&crlf_bytes, 1);
        let events: Vec<ModelStreamEvent> = items
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法真实形状 fixture 不应报错");

        match &events[0] {
            ModelStreamEvent::MessageStart {
                response_id,
                model,
                usage,
            } => {
                assert_eq!(response_id.as_deref(), Some("chatcmpl-0199realshape"));
                assert_eq!(model.as_deref(), Some("gpt-4o-2024-11-20"));
                assert_eq!(*usage, None);
            }
            other => panic!("预期首事件为 MessageStart，实际：{other:?}"),
        }

        // 验证合成的 IR 块 index 严格递增且互不冲突：Thinking(0), Text(1), Tool0(2), Tool1(3)
        let starts: Vec<(u32, &StreamBlockKind)> = events
            .iter()
            .filter_map(|ev| match ev {
                ModelStreamEvent::BlockStart { index, kind } => Some((*index, kind)),
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), 4);
        assert_eq!(starts[0], (0, &StreamBlockKind::Thinking));
        assert_eq!(starts[1], (1, &StreamBlockKind::Text));
        assert_eq!(
            starts[2],
            (
                2,
                &StreamBlockKind::ToolUse {
                    id: "call_01read".into(),
                    name: "read_file".into(),
                }
            )
        );
        assert_eq!(
            starts[3],
            (
                3,
                &StreamBlockKind::ToolUse {
                    id: "call_02noop".into(),
                    name: "get_status".into(),
                }
            )
        );

        // Chat Completions 兼容网关的 reasoning_content 严禁产出 ThinkingOpaque
        assert!(
            !events.iter().any(|ev| matches!(
                ev,
                ModelStreamEvent::BlockDelta {
                    delta: StreamBlockDelta::ThinkingOpaque(_),
                    ..
                }
            )),
            "reasoning_content 不得发出 ThinkingOpaque"
        );

        // 验证倒数第二块 finish_reason 与末块 usage 稀疏分离，互不冲刷
        let message_deltas: Vec<_> = events
            .iter()
            .filter_map(|ev| match ev {
                ModelStreamEvent::MessageDelta { stop_reason, usage } => {
                    Some((stop_reason.clone(), *usage))
                }
                _ => None,
            })
            .collect();
        assert_eq!(message_deltas.len(), 2);
        assert_eq!(message_deltas[0], (Some(StopReason::ToolUse), None));
        assert_eq!(
            message_deltas[1],
            (
                None,
                Some(PartialUsage {
                    input_tokens: Some(1500),
                    output_tokens: Some(96),
                    cache_read_tokens: Some(1000),
                    cache_creation_tokens: None,
                    reasoning_tokens: Some(42),
                    total_tokens: Some(1596),
                })
            )
        );

        // 验证 [DONE] 触发时按序闭合全部未闭合块，再发出 MessageStop
        let tail = &events[events.len() - 5..];
        assert_eq!(
            tail,
            &[
                ModelStreamEvent::BlockStop { index: 0 },
                ModelStreamEvent::BlockStop { index: 1 },
                ModelStreamEvent::BlockStop { index: 2 },
                ModelStreamEvent::BlockStop { index: 3 },
                ModelStreamEvent::MessageStop,
            ]
        );

        // 经由 agent-core ResponseAccumulator 收敛
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("ResponseAccumulator 推入事件失败");
        }
        let response = acc.finish().expect("ResponseAccumulator 收敛失败");
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.usage.input_tokens, 1500);
        assert_eq!(response.usage.output_tokens, 96);
        assert_eq!(response.usage.cache_read_tokens, Some(1000));
        assert_eq!(response.usage.cache_creation_tokens, None);
        assert_eq!(response.usage.reasoning_tokens, Some(42));
        assert_eq!(response.usage.total_tokens, Some(1596));
        assert_eq!(
            response.content,
            vec![
                ContentBlock::Thinking {
                    text: "先分析目录结构，再读取配置文件并列出状态。".into(),
                    opaque: None,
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

        let serialized_resp = serde_json::to_string(&response).expect("序列化响应失败");
        assert!(
            !serialized_resp.contains('\u{FFFD}'),
            "多字节中文解码出现替换字符 U+FFFD：{serialized_resp}"
        );

        // 将收敛结果作为 Assistant 消息拼装多模态 ToolResult 重编码往返，并与预期 fixture 对比
        let followup = ModelRequest {
            model: "gpt-4o-2024-11-20".into(),
            system: Some("你是桌面开发助手".into()),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请检查配置与截图".into(),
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
                                ToolResultContent::Text("读取成功：主题=dark".into()),
                                ToolResultContent::Image(ImageSource::Base64 {
                                    media_type: "image/png".into(),
                                    data: "iVBORw0KGgo=".into(),
                                }),
                                ToolResultContent::Image(ImageSource::Url {
                                    url: "https://example.invalid/s.png".into(),
                                }),
                            ],
                            is_error: false,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: "call_02noop".into(),
                            content: vec![ToolResultContent::Text("文件无读取权限".into())],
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

        let encoded =
            encode_request(&followup, &OpenAiChatConfig::default()).expect("往返重编码失败");
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/followup_request_expected.json"
        ))
        .expect("解析 expected fixture 失败");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn maps_all_finish_reasons_and_unknown_other_from_fixture() {
        #[derive(Deserialize)]
        struct Case {
            wire_reason: String,
            sse: String,
        }

        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/fixtures/finish_reasons_matrix.json"))
                .expect("解析 finish_reasons_matrix.json 失败");
        assert_eq!(cases.len(), 6);

        for case in cases {
            let events: Vec<ModelStreamEvent> = decode_in_chunks(case.sse.as_bytes(), 7)
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .expect("合法 finish_reason 夹具解码失败");
            let mut acc = ResponseAccumulator::new();
            for ev in &events {
                acc.push(ev).expect("推入事件失败");
            }
            let response = acc.finish().expect("收敛失败");
            let expected = match case.wire_reason.as_str() {
                "stop" => StopReason::EndTurn,
                "tool_calls" | "function_call" => StopReason::ToolUse,
                "length" => StopReason::MaxTokens,
                "content_filter" => StopReason::ContentFilter,
                other => StopReason::Other(other.to_owned()),
            };
            assert_eq!(response.stop_reason, expected, "wire={}", case.wire_reason);
        }
    }

    #[test]
    fn handles_sse_embedded_error_multiline_data_null_error_and_truncated_eof() {
        // 1. SSE 内嵌 error 映射且脱敏密钥
        let err_fixture = include_str!("../tests/fixtures/stream_error.sse");
        let items = decode_in_chunks(err_fixture.as_bytes(), 11);
        let err = items
            .into_iter()
            .find_map(Result::err)
            .expect("SSE 内嵌 error 必须映射为 Err");
        match &err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("rate_limit_exceeded"));
                assert!(retryable);
                assert_eq!(*status_code, None);
                assert!(
                    !message.contains("sk-proj-leak-probe-777888"),
                    "SSE 错误消息未脱敏：{message}"
                );
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        // 2. 多行 data: 拼接 JSON + `"error": null` 不误判为错误
        let multiline_sse = concat!(
            ": comment heartbeat\n",
            "data: {\n",
            "data:   \"id\": \"chatcmpl-ml\",\n",
            "data:   \"model\": \"gpt-4o\",\n",
            "data:   \"error\": null,\n",
            "data:   \"choices\": [{\"index\": 0, \"delta\": {\"content\": \"多行正常\"}, \"finish_reason\": \"stop\"}]\n",
            "data: }\n",
            "\n",
            "data: [DONE]\n\n",
        );
        let events: Vec<ModelStreamEvent> = decode_in_chunks(multiline_sse.as_bytes(), 5)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("多行合法 JSON 与 error: null 不应报错");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(
            resp.content,
            vec![ContentBlock::Text {
                text: "多行正常".into()
            }]
        );

        // 3. 缺失 [DONE] 提前 EOF 返回可重试断流错误
        let truncated_sse = "data: {\"id\":\"chatcmpl-trunc\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"半截\"},\"finish_reason\":null}]}\n\n";
        let trunc_err = decode_in_chunks(truncated_sse.as_bytes(), 13)
            .into_iter()
            .find_map(Result::err)
            .expect("缺失 [DONE] 必须返回错误");
        assert!(matches!(
            trunc_err,
            CoreError::Provider {
                retryable: true,
                ..
            }
        ));

        // 4. 非法 UTF-8 与非法 JSON 返回不可重试错误
        let invalid_utf8 = b"data: \xFF\xFE\n\n";
        let utf8_err = decode_in_chunks(invalid_utf8, 3)
            .into_iter()
            .find_map(Result::err)
            .expect("非法 UTF-8 必须报错");
        assert!(matches!(
            utf8_err,
            CoreError::Provider {
                retryable: false,
                ..
            }
        ));

        let invalid_json = b"data: {not-valid-json}\n\n";
        let json_err = decode_in_chunks(invalid_json, 4)
            .into_iter()
            .find_map(Result::err)
            .expect("非法 JSON 必须报错");
        assert!(matches!(
            json_err,
            CoreError::Provider {
                retryable: false,
                ..
            }
        ));
    }

    #[test]
    fn handles_incomplete_tool_calls_duplicate_id_echo_and_reused_upstream_index() {
        // 1. 残缺 tool_calls（缺 id 或 function.name）在 [DONE] 时报错，不静默产出残缺工具调用
        let incomplete_tool = concat!(
            "data: {\"id\":\"chatcmpl-badtc\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: [DONE]",
        );
        let err = decode_in_chunks(incomplete_tool.as_bytes(), 17)
            .into_iter()
            .find_map(Result::err)
            .expect("缺少 id 与 name 的工具分片必须报错");
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            } if c == "invalid_sse_event"
        ));

        // 2. 同 index 重复回显相同 id 继续追加参数；同 index 换新 id 时另开新 IR 块；支持无尾随空行的 [DONE]
        let reused_index = concat!(
            "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"tool_a\",\"arguments\":\"{\\\"k\\\":\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"tool_a\",\"arguments\":\"1}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_2\",\"type\":\"function\",\"function\":{\"name\":\"tool_b\",\"arguments\":\"{\\\"m\\\":2}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]",
        );
        let events: Vec<ModelStreamEvent> = decode_in_chunks(reused_index.as_bytes(), 9)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法复用 index 夹具应正常解码");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入事件失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(
            resp.content,
            vec![
                ContentBlock::ToolUse {
                    id: "call_1".into(),
                    name: "tool_a".into(),
                    input: json!({ "k": 1 }),
                },
                ContentBlock::ToolUse {
                    id: "call_2".into(),
                    name: "tool_b".into(),
                    input: json!({ "m": 2 }),
                },
            ]
        );
    }

    #[test]
    fn tolerates_null_choices_and_indices_and_classifies_mid_line_eof_as_disconnected() {
        // 1. 兼容网关发出 `"choices": null` 带 usage，以及 choice/tool_call `index: null`
        let null_fields_sse = concat!(
            "data: {\"id\":\"chatcmpl-null\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":null,\"delta\":{\"content\":\"正常文本\",\"tool_calls\":[{\"index\":null,\"id\":\"call_null\",\"type\":\"function\",\"function\":{\"name\":\"ping\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"chatcmpl-null\",\"model\":\"gpt-4o\",\"choices\":null,\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20,\"total_tokens\":120}}\n\n",
            "data: [DONE]\n\n",
        );
        let events: Vec<ModelStreamEvent> = decode_in_chunks(null_fields_sse.as_bytes(), 13)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("choices: null 与 index: null 不应导致解码失败");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入事件失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(resp.stop_reason, StopReason::ToolUse);
        assert_eq!(resp.usage.input_tokens, 100);
        assert_eq!(resp.usage.output_tokens, 20);
        assert_eq!(resp.usage.total_tokens, Some(120));
        assert_eq!(
            resp.content,
            vec![
                ContentBlock::Text {
                    text: "正常文本".into(),
                },
                ContentBlock::ToolUse {
                    id: "call_null".into(),
                    name: "ping".into(),
                    input: json!({}),
                },
            ]
        );

        // 2. 半截 JSON 无换行处断流（EOF）必须归类为可重试 stream_disconnected
        let cut_mid_json = b"data: {\"id\":\"chatcmpl-cut\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello";
        let cut_json_err = decode_in_chunks(cut_mid_json, 19)
            .into_iter()
            .find_map(Result::err)
            .expect("半截 JSON EOF 必须报错");
        assert!(matches!(
            cut_json_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));

        // 3. 半个多字节 UTF-8 中文字符处断流（EOF）必须归类为可重试 stream_disconnected
        let mut cut_mid_utf8 =
            b"data: {\"id\":\"chatcmpl-utf8\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\""
                .to_vec();
        // '中' 的 UTF-8 为 [0xE4, 0xB8, 0xAD]，仅写入前 2 字节模拟 TCP 行中切断
        cut_mid_utf8.extend_from_slice(&[0xE4, 0xB8]);
        let cut_utf8_err = decode_in_chunks(&cut_mid_utf8, 11)
            .into_iter()
            .find_map(Result::err)
            .expect("半个 UTF-8 字符 EOF 必须报错");
        assert!(matches!(
            cut_utf8_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));
    }
}
