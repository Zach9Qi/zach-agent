//! OpenAI Responses 增量输出项事件归并（`output_item.added` / `content_part` / 文本与参数增量 / 推理摘要增量）。

use std::collections::VecDeque;

use agent_core::{CoreError, ModelStreamEvent, StreamBlockDelta, StreamBlockKind};

use crate::sse::wire::{
    ContentPartEventPayload, FunctionCallArgsDeltaPayload, FunctionCallArgsDonePayload,
    OutputItemEventPayload, OutputTextDeltaPayload, OutputTextDonePayload,
    ReasoningSummaryDeltaPayload,
};

use super::{
    FunctionCallItemState, MessageItemState, OutputItemState, OutputItemStateMachine,
    ReasoningItemState, TextPartState,
};

impl OutputItemStateMachine {
    pub(in crate::sse) fn handle_output_item_added(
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

    pub(in crate::sse) fn handle_content_part_added(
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

    pub(in crate::sse) fn handle_output_text_delta(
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

    pub(in crate::sse) fn handle_output_text_done(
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

    pub(in crate::sse) fn handle_content_part_done(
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

    pub(in crate::sse) fn handle_function_call_args_delta(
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

    pub(in crate::sse) fn handle_function_call_args_done(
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

    pub(in crate::sse) fn handle_reasoning_summary_delta(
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
}
