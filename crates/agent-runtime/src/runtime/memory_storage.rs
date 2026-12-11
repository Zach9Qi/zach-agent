//! 进程内内存会话存储实现 `InMemoryStorage`（用于无磁盘测试隔离与默认占位）。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use agent_core::{
    BoxFuture, CompactionRecord, CoreError, FileSnapshotRecord, RunOutcome, SessionRecord, Storage,
    StoredMessage, TraceEntry, TraceToolRecord, TurnOutcomeRecord, read_unpoisoned,
    sum_recorded_cost_micro_usd, write_unpoisoned,
};

#[derive(Debug, Default)]
struct InMemoryStoreInner {
    sessions: HashMap<String, SessionRecord>,
    messages: HashMap<String, Vec<StoredMessage>>,
    traces: HashMap<String, Vec<TraceEntry>>,
    file_snapshots: HashMap<String, Vec<FileSnapshotRecord>>,
    turn_outcomes: HashMap<String, Vec<TurnOutcomeRecord>>,
    compactions: HashMap<String, Vec<CompactionRecord>>,
}

/// 进程内权威会话存储：实现 `agent_core::Storage`，完整保存 IR 历史与 `ReasoningOpaque`。
///
/// 生产环境由 `lib.rs` 装配 SQLite 存储插件，测试环境可直接使用本内存实现隔离磁盘。
#[derive(Debug, Clone, Default)]
pub struct InMemoryStorage {
    inner: Arc<RwLock<InMemoryStoreInner>>,
}

impl InMemoryStorage {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

fn validate_non_empty_id(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空"),
        });
    }
    Ok(())
}

fn validate_optional_workspace_root(workspace_root: Option<&str>) -> Result<(), CoreError> {
    if let Some(ws) = workspace_root
        && (ws.trim().is_empty() || ws.contains('\0'))
    {
        return Err(CoreError::InvalidInput {
            message: "workspace_root 不能为空或包含空字符 (\\0)".into(),
        });
    }
    Ok(())
}

fn redact_trace_entry(entry: &TraceEntry) -> TraceEntry {
    TraceEntry {
        tool_calls: entry
            .tool_calls
            .iter()
            .map(|record| TraceToolRecord {
                tool_use_id: record.tool_use_id.clone(),
                tool_name: record.tool_name.clone(),
                arguments: security_redact::redact_json_value(&record.arguments),
                output: record
                    .output
                    .map_text_and_url(security_redact::redact_text, security_redact::redact_url),
                duration_ms: record.duration_ms,
                status: record.status,
            })
            .collect(),
        error: entry.error.as_deref().map(security_redact::redact_text),
        ..entry.clone()
    }
}

fn redact_turn_outcome(record: &TurnOutcomeRecord) -> TurnOutcomeRecord {
    let outcome = match &record.outcome {
        RunOutcome::Failed { error } => RunOutcome::Failed {
            error: security_redact::redact_text(error),
        },
        other => other.clone(),
    };
    TurnOutcomeRecord {
        outcome,
        ..record.clone()
    }
}

fn redact_compaction(record: &CompactionRecord) -> CompactionRecord {
    let mut details = record.details.clone();
    details.focus_prompt = details
        .focus_prompt
        .as_deref()
        .map(security_redact::redact_text);
    CompactionRecord {
        summary_text: security_redact::redact_text(&record.summary_text),
        details,
        ..record.clone()
    }
}

impl Storage for InMemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session.id", &session.id)?;
            validate_optional_workspace_root(session.workspace_root.as_deref())?;
            let mut guard = write_unpoisoned(&self.inner);
            if guard.sessions.contains_key(&session.id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{}` 已存在", session.id),
                });
            }
            let id = session.id.clone();
            guard.sessions.insert(id.clone(), session);
            guard.messages.entry(id.clone()).or_default();
            guard.traces.entry(id.clone()).or_default();
            guard.file_snapshots.entry(id.clone()).or_default();
            guard.turn_outcomes.entry(id.clone()).or_default();
            guard.compactions.entry(id).or_default();
            Ok(())
        })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            Ok(guard.sessions.get(session_id).cloned())
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            let guard = read_unpoisoned(&self.inner);
            let mut list: Vec<SessionRecord> = guard.sessions.values().cloned().collect();
            list.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then(b.created_at_ms.cmp(&a.created_at_ms))
                    .then(a.id.cmp(&b.id))
            });
            Ok(list)
        })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if messages.is_empty() {
                return Ok(());
            }
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            let mut max_ts = i64::MIN;
            for msg in messages {
                if msg.session_id != session_id {
                    return Err(CoreError::InvalidInput {
                        message: format!(
                            "消息所属会话 `{}` 与目标会话 `{session_id}` 不一致",
                            msg.session_id
                        ),
                    });
                }
                max_ts = max_ts.max(msg.created_at_ms);
            }
            guard
                .messages
                .entry(session_id.to_owned())
                .or_default()
                .extend(messages.iter().cloned());
            if let Some(session) = guard.sessions.get_mut(session_id) {
                session.updated_at_ms = session.updated_at_ms.max(max_ts);
            }
            Ok(())
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            let mut list = guard.messages.get(session_id).cloned().unwrap_or_default();
            list.sort_by_key(|m| m.seq);
            Ok(list)
        })
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if entries.is_empty() {
                return Ok(());
            }
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            guard
                .traces
                .entry(session_id.to_owned())
                .or_default()
                .extend(entries.iter().map(redact_trace_entry));
            Ok(())
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            Ok(guard.traces.get(session_id).cloned().unwrap_or_default())
        })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_non_empty_id("title", title)?;
            let mut guard = write_unpoisoned(&self.inner);
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.title = title.to_owned();
            Ok(Some(record.clone()))
        })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            validate_optional_workspace_root(workspace_root)?;
            let mut guard = write_unpoisoned(&self.inner);
            let Some(record) = guard.sessions.get_mut(session_id) else {
                return Ok(None);
            };
            record.workspace_root = workspace_root.map(str::to_owned);
            Ok(Some(record.clone()))
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let mut guard = write_unpoisoned(&self.inner);
            let removed = guard.sessions.remove(session_id).is_some();
            guard.messages.remove(session_id);
            guard.traces.remove(session_id);
            guard.file_snapshots.remove(session_id);
            guard.turn_outcomes.remove(session_id);
            guard.compactions.remove(session_id);
            Ok(removed)
        })
    }

    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("turn_outcome.session_id", &record.session_id)?;
            validate_non_empty_id("turn_outcome.run_id", &record.run_id)?;
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(&record.session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{}` 不存在", record.session_id),
                });
            }
            let sanitized = redact_turn_outcome(record);
            let list = guard
                .turn_outcomes
                .entry(record.session_id.clone())
                .or_default();
            if let Some(existing) = list
                .iter_mut()
                .find(|item| item.turn_seq == record.turn_seq)
            {
                *existing = sanitized;
            } else {
                list.push(sanitized);
            }
            if let Some(session) = guard.sessions.get_mut(&record.session_id) {
                session.updated_at_ms = session.updated_at_ms.max(record.finished_at_ms);
            }
            Ok(())
        })
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            let mut list = guard
                .turn_outcomes
                .get(session_id)
                .cloned()
                .unwrap_or_default();
            list.sort_by_key(|item| item.turn_seq);
            Ok(list)
        })
    }

    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            if snapshots.is_empty() {
                return Ok(());
            }
            for snap in snapshots {
                validate_non_empty_id("snapshot.id", &snap.id)?;
                if snap.session_id != session_id {
                    return Err(CoreError::InvalidInput {
                        message: format!(
                            "文件快照 `{}` 的 session_id 与目标会话 `{session_id}` 不一致",
                            snap.id
                        ),
                    });
                }
            }
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            let list = guard
                .file_snapshots
                .entry(session_id.to_owned())
                .or_default();
            for snap in snapshots {
                let duplicate = list.iter().any(|existing| {
                    existing.turn_seq == snap.turn_seq && existing.path_key == snap.path_key
                });
                if !duplicate {
                    list.push(snap.clone());
                }
            }
            Ok(())
        })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            let mut list: Vec<FileSnapshotRecord> = guard
                .file_snapshots
                .get(session_id)
                .map(|items| {
                    items
                        .iter()
                        .filter(|s| s.turn_seq >= from_turn_seq)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            list.sort_by(|a, b| {
                a.turn_seq
                    .cmp(&b.turn_seq)
                    .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(list)
        })
    }

    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            record.validate()?;
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(&record.session_id) {
                return Err(CoreError::Storage {
                    message: format!("会话 `{}` 不存在", record.session_id),
                });
            }
            if guard
                .compactions
                .values()
                .flatten()
                .any(|existing| existing.id == record.id)
            {
                return Err(CoreError::Storage {
                    message: format!("压缩检查点 `{}` 已存在", record.id),
                });
            }
            let sanitized = redact_compaction(record);
            guard
                .compactions
                .entry(record.session_id.clone())
                .or_default()
                .push(sanitized);
            if let Some(session) = guard.sessions.get_mut(&record.session_id) {
                session.updated_at_ms = session.updated_at_ms.max(record.created_at_ms);
            }
            Ok(())
        })
    }

    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            let mut list = guard
                .compactions
                .get(session_id)
                .cloned()
                .unwrap_or_default();
            list.sort_by(|a, b| {
                a.first_kept_seq
                    .cmp(&b.first_kept_seq)
                    .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(list)
        })
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let mut guard = write_unpoisoned(&self.inner);
            if !guard.sessions.contains_key(session_id) {
                return Err(CoreError::InvalidInput {
                    message: format!("会话 `{session_id}` 不存在"),
                });
            }
            if let Some(msgs) = guard.messages.get_mut(session_id) {
                msgs.retain(|m| m.seq < from_seq);
            }
            if let Some(traces) = guard.traces.get_mut(session_id) {
                traces.retain(|t| t.turn_seq < from_turn_seq);
            }
            if let Some(snaps) = guard.file_snapshots.get_mut(session_id) {
                snaps.retain(|s| s.turn_seq < from_turn_seq);
            }
            if let Some(outcomes) = guard.turn_outcomes.get_mut(session_id) {
                outcomes.retain(|item| item.turn_seq < from_turn_seq);
            }
            if let Some(compactions) = guard.compactions.get_mut(session_id) {
                compactions.retain(|c| {
                    c.source_max_seq < from_seq
                        && c.first_kept_seq <= from_seq
                        && c.anchor_turn_seq < from_turn_seq
                });
            }
            let max_msg_ts = guard
                .messages
                .get(session_id)
                .and_then(|msgs| msgs.iter().map(|m| m.created_at_ms).max());
            let max_trace_ts = guard
                .traces
                .get(session_id)
                .and_then(|traces| traces.iter().map(|t| t.created_at_ms).max());
            let max_outcome_ts = guard
                .turn_outcomes
                .get(session_id)
                .and_then(|outcomes| outcomes.iter().map(|item| item.finished_at_ms).max());
            let max_compaction_ts = guard
                .compactions
                .get(session_id)
                .and_then(|items| items.iter().map(|c| c.created_at_ms).max());
            let session =
                guard
                    .sessions
                    .get_mut(session_id)
                    .ok_or_else(|| CoreError::InvalidInput {
                        message: format!("会话 `{session_id}` 不存在"),
                    })?;
            let mut updated = session.created_at_ms;
            if let Some(ts) = max_msg_ts {
                updated = updated.max(ts);
            }
            if let Some(ts) = max_trace_ts {
                updated = updated.max(ts);
            }
            if let Some(ts) = max_outcome_ts {
                updated = updated.max(ts);
            }
            if let Some(ts) = max_compaction_ts {
                updated = updated.max(ts);
            }
            session.updated_at_ms = updated;
            Ok(session.clone())
        })
    }

    fn load_session_cost_micro_usd<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<u64>, CoreError>> {
        Box::pin(async move {
            validate_non_empty_id("session_id", session_id)?;
            let guard = read_unpoisoned(&self.inner);
            let trace_costs = guard
                .traces
                .get(session_id)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.cost_micro_usd);
            let compaction_costs = guard
                .compactions
                .get(session_id)
                .into_iter()
                .flatten()
                .filter_map(|record| record.details.cost_micro_usd);
            Ok(sum_recorded_cost_micro_usd(
                trace_costs.chain(compaction_costs),
            ))
        })
    }

    fn load_all_session_costs_micro_usd(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<String, u64>, CoreError>> {
        Box::pin(async move {
            let guard = read_unpoisoned(&self.inner);
            let mut totals: HashMap<String, u64> = HashMap::new();
            for (sid, traces) in &guard.traces {
                for trace in traces {
                    if let Some(cost) = trace.cost_micro_usd {
                        let entry = totals.entry(sid.clone()).or_insert(0);
                        *entry = entry.saturating_add(cost);
                    }
                }
            }
            for (sid, compactions) in &guard.compactions {
                for record in compactions {
                    if let Some(cost) = record.details.cost_micro_usd {
                        let entry = totals.entry(sid.clone()).or_insert(0);
                        *entry = entry.saturating_add(cost);
                    }
                }
            }
            Ok(totals)
        })
    }
}
