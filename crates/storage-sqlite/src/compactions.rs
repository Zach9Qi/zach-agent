//! 会话压缩检查点（`session_compactions`）的校验、脱敏、落盘与按序加载（ADR-0025 第 4 节）。

use agent_core::{CompactionDetails, CompactionRecord, CoreError};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::snapshots::{i64_to_u64, u64_to_i64};

pub(crate) struct PreparedCompactionRow {
    id: String,
    session_id: String,
    anchor_turn_seq: i64,
    source_max_seq: i64,
    first_kept_seq: i64,
    summary_text: String,
    details_json: String,
    created_at_ms: i64,
}

struct RawCompactionRow {
    id: String,
    session_id: String,
    anchor_turn_seq: i64,
    source_max_seq: i64,
    first_kept_seq: i64,
    summary_text: String,
    details_json: String,
    created_at_ms: i64,
}

pub(crate) fn prepare_compaction(
    record: &CompactionRecord,
) -> Result<PreparedCompactionRow, CoreError> {
    record.validate()?;
    let anchor_turn_seq = u64_to_i64("compaction.anchor_turn_seq", record.anchor_turn_seq)?;
    let source_max_seq = u64_to_i64("compaction.source_max_seq", record.source_max_seq)?;
    let first_kept_seq = u64_to_i64("compaction.first_kept_seq", record.first_kept_seq)?;

    // 摘要正文与用户保留重点可能含对话中出现的敏感凭据，落盘前统一经 security_redact 脱敏。
    let summary_text = security_redact::redact_text(&record.summary_text);
    let mut details = record.details.clone();
    details.focus_prompt = details
        .focus_prompt
        .as_deref()
        .map(security_redact::redact_text);
    let details_json = serde_json::to_string(&details).map_err(|err| CoreError::Storage {
        message: format!("序列化压缩检查点 `{}` details 失败: {err}", record.id),
    })?;

    Ok(PreparedCompactionRow {
        id: record.id.clone(),
        session_id: record.session_id.clone(),
        anchor_turn_seq,
        source_max_seq,
        first_kept_seq,
        summary_text,
        details_json,
        created_at_ms: record.created_at_ms,
    })
}

pub(crate) fn append_compaction_sync(
    conn: &mut Connection,
    prepared: &PreparedCompactionRow,
) -> Result<(), CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启压缩检查点写入事务失败: {err}"),
        })?;

    tx.execute(
        "INSERT INTO session_compactions (
            id, session_id, anchor_turn_seq, source_max_seq, first_kept_seq,
            summary_text, details_json, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            prepared.id,
            prepared.session_id,
            prepared.anchor_turn_seq,
            prepared.source_max_seq,
            prepared.first_kept_seq,
            prepared.summary_text,
            prepared.details_json,
            prepared.created_at_ms,
        ],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("写入压缩检查点 `{}` 失败: {err}", prepared.id),
    })?;

    let affected = tx
        .execute(
            "UPDATE sessions
             SET updated_at_ms = MAX(updated_at_ms, ?1)
             WHERE id = ?2",
            params![prepared.created_at_ms, prepared.session_id],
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
        message: format!("提交压缩检查点写入事务失败: {err}"),
    })?;
    Ok(())
}

pub(crate) fn load_compactions_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<CompactionRecord>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                id, session_id, anchor_turn_seq, source_max_seq, first_kept_seq,
                summary_text, details_json, created_at_ms
             FROM session_compactions
             WHERE session_id = ?1
             ORDER BY first_kept_seq ASC, created_at_ms ASC, id ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备压缩检查点查询失败: {err}"),
        })?;

    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok(RawCompactionRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                anchor_turn_seq: row.get(2)?,
                source_max_seq: row.get(3)?,
                first_kept_seq: row.get(4)?,
                summary_text: row.get(5)?,
                details_json: row.get(6)?,
                created_at_ms: row.get(7)?,
            })
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行压缩检查点查询失败: {err}"),
        })?;

    let mut records = Vec::new();
    for row in rows {
        let raw = row.map_err(|err| CoreError::Storage {
            message: format!("读取压缩检查点行失败: {err}"),
        })?;
        records.push(decode_compaction_row(raw)?);
    }
    Ok(records)
}

fn decode_compaction_row(raw: RawCompactionRow) -> Result<CompactionRecord, CoreError> {
    let anchor_turn_seq = i64_to_u64("session_compactions.anchor_turn_seq", raw.anchor_turn_seq)?;
    let source_max_seq = i64_to_u64("session_compactions.source_max_seq", raw.source_max_seq)?;
    let first_kept_seq = i64_to_u64("session_compactions.first_kept_seq", raw.first_kept_seq)?;
    let details: CompactionDetails =
        serde_json::from_str(&raw.details_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化压缩检查点 `{}` details 失败: {err}", raw.id),
        })?;
    let record = CompactionRecord {
        id: raw.id,
        session_id: raw.session_id,
        anchor_turn_seq,
        source_max_seq,
        first_kept_seq,
        summary_text: raw.summary_text,
        details,
        created_at_ms: raw.created_at_ms,
    };
    record.validate().map_err(|err| CoreError::Storage {
        message: format!("压缩检查点 `{}` 数据损坏: {err}", record.id),
    })?;
    Ok(record)
}
