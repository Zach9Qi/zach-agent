//! 显式回合终态记录的校验、脱敏覆盖写入与按轮读取（ADR-0024 第 2 节）。

use agent_core::{CoreError, RunOutcome, TurnOutcomeRecord};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::snapshots::{i64_to_u64, u64_to_i64, validate_non_empty};

pub(crate) struct PreparedTurnOutcomeRow {
    session_id: String,
    turn_seq: i64,
    run_id: String,
    outcome_kind: &'static str,
    error: Option<String>,
    finished_at_ms: i64,
}

struct RawTurnOutcomeRow {
    session_id: String,
    turn_seq: i64,
    run_id: String,
    outcome_kind: String,
    error: Option<String>,
    finished_at_ms: i64,
}

pub(crate) fn prepare_turn_outcome(
    record: &TurnOutcomeRecord,
) -> Result<PreparedTurnOutcomeRow, CoreError> {
    validate_non_empty("turn_outcome.session_id", &record.session_id)?;
    validate_non_empty("turn_outcome.run_id", &record.run_id)?;
    let turn_seq = u64_to_i64("turn_outcome.turn_seq", record.turn_seq)?;
    let (outcome_kind, error) = match &record.outcome {
        RunOutcome::Completed => ("completed", None),
        RunOutcome::Cancelled => ("cancelled", None),
        RunOutcome::MaxStepsExceeded => ("max_steps_exceeded", None),
        // 失败文本可能包含上游凭据或敏感 URL，落盘前强制经 security_redact::redact_text 脱敏。
        RunOutcome::Failed { error } => ("failed", Some(security_redact::redact_text(error))),
    };
    Ok(PreparedTurnOutcomeRow {
        session_id: record.session_id.clone(),
        turn_seq,
        run_id: record.run_id.clone(),
        outcome_kind,
        error,
        finished_at_ms: record.finished_at_ms,
    })
}

pub(crate) fn record_turn_outcome_sync(
    conn: &mut Connection,
    prepared: &PreparedTurnOutcomeRow,
) -> Result<(), CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启回合终态写入事务失败: {err}"),
        })?;

    tx.execute(
        "INSERT INTO turn_outcomes (
            session_id, turn_seq, run_id, outcome_kind, error, finished_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(session_id, turn_seq) DO UPDATE SET
            run_id = excluded.run_id,
            outcome_kind = excluded.outcome_kind,
            error = excluded.error,
            finished_at_ms = excluded.finished_at_ms",
        params![
            prepared.session_id,
            prepared.turn_seq,
            prepared.run_id,
            prepared.outcome_kind,
            prepared.error,
            prepared.finished_at_ms,
        ],
    )
    .map_err(|err| CoreError::Storage {
        message: format!(
            "写入会话 `{}` 第 {} 轮终态失败: {err}",
            prepared.session_id, prepared.turn_seq
        ),
    })?;

    let affected = tx
        .execute(
            "UPDATE sessions
             SET updated_at_ms = MAX(updated_at_ms, ?1)
             WHERE id = ?2",
            params![prepared.finished_at_ms, prepared.session_id],
        )
        .map_err(|err| CoreError::Storage {
            message: format!(
                "更新会话 `{}` updated_at_ms 失败: {err}",
                prepared.session_id
            ),
        })?;
    if affected != 1 {
        return Err(CoreError::Storage {
            message: format!(
                "更新会话 `{}` updated_at_ms 异常：预期影响 1 行，实际 {affected} 行",
                prepared.session_id
            ),
        });
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交回合终态写入事务失败: {err}"),
    })?;
    Ok(())
}

pub(crate) fn load_turn_outcomes_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<TurnOutcomeRecord>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT session_id, turn_seq, run_id, outcome_kind, error, finished_at_ms
             FROM turn_outcomes
             WHERE session_id = ?1
             ORDER BY turn_seq ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备回合终态查询失败: {err}"),
        })?;

    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok(RawTurnOutcomeRow {
                session_id: row.get(0)?,
                turn_seq: row.get(1)?,
                run_id: row.get(2)?,
                outcome_kind: row.get(3)?,
                error: row.get(4)?,
                finished_at_ms: row.get(5)?,
            })
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行回合终态查询失败: {err}"),
        })?;

    let mut records = Vec::new();
    for row in rows {
        let raw = row.map_err(|err| CoreError::Storage {
            message: format!("读取回合终态行失败: {err}"),
        })?;
        records.push(decode_turn_outcome_row(raw)?);
    }
    Ok(records)
}

fn decode_turn_outcome_row(raw: RawTurnOutcomeRow) -> Result<TurnOutcomeRecord, CoreError> {
    let turn_seq = i64_to_u64("turn_outcomes.turn_seq", raw.turn_seq)?;
    let outcome = match raw.outcome_kind.as_str() {
        "completed" => RunOutcome::Completed,
        "cancelled" => RunOutcome::Cancelled,
        "max_steps_exceeded" => RunOutcome::MaxStepsExceeded,
        "failed" => {
            let error = raw.error.ok_or_else(|| CoreError::Storage {
                message: format!(
                    "回合终态 (`{}`, {}) 为 failed 但缺少 error 字段",
                    raw.session_id, turn_seq
                ),
            })?;
            RunOutcome::Failed { error }
        }
        other => {
            return Err(CoreError::Storage {
                message: format!(
                    "回合终态 (`{}`, {}) 的 outcome_kind `{other}` 无法识别",
                    raw.session_id, turn_seq
                ),
            });
        }
    };
    Ok(TurnOutcomeRecord {
        session_id: raw.session_id,
        turn_seq,
        run_id: raw.run_id,
        outcome,
        finished_at_ms: raw.finished_at_ms,
    })
}
