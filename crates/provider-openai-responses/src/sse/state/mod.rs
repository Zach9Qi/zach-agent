//! OpenAI Responses 输出项状态机核心结构与块生命周期原语。

mod events;
mod finalize;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use agent_core::{CoreError, ModelStreamEvent, PartialUsage, StreamBlockKind};

#[derive(Debug, Default)]
pub(super) struct ReasoningItemState {
    pub(super) item_id: Option<String>,
    pub(super) ir_index: Option<u32>,
    pub(super) last_summary_index: Option<u32>,
    pub(super) saw_summary_delta: bool,
    pub(super) closed: bool,
}

#[derive(Debug)]
pub(super) enum TextPartState {
    OutputText {
        ir_index: u32,
        saw_delta: bool,
        closed: bool,
    },
    Ignored,
}

#[derive(Debug, Default)]
pub(super) struct MessageItemState {
    pub(super) parts: BTreeMap<u32, TextPartState>,
}

#[derive(Debug, Default)]
pub(super) struct FunctionCallItemState {
    pub(super) ir_index: Option<u32>,
    pub(super) call_id: String,
    pub(super) name: String,
    pub(super) pending_args: String,
    pub(super) saw_args_delta: bool,
    pub(super) closed: bool,
}

#[derive(Debug)]
pub(super) enum OutputItemState {
    Reasoning(ReasoningItemState),
    Message(MessageItemState),
    FunctionCall(FunctionCallItemState),
    Ignored,
}

#[derive(Debug, Default)]
pub(in crate::sse) struct OutputItemStateMachine {
    pub(super) started_message: bool,
    pub(super) next_block_index: u32,
    pub(super) items: BTreeMap<u32, OutputItemState>,
    pub(super) open_blocks: BTreeSet<u32>,
    pub(super) has_function_call: bool,
    pub(super) seen_terminal: bool,
    pub(super) errored: bool,
}

impl OutputItemStateMachine {
    pub(in crate::sse) fn is_finished(&self) -> bool {
        self.errored || self.seen_terminal
    }

    pub(in crate::sse) fn started_message(&self) -> bool {
        self.started_message
    }

    pub(in crate::sse) fn mark_errored(&mut self) {
        self.errored = true;
    }

    fn alloc_block_index(&mut self) -> u32 {
        let idx = self.next_block_index;
        self.next_block_index = self.next_block_index.saturating_add(1);
        idx
    }

    pub(in crate::sse) fn ensure_message_started(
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

    pub(super) fn emit_block_start(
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

    pub(super) fn emit_block_stop(
        &mut self,
        index: u32,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if self.open_blocks.remove(&index) {
            out.push_back(Ok(ModelStreamEvent::BlockStop { index }));
        }
    }
}
