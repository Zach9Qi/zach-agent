//! OpenAI Responses (`/v1/responses`) SSE 字节流解析与事件路由入口。
//!
//! 拆分为三层子模块：
//! - `mod.rs`：复用 [`SseLineFramer`] 的字节切行、EOF 断流语义与 SSE 顶层事件路由；
//! - `wire.rs`：Wire DTO、`null` 兼容反序列化与纯结构映射函数；
//! - `state.rs`：输出项状态机（`reasoning` / `message` / `function_call`）与 IR 事件补发。

mod state;
mod wire;

use std::collections::VecDeque;

use agent_core::{CoreError, ModelStreamEvent, ProviderRecoveryAction, SecretString};
use provider_common::{
    SseEventDecoder, SseFrame, SseLineFramer, invalid_utf8_error, parse_sse_json_frame,
    stream_disconnected_error,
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

        let value = match parse_sse_json_frame(
            trimmed,
            event_name.as_deref(),
            at_eof,
            "OpenAI Responses",
            active_secret,
        ) {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(err) => {
                self.state.mark_errored();
                out.push_back(Err(err));
                return;
            }
        };

        self.dispatch_json_value(event_name.as_deref(), value, active_secret, out);
    }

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
            Some(
                k @ ("response.created"
                | "response.in_progress"
                | "response.completed"
                | "response.incomplete"
                | "response.failed"
                | "response.cancelled"),
            ) => self.dispatch_response_lifecycle_event(k, value, active_secret, out),
            Some(
                k @ ("response.output_item.added"
                | "response.content_part.added"
                | "response.output_text.delta"
                | "response.output_text.done"
                | "response.content_part.done"
                | "response.function_call_arguments.delta"
                | "response.function_call_arguments.done"
                | "response.reasoning_summary_text.delta"
                | "response.output_item.done"),
            ) => self.dispatch_output_item_event(k, value, out),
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

    fn dispatch_response_lifecycle_event(
        &mut self,
        kind: &str,
        value: Value,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        match kind {
            "response.created" => {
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
            "response.in_progress" => {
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
            "response.completed" | "response.incomplete" => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                self.state.handle_terminal(
                    payload.response.unwrap_or_default(),
                    kind == "response.incomplete",
                    out,
                );
            }
            "response.failed" => {
                let Some(payload) = self.parse_event::<ResponseEnvelopePayload>(value, out) else {
                    return;
                };
                let err_val = payload
                    .response
                    .and_then(|r| r.error)
                    .filter(|v| !v.is_null());
                match err_val {
                    Some(err_obj) => {
                        self.state.push_error_value(
                            &err_obj,
                            "response_failed",
                            active_secret,
                            out,
                        );
                    }
                    None => {
                        self.state.mark_errored();
                        out.push_back(Err(CoreError::Provider {
                            code: Some("response_failed".into()),
                            message: "OpenAI Responses 响应失败".into(),
                            recovery: ProviderRecoveryAction::Fatal,
                            retry_after_ms: None,
                            status_code: None,
                        }));
                    }
                }
            }
            "response.cancelled" => {
                self.state.mark_errored();
                out.push_back(Err(CoreError::Provider {
                    code: Some("response_cancelled".into()),
                    message: "OpenAI Responses 响应被服务端取消".into(),
                    recovery: ProviderRecoveryAction::Fatal,
                    retry_after_ms: None,
                    status_code: None,
                }));
            }
            _ => {}
        }
    }

    fn dispatch_output_item_event(
        &mut self,
        kind: &str,
        value: Value,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        match kind {
            "response.output_item.added" => {
                if let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) {
                    self.state.handle_output_item_added(payload, out);
                }
            }
            "response.content_part.added" => {
                if let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) {
                    self.state.handle_content_part_added(payload, out);
                }
            }
            "response.output_text.delta" => {
                if let Some(payload) = self.parse_event::<OutputTextDeltaPayload>(value, out) {
                    self.state.handle_output_text_delta(payload, out);
                }
            }
            "response.output_text.done" => {
                if let Some(payload) = self.parse_event::<OutputTextDonePayload>(value, out) {
                    self.state.handle_output_text_done(payload, out);
                }
            }
            "response.content_part.done" => {
                if let Some(payload) = self.parse_event::<ContentPartEventPayload>(value, out) {
                    self.state.handle_content_part_done(payload, out);
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(payload) = self.parse_event::<FunctionCallArgsDeltaPayload>(value, out)
                {
                    self.state.handle_function_call_args_delta(payload, out);
                }
            }
            "response.function_call_arguments.done" => {
                if let Some(payload) = self.parse_event::<FunctionCallArgsDonePayload>(value, out) {
                    self.state.handle_function_call_args_done(payload, out);
                }
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(payload) = self.parse_event::<ReasoningSummaryDeltaPayload>(value, out)
                {
                    self.state.handle_reasoning_summary_delta(payload, out);
                }
            }
            "response.output_item.done" => {
                if let Some(payload) = self.parse_event::<OutputItemEventPayload>(value, out) {
                    self.state.handle_output_item_done(payload, out);
                }
            }
            _ => {}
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
                    recovery: ProviderRecoveryAction::Fatal,
                    retry_after_ms: None,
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
mod tests;
