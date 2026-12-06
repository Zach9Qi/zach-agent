//! OpenAI Responses 输出项状态机与 IR 事件补发逻辑。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque, SecretString,
    StopReason, StreamBlockDelta, StreamBlockKind,
};
use provider_common::{is_retryable_status, redact_message, value_to_code_string};
use serde_json::Value;

use super::wire::{
    ContentPartEventPayload, FunctionCallArgsDeltaPayload, FunctionCallArgsDonePayload,
    OutputItemEventPayload, OutputTextDeltaPayload, OutputTextDonePayload,
    ReasoningSummaryDeltaPayload, WireOutputItem, WireResponseObject, is_retryable_error_code,
    join_summary_parts, map_incomplete_reason, normalize_usage,
};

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

#[derive(Debug, Default)]
pub(super) struct OutputItemStateMachine {
    started_message: bool,
    next_block_index: u32,
    items: BTreeMap<u32, OutputItemState>,
    open_blocks: BTreeSet<u32>,
    has_function_call: bool,
    seen_terminal: bool,
    errored: bool,
}

impl OutputItemStateMachine {
    pub(super) fn is_finished(&self) -> bool {
        self.errored || self.seen_terminal
    }

    pub(super) fn started_message(&self) -> bool {
        self.started_message
    }

    pub(super) fn mark_errored(&mut self) {
        self.errored = true;
    }

    fn alloc_block_index(&mut self) -> u32 {
        let idx = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        idx
    }

    pub(super) fn ensure_message_started(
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

    pub(super) fn handle_output_item_added(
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

    pub(super) fn handle_content_part_added(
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

    pub(super) fn handle_output_text_delta(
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

    pub(super) fn handle_output_text_done(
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

    pub(super) fn handle_content_part_done(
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

    pub(super) fn handle_function_call_args_delta(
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

    pub(super) fn handle_function_call_args_done(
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

    pub(super) fn handle_reasoning_summary_delta(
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

    pub(super) fn handle_output_item_done(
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

    pub(super) fn handle_terminal(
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

    pub(super) fn push_error_value(
        &mut self,
        err_val: &Value,
        default_code: &str,
        active_secret: Option<&SecretString>,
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
            message: redact_message(&raw_msg, active_secret),
            retryable,
            status_code,
        }));
    }
}
