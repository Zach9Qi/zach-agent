//! OpenAI Responses 输出项收口、终态结算（`completed` / `incomplete`）与错误帧映射。

use std::collections::{BTreeSet, VecDeque};

use agent_core::{
    CoreError, ModelStreamEvent, ProtocolKind, ProviderRecoveryAction, ReasoningOpaque,
    SecretString, StopReason, StreamBlockDelta, StreamBlockKind,
};
use provider_common::{is_openai_error_context_overflow, parse_sse_error};
use serde_json::Value;

use crate::sse::wire::{
    OutputItemEventPayload, WireOutputItem, WireResponseObject, join_summary_parts,
    map_incomplete_reason, normalize_usage,
};

use super::{OutputItemState, OutputItemStateMachine, TextPartState};

impl OutputItemStateMachine {
    pub(in crate::sse) fn handle_output_item_done(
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
                        recovery: ProviderRecoveryAction::Fatal,
                        retry_after_ms: None,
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

    pub(in crate::sse) fn handle_terminal(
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
                recovery: ProviderRecoveryAction::Fatal,
                retry_after_ms: None,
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

        let has_incomplete_reason = resp
            .incomplete_details
            .as_ref()
            .and_then(|d| d.reason.as_deref())
            .is_some_and(|s| !s.is_empty());
        let is_incomplete =
            incomplete || resp.status.as_deref() == Some("incomplete") || has_incomplete_reason;
        let has_overflow_error = resp
            .error
            .as_ref()
            .filter(|v| !v.is_null())
            .is_some_and(is_openai_error_context_overflow);
        let stop_reason = if is_incomplete {
            let reason = resp
                .incomplete_details
                .and_then(|d| d.reason)
                .filter(|s| !s.is_empty());
            let mapped = map_incomplete_reason(reason.as_deref());
            if matches!(mapped, StopReason::Other(_)) && has_overflow_error {
                StopReason::ContextWindowExceeded
            } else {
                mapped
            }
        } else if has_overflow_error {
            StopReason::ContextWindowExceeded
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

    pub(in crate::sse) fn push_error_value(
        &mut self,
        err_val: &Value,
        default_code: &str,
        active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.errored = true;
        out.push_back(Err(parse_sse_error(
            err_val,
            Some(default_code),
            "上游 OpenAI Responses SSE 返回错误事件",
            true,
            active_secret,
        )));
    }
}
