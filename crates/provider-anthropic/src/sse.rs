//! Anthropic Messages SSE 字节流解析与事件状态机。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque, SecretString,
    StopReason, StreamBlockDelta, StreamBlockKind,
};
use provider_common::{
    SseEventDecoder, SseFrame, SseLineFramer, invalid_sse_json_error, invalid_utf8_error,
    redact_message, stream_disconnected_error,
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

#[derive(Debug, Deserialize)]
struct ErrorEventPayload {
    error: WireErrorBody,
}

#[derive(Debug, Deserialize)]
struct WireErrorBody {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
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

        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                if at_eof {
                    if event_name.as_deref() == Some("error") && !trimmed.starts_with('{') {
                        self.errored = true;
                        out.push_back(Err(CoreError::Provider {
                            code: Some("stream_error".into()),
                            message: redact_message(trimmed, active_secret),
                            retryable: false,
                            status_code: None,
                        }));
                    }
                    // EOF 尾部半截 JSON 帧交由 finish_eof 统一归类为可重试 stream_disconnected。
                    return;
                }
                self.errored = true;
                if event_name.as_deref() == Some("error") {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("stream_error".into()),
                        message: redact_message(trimmed, active_secret),
                        retryable: false,
                        status_code: None,
                    }));
                } else {
                    out.push_back(Err(invalid_sse_json_error("Anthropic", &err)));
                }
                return;
            }
        };

        let kind = value
            .get("type")
            .and_then(Value::as_str)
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
                self.errored = true;
                let parsed = serde_json::from_value::<ErrorEventPayload>(value).ok();
                let code = parsed.as_ref().and_then(|p| p.error.kind.clone());
                let raw_msg = parsed
                    .and_then(|p| p.error.message)
                    .unwrap_or_else(|| "上游 SSE 返回错误事件".into());
                let retryable = is_retryable_error_type(code.as_deref());
                out.push_back(Err(CoreError::Provider {
                    code,
                    message: redact_message(&raw_msg, active_secret),
                    retryable,
                    status_code: None,
                }));
            }
            _ => {}
        }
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
        "model_context_window_exceeded" => StopReason::ContextWindowExceeded,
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
mod tests {
    use std::collections::VecDeque;

    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent,
        PartialUsage, ProtocolKind, ReasoningOpaque, ResponseAccumulator, Role, SecretString,
        StopReason, StreamBlockDelta, ToolResultContent,
    };
    use provider_common::SseEventDecoder;
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::SseDecoder;
    use crate::encode::encode_request;

    fn decode_in_chunks_with_secret(
        raw: &[u8],
        chunk_size: usize,
        secret: Option<SecretString>,
    ) -> Vec<Result<ModelStreamEvent, CoreError>> {
        let mut decoder = SseDecoder::new();
        let mut queue = VecDeque::new();
        let mut items = Vec::new();
        for chunk in raw.chunks(chunk_size) {
            decoder.push_bytes(chunk, secret.as_ref(), &mut queue);
            while let Some(item) = queue.pop_front() {
                items.push(item);
            }
        }
        decoder.finish_eof(secret.as_ref(), &mut queue);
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
        let fixture = include_str!("../tests/fixtures/thinking_tool_use_stream.sse");
        let crlf_bytes = fixture.replace('\n', "\r\n").into_bytes();

        // 按 1 字节 1 片喂入，确保多字节中文 UTF-8 与 \r\n 跨任意分片无损且不产生 U+FFFD。
        let items = decode_in_chunks(&crlf_bytes, 1);
        let events: Vec<ModelStreamEvent> = items
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法真实形状 fixture 不应报错");

        // 校验 message_start 归一化总输入 = 320 + 180 + 1000 = 1500
        match &events[0] {
            ModelStreamEvent::MessageStart {
                response_id,
                model,
                usage: Some(u),
            } => {
                assert_eq!(response_id.as_deref(), Some("msg_0199realshape"));
                assert_eq!(model.as_deref(), Some("claude-sonnet-4-5-20250929"));
                assert_eq!(
                    *u,
                    PartialUsage {
                        input_tokens: Some(1500),
                        output_tokens: Some(2),
                        cache_read_tokens: Some(1000),
                        cache_creation_tokens: Some(180),
                        reasoning_tokens: None,
                        total_tokens: None,
                    }
                );
            }
            other => panic!("预期首事件为 MessageStart，实际：{other:?}"),
        }

        // 校验两段 signature_delta 在 BlockStop(0) 前合并成单个 ThinkingOpaque
        let stop_zero_pos = events
            .iter()
            .position(|e| matches!(e, ModelStreamEvent::BlockStop { index: 0 }))
            .expect("必须存在 BlockStop(0)");
        assert_eq!(
            events[stop_zero_pos - 1],
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "EqQBCgIYAhIM9876543210abcdef==".into(),
                    item_id: None,
                }),
            }
        );

        // 校验 message_delta 中未重发的输入与缓存字段恒为 None，避免冲刷 message_start 用量
        let message_delta = events
            .iter()
            .find(|e| matches!(e, ModelStreamEvent::MessageDelta { .. }))
            .expect("必须存在 MessageDelta");
        match message_delta {
            ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::ToolUse),
                usage: Some(u),
            } => {
                assert_eq!(u.input_tokens, None);
                assert_eq!(u.cache_read_tokens, None);
                assert_eq!(u.cache_creation_tokens, None);
                assert_eq!(u.output_tokens, Some(96));
            }
            other => panic!("预期仅含 output_tokens 的 MessageDelta，实际：{other:?}"),
        }

        // 通过 agent-core ResponseAccumulator 收敛并断言中文无损（无 U+FFFD）
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("ResponseAccumulator 推入事件失败");
        }
        let response = acc.finish().expect("ResponseAccumulator 收敛失败");
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(response.usage.input_tokens, 1500);
        assert_eq!(response.usage.output_tokens, 96);
        assert_eq!(response.usage.cache_read_tokens, Some(1000));
        assert_eq!(response.usage.cache_creation_tokens, Some(180));

        let serialized_resp = serde_json::to_string(&response).expect("序列化响应失败");
        assert!(
            !serialized_resp.contains('\u{FFFD}'),
            "多字节中文解码出现替换字符 U+FFFD：{serialized_resp}"
        );

        // 拼装为 Assistant Message + 多模态 ToolResult 重新编码，与预期 fixture 精确对比往返
        let followup = ModelRequest {
            model: "claude-sonnet-4-5-20250929".into(),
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
                            tool_use_id: "toolu_01A09q90qw90lq917835lq9".into(),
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
                            tool_use_id: "toolu_02_err".into(),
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

        let encoded = encode_request(&followup).expect("往返重编码失败");
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/multimodal_followup_expected.json"
        ))
        .expect("解析 expected fixture 失败");
        assert_eq!(encoded, expected);
    }

    #[test]
    fn maps_all_seven_stop_reasons_and_unknown_other_from_fixture() {
        #[derive(Deserialize)]
        struct Case {
            wire_reason: String,
            sse: String,
        }

        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/fixtures/stop_reasons_matrix.json"))
                .expect("解析 stop_reasons_matrix.json 失败");
        assert_eq!(cases.len(), 8);

        for case in cases {
            let events: Vec<ModelStreamEvent> = decode_in_chunks(case.sse.as_bytes(), 7)
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .expect("合法 stop_reason 夹具解码失败");
            let mut acc = ResponseAccumulator::new();
            for ev in &events {
                acc.push(ev).expect("推入事件失败");
            }
            let response = acc.finish().expect("收敛失败");
            let expected = match case.wire_reason.as_str() {
                "end_turn" => StopReason::EndTurn,
                "tool_use" => StopReason::ToolUse,
                "max_tokens" => StopReason::MaxTokens,
                "stop_sequence" => StopReason::StopSequence,
                "refusal" => StopReason::ContentFilter,
                "pause_turn" => StopReason::PauseTurn,
                "model_context_window_exceeded" => StopReason::ContextWindowExceeded,
                other => StopReason::Other(other.to_owned()),
            };
            assert_eq!(response.stop_reason, expected, "wire={}", case.wire_reason);
        }
    }

    #[test]
    fn maps_sse_error_event_and_supports_multiline_data_and_truncated_eof() {
        let err_fixture = include_str!("../tests/fixtures/stream_error.sse");
        let items = decode_in_chunks(err_fixture.as_bytes(), 11);
        let err = items
            .into_iter()
            .find_map(Result::err)
            .expect("SSE event: error 必须映射为 Err");
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("overloaded_error"));
                assert!(message.contains("Overloaded"));
                assert!(retryable);
                assert_eq!(status_code, None);
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }

        // 多行 data: 拼接合法 JSON
        let multiline_sse = concat!(
            ": keep-alive comment\n",
            "event: message_start\n",
            "data: {\n",
            "data:   \"type\": \"message_start\",\n",
            "data:   \"message\": {\"id\": \"msg_ml\", \"model\": \"claude-sonnet-4-5\", \"usage\": {\"input_tokens\": 12, \"output_tokens\": 1}}\n",
            "data: }\n",
            "\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n",
            "\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n",
            "\n",
        );
        let ml_events: Vec<ModelStreamEvent> = decode_in_chunks(multiline_sse.as_bytes(), 5)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("多行 data: 必须解析成功");
        assert_eq!(ml_events.len(), 3);

        // 半路断流（未收到 message_stop）在 EOF 必须报错
        let truncated = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_cut\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n",
            "\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
            "\n",
        );
        let cut_err = decode_in_chunks(truncated.as_bytes(), 9)
            .into_iter()
            .find_map(Result::err)
            .expect("缺少 message_stop 的截断流必须在 EOF 报错");
        assert!(matches!(
            cut_err,
            CoreError::Provider {
                retryable: true,
                status_code: None,
                ..
            }
        ));

        // 测试空工具入参（无 input_json_delta）经 ResponseAccumulator 归一为 {}
        let zero_arg_tool_sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_z\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_z\",\"name\":\"pwd\",\"input\":{}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":4}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let mut acc = ResponseAccumulator::new();
        for ev in decode_in_chunks(zero_arg_tool_sse.as_bytes(), 13) {
            acc.push(&ev.expect("解码失败")).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(
            resp.content,
            vec![ContentBlock::ToolUse {
                id: "toolu_z".into(),
                name: "pwd".into(),
                input: json!({}),
            }]
        );
    }

    #[test]
    fn skips_unknown_content_blocks_without_breaking_accumulator() {
        // 含未知扩展块（分别夹带已知 input_json_delta 与未知 delta）及后续正常 text 块，
        // 必须屏蔽未知块的 delta 与 stop，使 ResponseAccumulator 完整收敛。
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_unk\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":20,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srv_1\",\"name\":\"web_search\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"q\\\":\\\"rust\\\"}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"citations_delta\",\"citation\":{}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"正常回复\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":8}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );

        let events: Vec<ModelStreamEvent> = decode_in_chunks(sse.as_bytes(), 17)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("含未知扩展块的 SSE 流应正常解码");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("ResponseAccumulator 不应因未知块报错");
        }
        let resp = acc.finish().expect("收敛应成功");
        assert_eq!(
            resp.content,
            vec![ContentBlock::Text {
                text: "正常回复".into()
            }]
        );
    }

    #[test]
    fn covers_non_retryable_sse_error_invalid_utf8_malformed_json_and_prefilled_tool_input() {
        // 1. 非可重试 SSE error + 脱敏
        let non_retryable_err = concat!(
            "event: error\n",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"bad Bearer secret_sse_token_99\"}}\n\n",
        );
        let err = decode_in_chunks(non_retryable_err.as_bytes(), 19)
            .into_iter()
            .find_map(Result::err)
            .expect("invalid_request_error 必须返回 Err");
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("invalid_request_error"));
                assert!(!retryable);
                assert_eq!(status_code, None);
                assert!(!message.contains("secret_sse_token_99"));
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期非可重试 CoreError::Provider，实际：{other:?}"),
        }

        // 2. 非法 UTF-8 字节流
        let invalid_utf8: &[u8] = b"event: message_start\ndata: \xFF\xFE\n\n";
        let utf8_err = decode_in_chunks(invalid_utf8, 7)
            .into_iter()
            .find_map(Result::err)
            .expect("非法 UTF-8 必须返回 Err");
        assert!(matches!(
            utf8_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                status_code: None,
                ..
            } if c == "invalid_utf8"
        ));

        // 3. 畸形 JSON data 帧
        let malformed_json = b"event: message_start\ndata: {not valid json\n\n";
        let json_err = decode_in_chunks(malformed_json, 9)
            .into_iter()
            .find_map(Result::err)
            .expect("畸形 JSON 必须返回 Err");
        assert!(matches!(
            json_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                status_code: None,
                ..
            } if c == "invalid_sse_json"
        ));

        // 4. 代理网关在 content_block_start 预填非空 tool_use.input 且不发 input_json_delta
        let prefilled_tool_sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_pre\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_pre\",\"name\":\"read_file\",\"input\":{\"path\":\"README.md\"}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":6}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let mut acc = ResponseAccumulator::new();
        for ev in decode_in_chunks(prefilled_tool_sse.as_bytes(), 11) {
            acc.push(&ev.expect("解码失败")).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(
            resp.content,
            vec![ContentBlock::ToolUse {
                id: "toolu_pre".into(),
                name: "read_file".into(),
                input: json!({ "path": "README.md" }),
            }]
        );
    }

    #[test]
    fn classifies_mid_utf8_and_mid_json_eof_as_stream_disconnected_and_redacts_active_secret() {
        // 1. 半截多字节 UTF-8 中文字符处 EOF 断流 -> 统一归类为可重试 stream_disconnected（而非 invalid_utf8）
        let mut cut_utf8 =
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\""
                .to_vec();
        // '中' 的 UTF-8 为 [0xE4, 0xB8, 0xAD]，仅写入前 2 字节模拟 TCP 行中切断
        cut_utf8.extend_from_slice(&[0xE4, 0xB8]);
        let utf8_eof_err = decode_in_chunks(&cut_utf8, 7)
            .into_iter()
            .find_map(Result::err)
            .expect("半截 UTF-8 EOF 必须报错");
        assert!(matches!(
            utf8_eof_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));

        // 2. 半截 JSON 帧处 EOF 断流 -> 统一归类为可重试 stream_disconnected（而非 invalid_sse_json）
        let cut_json =
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"text\":\"hello";
        let json_eof_err = decode_in_chunks(cut_json, 9)
            .into_iter()
            .find_map(Result::err)
            .expect("半截 JSON EOF 必须报错");
        assert!(matches!(
            json_eof_err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "stream_disconnected"
        ));

        // 3. SSE event: error 回显无前缀自定义网关密钥与紧邻中文 Bearer/点号 sk- 密钥时完全擦除且保留中文
        let gw_secret = "gw-anthropic-xapikey-9911";
        let err_sse = format!(
            "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"rejected {gw_secret} and Bearer tok_88失败原因 and sk-proj.secret123\"}}}}\n\n"
        );
        let sse_err = decode_in_chunks_with_secret(
            err_sse.as_bytes(),
            13,
            Some(SecretString::new(gw_secret)),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("event: error 必须返回 Err");
        match sse_err {
            CoreError::Provider {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("authentication_error"));
                assert!(!retryable);
                assert!(!message.contains(gw_secret), "残留自定义密钥：{message}");
                assert!(!message.contains("tok_88"), "残留 Bearer 令牌：{message}");
                assert!(
                    !message.contains("sk-proj.secret123"),
                    "残留点号 sk- 令牌：{message}"
                );
                assert!(
                    message.contains("失败原因"),
                    "紧邻中文提示被吞掉：{message}"
                );
                assert!(message.contains("[REDACTED]"));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
    }
}
