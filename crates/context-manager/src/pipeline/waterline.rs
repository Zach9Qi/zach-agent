//! 第 0 层混合水位观测、检查点摘要锚点重构、第 1 层调度与第 3 层降级衔接。

use std::collections::BTreeMap;

use agent_core::{
    ActiveSkillReinjection, CompactionRecord, ContentBlock, ContextInput, ContextTelemetry,
    ContextTokenBreakdown, ContextUsageSource, CoreError, Message, PostModelContextInput,
    PreparedContext, Role, StoredMessage, compute_input_budget,
};

use crate::config::{
    ContextManagerConfig, DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
    MAX_AUTO_COMPACT_THRESHOLD_PERCENT, MIN_AUTO_COMPACT_THRESHOLD_PERCENT,
    effective_budget_config,
};
use crate::estimate::{
    ImageTokenContext, compute_estimated_breakdown, estimate_message_tokens_for,
    normalize_breakdown_to_total,
};
use crate::prune::{SequencedMessage, apply_hard_truncate_with_origin, sanitize_sequenced_history};

use super::active_skills::select_and_format_active_skills;
use super::micro_prune::{MicroPruneOutcome, apply_micro_prune, compute_latest_step_start_idx};

/// 根据检查点记录与授权技能正文映射合成首条 `Role::User` 摘要锚点正文（第 0 层送模与第 2 层计算 `tokens_after` 共用）。
pub(super) fn format_summary_anchor_message(
    record: &CompactionRecord,
    authorized_skill_contents: &BTreeMap<String, ActiveSkillReinjection>,
) -> Message {
    let mut sections = format!(
        "<conversation_summary checkpoint=\"{}\" through_seq=\"{}\" first_kept_seq=\"{}\">\n{}\n</conversation_summary>",
        record.id, record.source_max_seq, record.first_kept_seq, record.summary_text
    );
    let read_files = &record.details.read_files;
    let modified_files = &record.details.modified_files;
    if !read_files.is_empty() || !modified_files.is_empty() {
        sections.push_str("\n<workspace_files>");
        if !modified_files.is_empty() {
            sections.push_str("\nmodified: ");
            sections.push_str(&modified_files.join(", "));
        }
        if !read_files.is_empty() {
            sections.push_str("\nread_only: ");
            sections.push_str(&read_files.join(", "));
        }
        sections.push_str("\n</workspace_files>");
    }
    let (_, active_skills_block) = select_and_format_active_skills(
        &record.details.active_skill_ids,
        authorized_skill_contents,
    );
    if let Some(block) = active_skills_block {
        sections.push('\n');
        sections.push_str(&block);
    }
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text { text: sections }],
    }
}

/// 按检查点 `first_kept_seq` 切片历史并拼接合成摘要锚点（保留每条消息原始 `seq` 以便增量核算）。
pub(super) fn assemble_sequenced_messages(
    mut history: Vec<StoredMessage>,
    latest_compaction: Option<&CompactionRecord>,
    authorized_skill_contents: &BTreeMap<String, ActiveSkillReinjection>,
) -> Vec<SequencedMessage> {
    history.sort_by_key(|m| m.seq);
    let min_kept_seq = latest_compaction.map_or(0, |cp| cp.first_kept_seq);
    let mut out = Vec::with_capacity(history.len() + usize::from(latest_compaction.is_some()));
    if let Some(cp) = latest_compaction {
        out.push(SequencedMessage {
            seq: None,
            message: format_summary_anchor_message(cp, authorized_skill_contents),
        });
    }
    for item in history {
        if item.seq >= min_kept_seq {
            out.push(SequencedMessage {
                seq: Some(item.seq),
                message: item.message,
            });
        }
    }
    out
}

pub(super) fn compute_auto_compact_threshold(
    input_budget: u64,
    config: &ContextManagerConfig,
    threshold_override: Option<u8>,
) -> u64 {
    let pct = u64::from(
        threshold_override
            .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT)
            .clamp(
                MIN_AUTO_COMPACT_THRESHOLD_PERCENT,
                MAX_AUTO_COMPACT_THRESHOLD_PERCENT,
            ),
    );
    let pct_limit =
        u64::try_from((u128::from(input_budget) * u128::from(pct)) / 100).unwrap_or(u64::MAX);
    // 在极小测试窗口上将 compact_buffer 上限按 input_budget / 5 缩放，避免阈值塌缩为 1，
    // 在常规窗口（>= 82k）完整保留 DEFAULT_COMPACT_BUFFER_TOKENS（16_384）。
    let scaled_buffer = config.compact_buffer_tokens.min(input_budget / 5);
    let buffer_limit = input_budget.saturating_sub(scaled_buffer);
    pct_limit.min(buffer_limit).max(1)
}

#[derive(Clone, Copy)]
struct BudgetEnvelope {
    window: u64,
    window_tokens_known: bool,
    input_budget: u64,
    threshold: u64,
}

fn resolve_budget_envelope(
    config: &ContextManagerConfig,
    max_context_tokens: Option<u64>,
    window_tokens_known: Option<bool>,
    max_output_tokens: Option<u64>,
    auto_compact_threshold_percent: Option<u8>,
) -> Result<BudgetEnvelope, CoreError> {
    let window = max_context_tokens.unwrap_or(config.budget.default_context_window);
    let window_tokens_known = window_tokens_known.unwrap_or(max_context_tokens.is_some());
    let effective_budget = effective_budget_config(&config.budget, max_output_tokens);
    let input_budget = compute_input_budget(window, &effective_budget)?;
    let threshold =
        compute_auto_compact_threshold(input_budget, config, auto_compact_threshold_percent);
    Ok(BudgetEnvelope {
        window,
        window_tokens_known,
        input_budget,
        threshold,
    })
}

fn is_micro_prune_text_cap_tightened(
    config: &ContextManagerConfig,
    applied_text_prune: bool,
    input_budget: u64,
) -> bool {
    applied_text_prune
        && (config.micro_prune_soft_cap_tokens.min(input_budget / 3)
            < config.micro_prune_soft_cap_tokens)
}

fn has_newly_pruned_image_at_anchor(
    cleaned: &[SequencedMessage],
    pruned_image_seqs: &[u64],
    through_seq: u64,
) -> bool {
    if pruned_image_seqs.is_empty() {
        return false;
    }
    let Some(anchor_pos) = cleaned
        .iter()
        .position(|item| item.seq == Some(through_seq))
    else {
        return true;
    };
    // 依据 agent-core 的 through_seq 语义，它记录该步模型调用产出的 Role::Assistant 消息序号；
    // 模型当次真正看到的输入仅为严格早于该产出消息的前缀（seq < through_seq）。
    let anchor_input = if cleaned[anchor_pos].message.role == Role::Assistant {
        &cleaned[..anchor_pos]
    } else {
        &cleaned[..=anchor_pos]
    };
    let anchor_latest_step_start_idx = compute_latest_step_start_idx(anchor_input);
    pruned_image_seqs.iter().any(|&seq| {
        anchor_input
            .iter()
            .position(|item| item.seq == Some(seq))
            .is_some_and(|idx| idx >= anchor_latest_step_start_idx)
    })
}

fn build_telemetry(
    used_tokens: u64,
    breakdown: ContextTokenBreakdown,
    envelope: BudgetEnvelope,
    usage_source: ContextUsageSource,
    compaction_recommended: bool,
    applied_micro_prune: bool,
    applied_hard_truncate: bool,
) -> ContextTelemetry {
    debug_assert_eq!(breakdown.total(), used_tokens);
    ContextTelemetry {
        used_tokens,
        breakdown,
        window_tokens: envelope.window,
        window_tokens_known: envelope.window_tokens_known,
        input_budget_tokens: envelope.input_budget,
        auto_compact_threshold_tokens: envelope.threshold,
        usage_source,
        compaction_recommended,
        applied_micro_prune,
        applied_hard_truncate,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_pre_truncate_waterline(
    config: &ContextManagerConfig,
    cleaned: &[SequencedMessage],
    latest_compaction: Option<&CompactionRecord>,
    last_usage: Option<agent_core::LastStepUsage>,
    micro_prune_outcome: &MicroPruneOutcome,
    offline: ContextTokenBreakdown,
    input_budget: u64,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> (ContextUsageSource, u64, ContextTokenBreakdown) {
    let min_kept_seq = latest_compaction.map_or(0, |cp| cp.first_kept_seq);
    let exact_usage = last_usage.filter(|u| {
        u.input_tokens > 0
            && u.through_seq >= min_kept_seq
            && cleaned.iter().any(|item| item.seq == Some(u.through_seq))
            && !has_newly_pruned_image_at_anchor(
                cleaned,
                &micro_prune_outcome.pruned_image_seqs,
                u.through_seq,
            )
    });
    let micro_prune_cap_tightened =
        is_micro_prune_text_cap_tightened(config, micro_prune_outcome.applied_text, input_budget);
    let Some(anchor) = exact_usage else {
        return (ContextUsageSource::Estimated, offline.total(), offline);
    };
    let mut has_delta_messages = false;
    let mut delta_tokens = 0u64;
    for item in cleaned {
        if item.seq.is_some_and(|seq| seq > anchor.through_seq) {
            has_delta_messages = true;
            delta_tokens =
                delta_tokens.saturating_add(estimate_message_tokens_for(&item.message, img_ctx));
        }
    }
    let carried_output_tokens = anchor.output_tokens.saturating_sub(anchor.reasoning_tokens);
    let total = anchor
        .input_tokens
        .saturating_add(carried_output_tokens)
        .saturating_add(delta_tokens);
    let source = if !has_delta_messages && !micro_prune_cap_tightened {
        ContextUsageSource::Exact
    } else {
        ContextUsageSource::ExactPlusDelta
    };
    (source, total, normalize_breakdown_to_total(offline, total))
}

/// 第 0、1、3 层上下文准备与水位评估主入口（第 2 层 `Context::compact` 由运行时按推荐或超窗信号触发）。
pub(crate) fn prepare_context(
    config: &ContextManagerConfig,
    input: ContextInput,
) -> Result<PreparedContext, CoreError> {
    let envelope = resolve_budget_envelope(
        config,
        input.max_context_tokens,
        input.window_tokens_known,
        input.max_output_tokens,
        input.auto_compact_threshold_percent,
    )?;
    let input_budget = envelope.input_budget;
    let threshold = envelope.threshold;
    let auto_compact_enabled = input.auto_compact_enabled.unwrap_or(false);

    let ContextInput {
        protocol,
        model,
        system,
        history,
        tools,
        latest_compaction,
        last_usage,
        active_skill_ids,
        authorized_skill_contents,
        ..
    } = input;
    let img_ctx = Some(ImageTokenContext {
        protocol,
        model: &model,
    });

    let assembled = assemble_sequenced_messages(
        history,
        latest_compaction.as_ref(),
        &authorized_skill_contents,
    );
    let mut cleaned = sanitize_sequenced_history(assembled);
    if cleaned.is_empty() {
        let breakdown = compute_estimated_breakdown(system.as_ref(), &tools, &[], false, img_ctx);
        let used = breakdown.total();
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
            telemetry: build_telemetry(
                used,
                breakdown,
                envelope,
                ContextUsageSource::Estimated,
                auto_compact_enabled && used >= threshold,
                false,
                false,
            ),
        });
    }

    // 第 1 层：低水位零前缀扰动，针对超软上限文本头尾软截断，并将更早步工具图片折叠为占位文本。
    let micro_prune_outcome = if config.micro_prune_enabled {
        apply_micro_prune(config, &mut cleaned, input_budget, &active_skill_ids)
    } else {
        MicroPruneOutcome::default()
    };
    let applied_micro_prune = micro_prune_outcome.applied();

    let has_leading_summary = cleaned.first().is_some_and(|item| item.seq.is_none());
    let plain_messages: Vec<Message> = cleaned.iter().map(|item| item.message.clone()).collect();
    let offline = compute_estimated_breakdown(
        system.as_ref(),
        &tools,
        &plain_messages,
        has_leading_summary,
        img_ctx,
    );
    let offline_used = offline.total();
    let (pre_source, pre_used, pre_breakdown) = compute_pre_truncate_waterline(
        config,
        &cleaned,
        latest_compaction.as_ref(),
        last_usage,
        &micro_prune_outcome,
        offline,
        input_budget,
        img_ctx,
    );

    let compaction_recommended = auto_compact_enabled && pre_used >= threshold;
    let needs_hard_truncate = offline_used > input_budget || pre_used > input_budget;
    if !needs_hard_truncate {
        return Ok(PreparedContext {
            system,
            messages: plain_messages,
            telemetry: build_telemetry(
                pre_used,
                pre_breakdown,
                envelope,
                pre_source,
                compaction_recommended,
                applied_micro_prune,
                false,
            ),
        });
    }

    // 若精确口径超出输入预算而离线估算尚低估，收紧第 3 层目标预算，确保仍能裁掉足以抵消超额的历史轮次。
    let hard_budget = if pre_used > input_budget && offline_used <= input_budget {
        let excess = pre_used.saturating_sub(input_budget);
        offline_used.saturating_sub(excess).min(input_budget).max(1)
    } else {
        input_budget
    };

    let truncated = apply_hard_truncate_with_origin(
        plain_messages,
        system.as_ref(),
        &tools,
        hard_budget,
        img_ctx,
    );
    let post_has_summary = has_leading_summary && truncated.kept_first_message;
    let post_breakdown = compute_estimated_breakdown(
        system.as_ref(),
        &tools,
        &truncated.messages,
        post_has_summary,
        img_ctx,
    );
    let post_used = post_breakdown.total();
    let recommended = compaction_recommended || (auto_compact_enabled && post_used >= threshold);

    Ok(PreparedContext {
        system,
        messages: truncated.messages,
        telemetry: build_telemetry(
            post_used,
            post_breakdown,
            envelope,
            ContextUsageSource::Estimated,
            recommended,
            applied_micro_prune,
            true,
        ),
    })
}

fn sanitize_post_model_assistant_message(message: Message) -> Option<Message> {
    let content: Vec<ContentBlock> = message
        .content
        .into_iter()
        .filter(|block| match block {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::Thinking { text, opaque } => !text.is_empty() || opaque.is_some(),
            ContentBlock::RedactedThinking { .. } | ContentBlock::ToolUse { .. } => true,
            ContentBlock::Image { .. }
            | ContentBlock::ImageRef { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::RuntimeContext { .. } => false,
        })
        .collect();
    (!content.is_empty()).then_some(Message {
        role: Role::Assistant,
        content,
    })
}

/// 单步模型调用返回权威 `TokenUsage` 后推导步末精确上下文遥测（`Exact` + 等比归一化六模块分布，T-128）。
///
/// 仅在 `usage.input_tokens > 0`、窗口预算合法且未发生小窗微裁剪软上限收紧时返回 `Some`；
/// 本步新产出的 `assistant_message` 按与 `sanitize_sequenced_history` 同口径剥离空文本/空思考块后
/// 追加在已清洗历史之后，保留尚未配对的 `ToolUse` 块供 `tool_io_tokens` 归类。
pub(crate) fn observe_post_model_context(
    config: &ContextManagerConfig,
    input: PostModelContextInput,
) -> Option<ContextTelemetry> {
    if input.usage.input_tokens == 0 {
        return None;
    }
    let envelope = resolve_budget_envelope(
        config,
        input.max_context_tokens,
        input.window_tokens_known,
        input.max_output_tokens,
        input.auto_compact_threshold_percent,
    )
    .ok()?;
    let auto_compact_enabled = input.auto_compact_enabled.unwrap_or(false);

    let PostModelContextInput {
        protocol,
        model,
        system,
        history,
        tools,
        latest_compaction,
        assistant_message,
        usage,
        active_skill_ids,
        authorized_skill_contents,
        ..
    } = input;
    let img_ctx = Some(ImageTokenContext {
        protocol,
        model: &model,
    });

    let assembled = assemble_sequenced_messages(
        history,
        latest_compaction.as_ref(),
        &authorized_skill_contents,
    );
    let mut cleaned = sanitize_sequenced_history(assembled);
    let micro_prune_outcome = if config.micro_prune_enabled {
        apply_micro_prune(
            config,
            &mut cleaned,
            envelope.input_budget,
            &active_skill_ids,
        )
    } else {
        MicroPruneOutcome::default()
    };
    let applied_micro_prune = micro_prune_outcome.applied();
    if is_micro_prune_text_cap_tightened(
        config,
        micro_prune_outcome.applied_text,
        envelope.input_budget,
    ) {
        return None;
    }

    let has_leading_summary = cleaned.first().is_some_and(|item| item.seq.is_none());
    let mut plain_messages: Vec<Message> = cleaned.into_iter().map(|item| item.message).collect();
    if let Some(clean_assistant) = sanitize_post_model_assistant_message(assistant_message) {
        plain_messages.push(clean_assistant);
    }
    let offline = compute_estimated_breakdown(
        system.as_ref(),
        &tools,
        &plain_messages,
        has_leading_summary,
        img_ctx,
    );
    let carried_output = usage
        .output_tokens
        .saturating_sub(usage.reasoning_tokens.unwrap_or(0));
    let exact_used = usage.input_tokens.saturating_add(carried_output);
    let breakdown = normalize_breakdown_to_total(offline, exact_used);
    let compaction_recommended = auto_compact_enabled && exact_used >= envelope.threshold;
    Some(build_telemetry(
        exact_used,
        breakdown,
        envelope,
        ContextUsageSource::Exact,
        compaction_recommended,
        applied_micro_prune,
        false,
    ))
}
