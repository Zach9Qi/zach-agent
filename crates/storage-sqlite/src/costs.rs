//! 会话级微美元费用聚合查询（覆盖 `traces.cost_micro_usd` 与 `session_compactions.details_json`）。

use std::collections::HashMap;

use agent_core::{CompactionDetails, CoreError, sum_recorded_cost_micro_usd};
use rusqlite::{Connection, params};

use crate::snapshots::i64_to_u64;

fn decode_compaction_cost(id: &str, details_json: &str) -> Result<Option<u64>, CoreError> {
    let details: CompactionDetails =
        serde_json::from_str(details_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化压缩检查点 `{id}` details 失败: {err}"),
        })?;
    Ok(details.cost_micro_usd)
}

fn accumulate_cost(totals: &mut HashMap<String, u64>, session_id: String, cost: u64) {
    let entry = totals.entry(session_id).or_insert(0);
    *entry = entry.saturating_add(cost);
}

pub(crate) fn load_session_cost_micro_usd_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<u64>, CoreError> {
    let mut costs = Vec::new();
    let mut trace_stmt = conn
        .prepare(
            "SELECT cost_micro_usd
             FROM traces
             WHERE session_id = ?1 AND cost_micro_usd IS NOT NULL",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备会话费用查询失败: {err}"),
        })?;
    let trace_rows = trace_stmt
        .query_map(params![session_id], |row| row.get::<_, i64>(0))
        .map_err(|err| CoreError::Storage {
            message: format!("执行会话 Trace 费用查询失败: {err}"),
        })?;
    for row in trace_rows {
        let raw = row.map_err(|err| CoreError::Storage {
            message: format!("读取会话 Trace 费用行失败: {err}"),
        })?;
        costs.push(i64_to_u64("traces.cost_micro_usd", raw)?);
    }

    let mut cmp_stmt = conn
        .prepare(
            "SELECT id, details_json
             FROM session_compactions
             WHERE session_id = ?1",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备会话压缩费用查询失败: {err}"),
        })?;
    let cmp_rows = cmp_stmt
        .query_map(params![session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行会话压缩费用查询失败: {err}"),
        })?;
    for row in cmp_rows {
        let (id, details_json) = row.map_err(|err| CoreError::Storage {
            message: format!("读取会话压缩费用行失败: {err}"),
        })?;
        if let Some(cost) = decode_compaction_cost(&id, &details_json)? {
            costs.push(cost);
        }
    }

    Ok(sum_recorded_cost_micro_usd(costs))
}

pub(crate) fn load_all_session_costs_micro_usd_sync(
    conn: &Connection,
) -> Result<HashMap<String, u64>, CoreError> {
    let mut totals: HashMap<String, u64> = HashMap::new();
    let mut trace_stmt = conn
        .prepare(
            "SELECT session_id, cost_micro_usd
             FROM traces
             WHERE cost_micro_usd IS NOT NULL",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备批量 Trace 费用查询失败: {err}"),
        })?;
    let trace_rows = trace_stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行批量 Trace 费用查询失败: {err}"),
        })?;
    for row in trace_rows {
        let (sid, raw) = row.map_err(|err| CoreError::Storage {
            message: format!("读取批量 Trace 费用行失败: {err}"),
        })?;
        accumulate_cost(&mut totals, sid, i64_to_u64("traces.cost_micro_usd", raw)?);
    }

    let mut cmp_stmt = conn
        .prepare(
            "SELECT session_id, id, details_json
             FROM session_compactions",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备批量压缩费用查询失败: {err}"),
        })?;
    let cmp_rows = cmp_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行批量压缩费用查询失败: {err}"),
        })?;
    for row in cmp_rows {
        let (sid, id, details_json) = row.map_err(|err| CoreError::Storage {
            message: format!("读取批量压缩费用行失败: {err}"),
        })?;
        if let Some(cost) = decode_compaction_cost(&id, &details_json)? {
            accumulate_cost(&mut totals, sid, cost);
        }
    }

    Ok(totals)
}
