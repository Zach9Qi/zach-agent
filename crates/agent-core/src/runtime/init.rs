//! 单轮启动校验、历史加载与预落盘用户锚点初始化。

use crate::cancel::CancelToken;
use crate::compaction::CompactionRecord;
use crate::error::CoreError;
use crate::ir::{AgentEvent, Role, RunResult, TokenUsage, ToolDefinition};
use crate::records::StoredMessage;

use super::AgentRuntime;
use super::TurnRequest;
use super::defaults::{
    last_user_seq, last_user_stored, make_stored_batch, now_unix_ms, resolve_run_id,
    validate_turn_request,
};
use super::futures::race_cancel;
use super::state::{StepFlow, TurnState, emit_event, finish_cancelled, finish_failed};
use super::trace::TraceScope;

impl AgentRuntime {
    async fn abort_before_state<F>(
        &self,
        session_id: String,
        err: CoreError,
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let total_usage = TokenUsage::default();
        if matches!(err, CoreError::Cancelled) {
            finish_cancelled(
                &self.hooks,
                event_sink,
                session_id,
                Vec::new(),
                0,
                total_usage,
                now_unix_ms(),
            )
            .await
        } else {
            finish_failed(
                &self.hooks,
                event_sink,
                &session_id,
                total_usage,
                now_unix_ms(),
                err,
            )
            .await
        }
    }

    async fn load_session_bootstrap(
        &self,
        request: &TurnRequest,
        cancel: &CancelToken,
    ) -> Result<(Vec<StoredMessage>, Option<CompactionRecord>), CoreError> {
        validate_turn_request(request)?;
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let mut loaded =
            race_cancel(cancel, self.storage.load_messages(&request.session_id)).await?;
        loaded.sort_by_key(|m| m.seq);
        let compactions =
            race_cancel(cancel, self.storage.load_compactions(&request.session_id)).await?;
        Ok((loaded, compactions.into_iter().last()))
    }

    /// 启动校验、加载会话历史并将本轮入参原子落盘（或校验预落盘用户消息），构建 `TurnState`。
    pub(super) async fn init_turn_state<F>(
        &self,
        request: &TurnRequest,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<TurnState>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let session_id = request.session_id.clone();
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::RunStarted {
                session_id: session_id.clone(),
            },
        )
        .await;

        let (mut history, latest_compaction) =
            match self.load_session_bootstrap(request, cancel).await {
                Ok(data) => data,
                Err(err) => {
                    return StepFlow::finish(
                        self.abort_before_state(session_id, err, event_sink).await,
                    );
                }
            };
        let active_skill_history_cursor = history.len();

        let mut next_seq = history.last().map_or(0, |m| m.seq.saturating_add(1));
        let mut turn_seq = last_user_seq(&history).unwrap_or(0);

        if let Some(seq) = request.pre_persisted_user_seq {
            let Some(pre_user) = history.iter().find(|item| item.seq == seq) else {
                let err = CoreError::Storage {
                    message: format!("预落盘用户消息不存在: session_id={session_id}, seq={seq}"),
                };
                return StepFlow::finish(
                    self.abort_before_state(session_id, err, event_sink).await,
                );
            };
            if pre_user.message.role != Role::User {
                let err = CoreError::Storage {
                    message: format!(
                        "预落盘消息非用户角色: session_id={session_id}, seq={seq}, role={:?}",
                        pre_user.message.role
                    ),
                };
                return StepFlow::finish(
                    self.abort_before_state(session_id, err, event_sink).await,
                );
            }
            turn_seq = seq;
            emit_event(
                &self.hooks,
                event_sink,
                AgentEvent::UserMessagePersisted {
                    session_id: session_id.clone(),
                    message_id: pre_user.id.clone(),
                    turn_seq: seq,
                    created_at_ms: pre_user.created_at_ms,
                },
            )
            .await;
        } else if !request.messages.is_empty() {
            let initial_batch = make_stored_batch(&session_id, &mut next_seq, &request.messages);
            if let Some(seq) = last_user_seq(&initial_batch) {
                turn_seq = seq;
            }
            if let Err(err) = race_cancel(
                cancel,
                self.storage.append_messages(&session_id, &initial_batch),
            )
            .await
            {
                return StepFlow::finish(
                    self.abort_before_state(session_id, err, event_sink).await,
                );
            }
            let persisted_user = last_user_stored(&initial_batch).cloned();
            history.extend(initial_batch);
            if let Some(user) = persisted_user {
                emit_event(
                    &self.hooks,
                    event_sink,
                    AgentEvent::UserMessagePersisted {
                        session_id: session_id.clone(),
                        message_id: user.id,
                        turn_seq: user.seq,
                        created_at_ms: user.created_at_ms,
                    },
                )
                .await;
            }
        }

        let tool_definitions: Vec<ToolDefinition> =
            self.tools.iter().map(|tool| tool.definition()).collect();
        let scope = TraceScope {
            run_id: resolve_run_id(request.run_id.as_deref(), &session_id, turn_seq),
            session_id: session_id.clone(),
            turn_seq,
        };
        StepFlow::Continue(TurnState {
            session_id,
            total_usage: TokenUsage::default(),
            turn_messages: Vec::new(),
            steps_completed: 0,
            history,
            next_seq,
            tool_definitions,
            scope,
            last_trace_persisted_at_ms: None,
            last_assistant_msg_persisted_at_ms: None,
            latest_compaction,
            last_usage: request.initial_last_usage,
            consecutive_compaction_failures: 0,
            awaiting_overflow_retry: false,
            base_active_skill_ids: request.initial_active_skill_ids.clone(),
            active_skill_history_cursor,
        })
    }
}
