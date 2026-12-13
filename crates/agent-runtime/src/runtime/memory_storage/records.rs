//! `InMemoryStorage` 步骤 Trace、轮次终态、上下文压缩记录与费用聚合查询实现。

use std::collections::{HashMap, HashSet};

use agent_core::{
    CompactionRecord, CoreError, ImageSource, RunOutcome, ToolResultContent, TraceEntry,
    TraceToolRecord, TurnOutcomeRecord, read_unpoisoned, sum_recorded_cost_micro_usd,
    write_unpoisoned,
};

use super::{InMemoryStorage, validate_non_empty_id};

fn redact_trace_entry(entry: &TraceEntry) -> TraceEntry {
    TraceEntry {
        tool_calls: entry
            .tool_calls
            .iter()
            .map(|record| TraceToolRecord {
                tool_use_id: record.tool_use_id.clone(),
                tool_name: record.tool_name.clone(),
                arguments: security_redact::redact_json_value(&record.arguments),
                output: {
                    let mut mapped = record.output.map_text_and_url_with_display(
                        security_redact::redact_text,
                        security_redact::redact_url,
                        security_redact::redact_display_text,
                    );
                    for item in &mut mapped.content {
                        if let ToolResultContent::Image(ImageSource::Base64 {
                            media_type, ..
                        }) = item
                        {
                            *item =
                                ToolResultContent::Text(format!("[image omitted: {media_type}]"));
                        }
                    }
                    mapped
                },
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

fn add_session_cost(totals: &mut HashMap<String, u64>, session_id: &str, cost: Option<u64>) {
    if let Some(cost) = cost {
        let entry = totals.entry(session_id.to_owned()).or_insert(0);
        *entry = entry.saturating_add(cost);
    }
}

impl InMemoryStorage {
    pub(super) fn append_traces_sync(
        &self,
        session_id: &str,
        entries: &[TraceEntry],
    ) -> Result<(), CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        agent_core::validate_no_inline_base64_traces(entries)?;
        if entries.is_empty() {
            return Ok(());
        }
        let mut batch_max_ts = i64::MIN;
        for entry in entries {
            validate_non_empty_id("trace.id", &entry.id)?;
            if entry.session_id != session_id {
                return Err(CoreError::InvalidInput {
                    message: format!(
                        "Trace `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                        entry.id, entry.session_id
                    ),
                });
            }
            batch_max_ts = batch_max_ts.max(entry.created_at_ms);
        }
        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }
        let mut seen_ids: HashSet<&str> = HashSet::with_capacity(entries.len());
        for entry in entries {
            if !seen_ids.insert(entry.id.as_str())
                || guard
                    .traces
                    .values()
                    .flatten()
                    .any(|existing| existing.id == entry.id)
            {
                return Err(CoreError::Storage {
                    message: format!("Trace 主键 `{}` 已存在", entry.id),
                });
            }
        }
        guard
            .traces
            .entry(session_id.to_owned())
            .or_default()
            .extend(entries.iter().map(redact_trace_entry));
        if let Some(session) = guard.sessions.get_mut(session_id) {
            session.updated_at_ms = session.updated_at_ms.max(batch_max_ts);
        }
        Ok(())
    }

    pub(super) fn load_traces_sync(&self, session_id: &str) -> Result<Vec<TraceEntry>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        let mut list = guard.traces.get(session_id).cloned().unwrap_or_default();
        list.sort_by(|a, b| {
            a.turn_seq
                .cmp(&b.turn_seq)
                .then_with(|| a.step_index.cmp(&b.step_index))
                .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(list)
    }

    pub(super) fn record_turn_outcome_sync(
        &self,
        record: &TurnOutcomeRecord,
    ) -> Result<(), CoreError> {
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
    }

    pub(super) fn load_turn_outcomes_sync(
        &self,
        session_id: &str,
    ) -> Result<Vec<TurnOutcomeRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        let mut list = guard
            .turn_outcomes
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        list.sort_by_key(|item| item.turn_seq);
        Ok(list)
    }

    pub(super) fn append_compaction_sync(
        &self,
        record: &CompactionRecord,
    ) -> Result<(), CoreError> {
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
    }

    pub(super) fn load_compactions_sync(
        &self,
        session_id: &str,
    ) -> Result<Vec<CompactionRecord>, CoreError> {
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
    }

    pub(super) fn load_session_cost_micro_usd_sync(
        &self,
        session_id: &str,
    ) -> Result<Option<u64>, CoreError> {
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
    }

    pub(super) fn load_all_session_costs_micro_usd_sync(
        &self,
    ) -> Result<HashMap<String, u64>, CoreError> {
        let guard = read_unpoisoned(&self.inner);
        let mut totals: HashMap<String, u64> = HashMap::new();
        for (sid, traces) in &guard.traces {
            for trace in traces {
                add_session_cost(&mut totals, sid, trace.cost_micro_usd);
            }
        }
        for (sid, compactions) in &guard.compactions {
            for record in compactions {
                add_session_cost(&mut totals, sid, record.details.cost_micro_usd);
            }
        }
        Ok(totals)
    }
}
