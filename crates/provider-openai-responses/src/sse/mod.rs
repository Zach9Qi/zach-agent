//! OpenAI Responses (`/v1/responses`) SSE 字节流解析与事件路由入口。
//!
//! 拆分为三层子模块：
//! - `mod.rs`：复用 [`SseLineFramer`] 的字节切行、EOF 断流语义与 SSE 顶层事件路由；
//! - `wire.rs`：Wire DTO、`null` 兼容反序列化与纯结构映射函数；
//! - `state.rs`：输出项状态机（`reasoning` / `message` / `function_call`）与 IR 事件补发。

mod state;
mod wire;

use std::collections::VecDeque;

use agent_core::{CoreError, ModelStreamEvent, SecretString};
use provider_common::{
    SseEventDecoder, SseFrame, SseLineFramer, invalid_sse_json_error, invalid_utf8_error,
    redact_message, stream_disconnected_error,
};
use serde::Deserialize;
use serde_json::Value;

use self::state::OutputItemStateMachine;
use self::wire::{
    ContentPartEventPayload, FunctionCallArgsDeltaPayload, FunctionCallArgsDonePayload,
    OutputItemEventPayload, OutputTextDeltaPayload, OutputTextDonePayload,
    ReasoningSummaryDeltaPayload, ResponseEnvelopePayload, normalize_usage,
};

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    framer: SseLineFramer,
    state: OutputItemStateMachine,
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
        if self.state.is_finished() {
            return;
        }
        let SseFrame {
            event: event_name,
            data,
        } = frame;

        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }

        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                if at_eof {
                    if event_name.as_deref() == Some("error") && !trimmed.starts_with('{') {
                        self.state.mark_errored();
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
                self.state.mark_errored();
                if event_name.as_deref() == Some("error") {
                    out.push_back(Err(CoreError::Provider {
                        code: Some("stream_error".into()),
                        message: redact_message(trimmed, active_secret),
                        retryable: false,
                        status_code: None,
                    }));
                } else {
                    out.push_back(Err(invalid_sse_json_error("OpenAI Responses", &err)));
                }
                return;
            }
        };

        self.dispatch_json_value(event_name.as_deref(), value, active_secret, out);
    }

    // 存量 SSE 事件分派表（> 150 行），待后续按事件族拆小函数；不要对新函数加 allow。
    #[allow(clippy::too_many_lines)]
    fn dispatch_json_value(
        &mut self,
        event_name: Option<&str>,
        value: Value,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        // SSE 显式标记 `event: error` 时优先按错误帧处理，防止 JSON 负载携带非 `"error"` 的
        // 顶层 `type`（如 `"invalid_request_error"` / `"server_error"`）覆盖错误路由。
        if event_name == Some("error") {
            let target = value
                .get("error")
                .filter(|v| !v.is_null())
                .unwrap_or(&value);
            self.state
                .push_error_value(target, "stream_error", active_secret, out);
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
                self.state
                    .ensure_message_started(response_id, model, usage, out);
            }
            Some("response.in_progress") => {
                // 正常流先有 response.created，此处不重复发 MessageStart；仅当漏发 created 时兜底。
                if !self.state.started_message()
                    && let Ok(payload) = serde_json::from_value::<ResponseEnvelopePayload>(value)
                    && let Some(resp) = payload.response
                {
                    let usage = resp.usage.and_then(normalize_usage);
                    self.state
                        .ensure_message_started(resp.id, resp.model, usage, out);
                }
            }
            Some("response.output_item.added") => {
                let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) else {
                    return;
                };
                self.state.handle_output_item_added(payload, out);
            }
            Some("response.content_part.added") => {
                let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) else {
                    return;
                };
                self.state.handle_content_part_added(payload, out);
            }
            Some("response.output_text.delta") => {
                let Some(payload) = self.parse_event::<OutputTextDeltaPayload>(value, out) else {
                    return;
                };
                self.state.handle_output_text_delta(payload, out);
            }
            Some("response.output_text.done") => {
                let Some(payload) = self.parse_event::<OutputTextDonePayload>(value, out) else {
                    return;
                };
                self.state.handle_output_text_done(payload, out);
            }
            Some("response.content_part.done") => {
                let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) else {
                    return;
                };
                self.state.handle_content_part_done(payload, out);
            }
            Some("response.function_call_arguments.delta") => {
                let Some(payload) = self.parse_event::<FunctionCallArgsDeltaPayload>(value, out)
                else {
                    return;
                };
                self.state.handle_function_call_args_delta(payload, out);
            }
            Some("response.function_call_arguments.done") => {
                let Some(payload) = self.parse_event::<FunctionCallArgsDonePayload>(value, out)
                else {
                    return;
                };
                self.state.handle_function_call_args_done(payload, out);
            }
            Some("response.reasoning_summary_text.delta") => {
                let Some(payload) = self.parse_event::<ReasoningSummaryDeltaPayload>(value, out)
                else {
                    return;
                };
                self.state.handle_reasoning_summary_delta(payload, out);
            }
            Some("response.output_item.done") => {
                let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) else {
                    return;
                };
                self.state.handle_output_item_done(payload, out);
            }
            Some("response.completed") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                self.state
                    .handle_terminal(payload.response.unwrap_or_default(), false, out);
            }
            Some("response.incomplete") => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                self.state
                    .handle_terminal(payload.response.unwrap_or_default(), true, out);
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
                    Some(err_obj) => {
                        self.state
                            .push_error_value(&err_obj, "response_failed", active_secret, out)
                    }
                    None => {
                        self.state.mark_errored();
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
                self.state.mark_errored();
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
                self.state
                    .push_error_value(target, "stream_error", active_secret, out);
            }
            _ => {
                // 若兼容网关不带 type 直接发 {"error": {...}}，按错误事件处理；其余辅助/扩展事件安全忽略。
                if let Some(err_val) = value.get("error").filter(|v| !v.is_null()) {
                    self.state
                        .push_error_value(err_val, "stream_error", active_secret, out);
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
                self.state.mark_errored();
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
}

impl SseEventDecoder for SseDecoder {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.state.is_finished() || chunk.is_empty() {
            return;
        }
        self.framer.push_chunk(chunk);
        while !self.state.is_finished() {
            match self.framer.next_frame() {
                Ok(Some(frame)) => self.dispatch_frame(frame, false, active_secret, out),
                Ok(None) => break,
                Err(_) => {
                    self.state.mark_errored();
                    out.push_back(Err(invalid_utf8_error("OpenAI Responses")));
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
        if self.state.is_finished() {
            return;
        }
        if let Some(frame) = self.framer.finish_eof() {
            self.dispatch_frame(frame, true, active_secret, out);
        }
        if !self.state.is_finished() {
            self.state.mark_errored();
            out.push_back(Err(stream_disconnected_error(
                "OpenAI Responses SSE 流在收到终止事件前中断",
            )));
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use std::collections::VecDeque;

    use agent_core::{
        ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent,
        PartialUsage, ProtocolKind, ReasoningConfig, ReasoningEffort, ReasoningOpaque,
        ResponseAccumulator, Role, SecretString, StopReason, StreamBlockDelta, StreamBlockKind,
        ToolResultContent,
    };
    use provider_common::SseEventDecoder;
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
        let fixture = include_str!("../../tests/fixtures/reasoning_redacted_tool_stream.sse");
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
                effort: ReasoningEffort::Medium,
            }),
        };

        let actual_followup = encode_request(&followup, &OpenAiResponsesConfig::default())
            .expect("下一轮请求重编码应成功");
        let expected_followup: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/followup_request_expected.json"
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
            serde_json::from_str(include_str!("../../tests/fixtures/incomplete_matrix.json"))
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
        let failed_raw = include_bytes!("../../tests/fixtures/failed_stream.sse");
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

        let err_raw = include_bytes!("../../tests/fixtures/error_event.sse");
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

        // 2b. 半截 JSON 帧处断连 EOF -> 同样归类为 stream_disconnected
        let mut cut_json = premature.as_bytes().to_vec();
        cut_json.extend_from_slice(
            b"data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello",
        );
        let cut_json_err = decode_in_chunks(&cut_json, 11)
            .into_iter()
            .find_map(Result::err)
            .expect("半截 JSON EOF 必须报断流错");
        assert!(matches!(
            cut_json_err,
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
