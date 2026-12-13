//! 第 2 层安全切点规划：保留尾部原文预算、优先用户轮次边界、支持超大单轮原子组切分且严禁拆散工具配对。

use agent_core::{CompactionRecord, CompactionTriggerKind, StoredMessage};

use crate::estimate::{ImageTokenContext, estimate_message_tokens_for};
use crate::prune::{has_tool_use, is_tool_result_carrier, is_valid_user_anchor};

/// 第 2 层安全切分规划结果：严格保证 `anchor_turn_seq <= source_max_seq < first_kept_seq`。
#[derive(Debug, Clone)]
pub(crate) struct CompactionPlan<'a> {
    pub to_summarize: &'a [StoredMessage],
    pub kept: &'a [StoredMessage],
    pub anchor_turn_seq: u64,
    pub source_max_seq: u64,
    pub first_kept_seq: u64,
}

#[derive(Debug, Clone, Copy)]
struct CandidateCut {
    idx: usize,
    is_turn_boundary: bool,
    anchor_turn_seq: u64,
}

fn find_anchor_turn_seq(sorted_history: &[StoredMessage], source_max_seq: u64) -> Option<u64> {
    sorted_history
        .iter()
        .rev()
        .find(|m| m.seq <= source_max_seq && is_valid_user_anchor(&m.message))
        .map(|m| m.seq)
}

/// 在已按 `seq` 升序排列的完整会话历史中规划第 2 层安全摘要切点。
///
/// 返回 `None` 表示当前未压缩区间不存在既不破坏工具配对、又满足语义保留策略的合法切点。
pub(crate) fn plan_compaction<'a>(
    sorted_history: &'a [StoredMessage],
    latest_compaction: Option<&CompactionRecord>,
    window: u64,
    trigger_kind: CompactionTriggerKind,
    keep_recent_tokens_cap: u64,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> Option<CompactionPlan<'a>> {
    let min_kept_seq = latest_compaction.map_or(0, |cp| cp.first_kept_seq);
    let active_start = sorted_history.partition_point(|m| m.seq < min_kept_seq);
    let active = &sorted_history[active_start..];
    if active.len() < 2 {
        return None;
    }

    // 计算原子单元边界（每个 Assistant[ToolUse] 必须与其紧随连续工具结果承载消息位于同一原子单元）。
    let mut atomic_boundaries = Vec::new();
    let mut pos = 0usize;
    while pos < active.len() {
        if pos > 0 {
            atomic_boundaries.push(pos);
        }
        let msg = &active[pos].message;
        if msg.role == agent_core::Role::Assistant && has_tool_use(msg) {
            let mut end = pos + 1;
            while end < active.len() && is_tool_result_carrier(&active[end].message) {
                end += 1;
            }
            pos = end;
        } else {
            pos += 1;
        }
    }

    let mut candidates = Vec::with_capacity(atomic_boundaries.len());
    for idx in atomic_boundaries {
        let source_max_seq = active[idx - 1].seq;
        let first_kept_seq = active[idx].seq;
        if source_max_seq >= first_kept_seq {
            continue;
        }
        let Some(anchor_turn_seq) = find_anchor_turn_seq(sorted_history, source_max_seq) else {
            continue;
        };
        let is_turn_boundary = is_valid_user_anchor(&active[idx].message);
        candidates.push(CandidateCut {
            idx,
            is_turn_boundary,
            anchor_turn_seq,
        });
    }

    if candidates.is_empty() {
        return None;
    }

    // 预计算每个下标起始尾部的 Token 累计值。
    let mut suffix_tokens = vec![0u64; active.len() + 1];
    for idx in (0..active.len()).rev() {
        suffix_tokens[idx] = suffix_tokens[idx + 1]
            .saturating_add(estimate_message_tokens_for(&active[idx].message, img_ctx));
    }
    let total_active_tokens = suffix_tokens[0];
    let keep_recent = keep_recent_tokens_cap
        .min(u64::try_from((u128::from(window) * 15) / 100).unwrap_or(u64::MAX));

    let chosen = select_candidate_cut(
        &candidates,
        &suffix_tokens,
        total_active_tokens,
        keep_recent,
        trigger_kind,
    )?;

    let to_summarize = &active[..chosen.idx];
    let kept = &active[chosen.idx..];
    Some(CompactionPlan {
        to_summarize,
        kept,
        anchor_turn_seq: chosen.anchor_turn_seq,
        source_max_seq: to_summarize.last()?.seq,
        first_kept_seq: kept.first()?.seq,
    })
}

fn select_candidate_cut(
    candidates: &[CandidateCut],
    suffix_tokens: &[u64],
    total_active_tokens: u64,
    keep_recent: u64,
    trigger_kind: CompactionTriggerKind,
) -> Option<CandidateCut> {
    let turn_cuts: Vec<CandidateCut> = candidates
        .iter()
        .copied()
        .filter(|c| c.is_turn_boundary)
        .collect();

    if !turn_cuts.is_empty() {
        if trigger_kind == CompactionTriggerKind::Auto && total_active_tokens <= keep_recent {
            return None;
        }
        if let Some(best) = turn_cuts
            .iter()
            .rev()
            .find(|c| suffix_tokens[c.idx] >= keep_recent)
        {
            return Some(*best);
        }
        // 当尾部各轮累计仍小于 keep_recent（包含 Manual 短会话 >= 2 轮或首轮超大尾轮较短），保留最新 1 轮。
        return turn_cuts.last().copied();
    }

    // 单轮超长场景：仅存在轮内原子工具组切点。
    if trigger_kind != CompactionTriggerKind::OverflowRecovery && total_active_tokens <= keep_recent
    {
        return None;
    }
    if let Some(best) = candidates
        .iter()
        .rev()
        .find(|c| suffix_tokens[c.idx] >= keep_recent)
    {
        return Some(*best);
    }
    if trigger_kind == CompactionTriggerKind::OverflowRecovery {
        return candidates.last().copied();
    }
    None
}
