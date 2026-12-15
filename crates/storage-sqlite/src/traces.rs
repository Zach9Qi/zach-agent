//! Trace 表的入参校验、脱敏序列化、原子追加与按序反序列化读取。

use agent_core::{
    CoreError, StopReason, TokenUsage, TraceAttemptRecord, TraceEntry, TraceStepStatus,
    TraceToolRecord,
};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::redact;
use crate::snapshots::{i64_to_u32, i64_to_u64, opt_u64_to_i64, u64_to_i64, validate_non_empty};

struct PreparedTraceRow {
    id: String,
    session_id: String,
    step_index: i64,
    request_model: Option<String>,
    model: Option<String>,
    duration_ms: i64,
    stop_reason_json: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    total_tokens: Option<i64>,
    tool_calls_json: String,
    created_at_ms: i64,
    turn_seq: i64,
    run_id: String,
    status: &'static str,
    error: Option<String>,
    first_token_ms: Option<i64>,
    model_duration_ms: Option<i64>,
    context_through_seq: Option<i64>,
    context_hard_truncated: i64,
    context_compaction_id: Option<String>,
    context_fingerprint: Option<String>,
    cost_micro_usd: Option<i64>,
    attempts_json: String,
}

struct RawTraceRow {
    id: String,
    session_id: String,
    step_index: i64,
    request_model: Option<String>,
    model: Option<String>,
    duration_ms: i64,
    stop_reason_json: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    total_tokens: Option<i64>,
    tool_calls_json: String,
    created_at_ms: i64,
    turn_seq: i64,
    run_id: String,
    status: String,
    error: Option<String>,
    first_token_ms: Option<i64>,
    model_duration_ms: Option<i64>,
    context_through_seq: Option<i64>,
    context_hard_truncated: i64,
    context_compaction_id: Option<String>,
    context_fingerprint: Option<String>,
    cost_micro_usd: Option<i64>,
    attempts_json: String,
}

pub(crate) fn validate_traces_batch(
    session_id: &str,
    entries: &[TraceEntry],
) -> Result<(), CoreError> {
    agent_core::validate_no_inline_base64_traces(entries)?;
    for entry in entries {
        validate_non_empty("trace.id", &entry.id)?;
        if entry.session_id != session_id {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "Trace `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                    entry.id, entry.session_id
                ),
            });
        }
        let _ = u64_to_i64("trace.duration_ms", entry.duration_ms)?;
        let _ = opt_u64_to_i64("trace.first_token_ms", entry.first_token_ms)?;
        let _ = opt_u64_to_i64("trace.model_duration_ms", entry.model_duration_ms)?;
        let _ = u64_to_i64("trace.turn_seq", entry.turn_seq)?;
        let _ = u64_to_i64("trace.usage.input_tokens", entry.usage.input_tokens)?;
        let _ = u64_to_i64("trace.usage.output_tokens", entry.usage.output_tokens)?;
        let _ = opt_u64_to_i64(
            "trace.usage.cache_read_tokens",
            entry.usage.cache_read_tokens,
        )?;
        let _ = opt_u64_to_i64(
            "trace.usage.cache_creation_tokens",
            entry.usage.cache_creation_tokens,
        )?;
        let _ = opt_u64_to_i64("trace.usage.reasoning_tokens", entry.usage.reasoning_tokens)?;
        let _ = opt_u64_to_i64("trace.usage.total_tokens", entry.usage.total_tokens)?;
        let _ = opt_u64_to_i64("trace.context_through_seq", entry.context_through_seq)?;
        let _ = opt_u64_to_i64("trace.cost_micro_usd", entry.cost_micro_usd)?;
        for call in &entry.tool_calls {
            let _ = u64_to_i64("trace.tool_calls.duration_ms", call.duration_ms)?;
        }
        for attempt in &entry.attempts {
            let _ = u64_to_i64("trace.attempts.duration_ms", attempt.duration_ms)?;
            let _ = opt_u64_to_i64("trace.attempts.first_token_ms", attempt.first_token_ms)?;
        }
    }
    Ok(())
}

fn prepare_traces_batch(entries: &[TraceEntry]) -> Result<Vec<PreparedTraceRow>, CoreError> {
    let mut prepared = Vec::with_capacity(entries.len());
    for entry in entries {
        let stop_reason_json = entry
            .stop_reason
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| CoreError::Storage {
                message: format!("序列化 Trace `{}` stop_reason 失败: {err}", entry.id),
            })?;

        // 强制落盘前脱敏，确保任何敏感密钥不会进入 tool_calls_json 或 attempts_json。
        let redacted_calls = redact::redact_tool_records(&entry.tool_calls);
        let tool_calls_json =
            serde_json::to_string(&redacted_calls).map_err(|err| CoreError::Storage {
                message: format!("序列化 Trace `{}` tool_calls 失败: {err}", entry.id),
            })?;
        let redacted_attempts: Vec<TraceAttemptRecord> = entry
            .attempts
            .iter()
            .map(|attempt| TraceAttemptRecord {
                error_message: attempt
                    .error_message
                    .as_deref()
                    .map(security_redact::redact_text),
                ..attempt.clone()
            })
            .collect();
        let attempts_json =
            serde_json::to_string(&redacted_attempts).map_err(|err| CoreError::Storage {
                message: format!("序列化 Trace `{}` attempts 失败: {err}", entry.id),
            })?;

        prepared.push(PreparedTraceRow {
            id: entry.id.clone(),
            session_id: entry.session_id.clone(),
            step_index: i64::from(entry.step_index),
            request_model: entry.request_model.clone(),
            model: entry.model.clone(),
            duration_ms: u64_to_i64("trace.duration_ms", entry.duration_ms)?,
            stop_reason_json,
            input_tokens: u64_to_i64("trace.usage.input_tokens", entry.usage.input_tokens)?,
            output_tokens: u64_to_i64("trace.usage.output_tokens", entry.usage.output_tokens)?,
            cache_read_tokens: opt_u64_to_i64(
                "trace.usage.cache_read_tokens",
                entry.usage.cache_read_tokens,
            )?,
            cache_creation_tokens: opt_u64_to_i64(
                "trace.usage.cache_creation_tokens",
                entry.usage.cache_creation_tokens,
            )?,
            reasoning_tokens: opt_u64_to_i64(
                "trace.usage.reasoning_tokens",
                entry.usage.reasoning_tokens,
            )?,
            total_tokens: opt_u64_to_i64("trace.usage.total_tokens", entry.usage.total_tokens)?,
            tool_calls_json,
            created_at_ms: entry.created_at_ms,
            turn_seq: u64_to_i64("trace.turn_seq", entry.turn_seq)?,
            run_id: entry.run_id.clone(),
            status: entry.status.as_str(),
            // 错误文本可能内联上游返回的凭据或带签名 URL，落盘前同规则脱敏。
            error: entry.error.as_deref().map(security_redact::redact_text),
            first_token_ms: opt_u64_to_i64("trace.first_token_ms", entry.first_token_ms)?,
            model_duration_ms: opt_u64_to_i64("trace.model_duration_ms", entry.model_duration_ms)?,
            context_through_seq: opt_u64_to_i64(
                "trace.context_through_seq",
                entry.context_through_seq,
            )?,
            context_hard_truncated: i64::from(entry.context_hard_truncated),
            context_compaction_id: entry.context_compaction_id.clone(),
            context_fingerprint: entry.context_fingerprint.clone(),
            cost_micro_usd: opt_u64_to_i64("trace.cost_micro_usd", entry.cost_micro_usd)?,
            attempts_json,
        });
    }
    Ok(prepared)
}

pub(crate) fn append_traces_sync(
    conn: &mut Connection,
    session_id: &str,
    entries: &[TraceEntry],
) -> Result<(), CoreError> {
    let prepared = prepare_traces_batch(entries)?;
    let batch_max_ts = prepared
        .iter()
        .map(|t| t.created_at_ms)
        .max()
        .ok_or_else(|| CoreError::Internal {
            message: "非空 Trace 批缺少时间戳".into(),
        })?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启 Trace 写入事务失败: {err}"),
        })?;

    {
        let mut insert_stmt = tx
            .prepare(
                "INSERT INTO traces (
                    id, session_id, step_index, request_model, model, duration_ms, stop_reason_json,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                    turn_seq, run_id, status, error, first_token_ms, model_duration_ms,
                    context_through_seq, context_hard_truncated, context_compaction_id,
                    context_fingerprint, cost_micro_usd, attempts_json
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27
                 )",
            )
            .map_err(|err| CoreError::Storage {
                message: format!("准备 Trace 插入语句失败: {err}"),
            })?;

        for item in &prepared {
            insert_stmt
                .execute(params![
                    item.id,
                    item.session_id,
                    item.step_index,
                    item.request_model,
                    item.model,
                    item.duration_ms,
                    item.stop_reason_json,
                    item.input_tokens,
                    item.output_tokens,
                    item.cache_read_tokens,
                    item.cache_creation_tokens,
                    item.reasoning_tokens,
                    item.total_tokens,
                    item.tool_calls_json,
                    item.created_at_ms,
                    item.turn_seq,
                    item.run_id,
                    item.status,
                    item.error,
                    item.first_token_ms,
                    item.model_duration_ms,
                    item.context_through_seq,
                    item.context_hard_truncated,
                    item.context_compaction_id,
                    item.context_fingerprint,
                    item.cost_micro_usd,
                    item.attempts_json,
                ])
                .map_err(|err| CoreError::Storage {
                    message: format!("写入 Trace `{}` 失败: {err}", item.id),
                })?;
        }
    }

    let affected = tx
        .execute(
            "UPDATE sessions
             SET updated_at_ms = MAX(updated_at_ms, ?1)
             WHERE id = ?2",
            params![batch_max_ts, session_id],
        )
        .map_err(|err| CoreError::Storage {
            message: format!("更新会话 `{session_id}` updated_at_ms 失败: {err}"),
        })?;
    if affected != 1 {
        return Err(CoreError::Storage {
            message: format!(
                "更新会话 `{session_id}` updated_at_ms 异常：预期影响 1 行，实际 {affected} 行"
            ),
        });
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交 Trace 写入事务失败: {err}"),
    })?;
    Ok(())
}

pub(crate) fn load_traces_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<TraceEntry>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                id, session_id, step_index, request_model, model, duration_ms, stop_reason_json,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                turn_seq, run_id, status, error, first_token_ms, model_duration_ms,
                context_through_seq, context_hard_truncated, context_compaction_id,
                context_fingerprint, cost_micro_usd, attempts_json
             FROM traces
             WHERE session_id = ?1
             ORDER BY turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备 Trace 查询失败: {err}"),
        })?;
    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok(RawTraceRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                step_index: row.get(2)?,
                request_model: row.get(3)?,
                model: row.get(4)?,
                duration_ms: row.get(5)?,
                stop_reason_json: row.get(6)?,
                input_tokens: row.get(7)?,
                output_tokens: row.get(8)?,
                cache_read_tokens: row.get(9)?,
                cache_creation_tokens: row.get(10)?,
                reasoning_tokens: row.get(11)?,
                total_tokens: row.get(12)?,
                tool_calls_json: row.get(13)?,
                created_at_ms: row.get(14)?,
                turn_seq: row.get(15)?,
                run_id: row.get(16)?,
                status: row.get(17)?,
                error: row.get(18)?,
                first_token_ms: row.get(19)?,
                model_duration_ms: row.get(20)?,
                context_through_seq: row.get(21)?,
                context_hard_truncated: row.get(22)?,
                context_compaction_id: row.get(23)?,
                context_fingerprint: row.get(24)?,
                cost_micro_usd: row.get(25)?,
                attempts_json: row.get(26)?,
            })
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行 Trace 查询失败: {err}"),
        })?;

    let mut entries = Vec::new();
    for row in rows {
        let raw = row.map_err(|err| CoreError::Storage {
            message: format!("读取 Trace 行失败: {err}"),
        })?;
        entries.push(decode_trace_row(raw)?);
    }
    Ok(entries)
}

fn decode_trace_row(raw: RawTraceRow) -> Result<TraceEntry, CoreError> {
    let step_index = i64_to_u32("traces.step_index", raw.step_index)?;
    let duration_ms = i64_to_u64("traces.duration_ms", raw.duration_ms)?;
    let stop_reason: Option<StopReason> = raw
        .stop_reason_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| CoreError::Storage {
            message: format!("反序列化 Trace `{}` stop_reason 失败: {err}", raw.id),
        })?;
    let tool_calls: Vec<TraceToolRecord> =
        serde_json::from_str(&raw.tool_calls_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化 Trace `{}` tool_calls 失败: {err}", raw.id),
        })?;
    let attempts: Vec<TraceAttemptRecord> =
        serde_json::from_str(&raw.attempts_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化 Trace `{}` attempts 失败: {err}", raw.id),
        })?;
    let usage = TokenUsage {
        input_tokens: i64_to_u64("traces.input_tokens", raw.input_tokens)?,
        output_tokens: i64_to_u64("traces.output_tokens", raw.output_tokens)?,
        cache_read_tokens: raw
            .cache_read_tokens
            .map(|v| i64_to_u64("traces.cache_read_tokens", v))
            .transpose()?,
        cache_creation_tokens: raw
            .cache_creation_tokens
            .map(|v| i64_to_u64("traces.cache_creation_tokens", v))
            .transpose()?,
        reasoning_tokens: raw
            .reasoning_tokens
            .map(|v| i64_to_u64("traces.reasoning_tokens", v))
            .transpose()?,
        total_tokens: raw
            .total_tokens
            .map(|v| i64_to_u64("traces.total_tokens", v))
            .transpose()?,
    };
    let status = TraceStepStatus::parse(&raw.status).ok_or_else(|| CoreError::Storage {
        message: format!(
            "Trace `{}` 的 status 取值 `{}` 无法识别",
            raw.id, raw.status
        ),
    })?;
    let turn_seq = i64_to_u64("traces.turn_seq", raw.turn_seq)?;
    let first_token_ms = raw
        .first_token_ms
        .map(|v| i64_to_u64("traces.first_token_ms", v))
        .transpose()?;
    let model_duration_ms = raw
        .model_duration_ms
        .map(|v| i64_to_u64("traces.model_duration_ms", v))
        .transpose()?;
    let context_through_seq = raw
        .context_through_seq
        .map(|v| i64_to_u64("traces.context_through_seq", v))
        .transpose()?;
    let cost_micro_usd = raw
        .cost_micro_usd
        .map(|v| i64_to_u64("traces.cost_micro_usd", v))
        .transpose()?;
    let context_hard_truncated = match raw.context_hard_truncated {
        0 => false,
        1 => true,
        other => {
            return Err(CoreError::Storage {
                message: format!(
                    "Trace `{}` 的 context_hard_truncated 取值非法: {other}",
                    raw.id
                ),
            });
        }
    };
    Ok(TraceEntry {
        id: raw.id,
        session_id: raw.session_id,
        run_id: raw.run_id,
        turn_seq,
        step_index,
        status,
        error: raw.error,
        request_model: raw.request_model,
        model: raw.model,
        duration_ms,
        first_token_ms,
        model_duration_ms,
        stop_reason,
        usage,
        tool_calls,
        context_through_seq,
        context_hard_truncated,
        context_compaction_id: raw.context_compaction_id,
        context_fingerprint: raw.context_fingerprint,
        cost_micro_usd,
        attempts,
        created_at_ms: raw.created_at_ms,
    })
}
