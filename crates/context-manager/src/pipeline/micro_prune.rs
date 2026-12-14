//! 第 1 层软保护：保持早期对话前缀完全稳定，仅对超软上限的单块 `ToolResult` 执行确定性头尾截断。

use std::collections::HashMap;

use agent_core::{
    ContentBlock, ImageSource, Role, ToolImageRef, ToolResultContent, extract_load_skill_name,
};

use crate::config::ContextManagerConfig;
use crate::estimate::{
    ceil_char_boundary, estimate_text_tokens, floor_char_boundary, take_utf8_prefix_within_tokens,
    take_utf8_suffix_within_tokens,
};
use crate::prune::SequencedMessage;

/// 第 1 层头尾软保护插入正文中的可检索标识片段。
pub const MICRO_PRUNE_NOTICE_MARKER: &str = "已按软保护头尾截断";

struct ToolUseMeta {
    source_hint: String,
    active_load_skill_id: Option<String>,
}

fn collect_tool_use_meta(messages: &[SequencedMessage]) -> HashMap<String, ToolUseMeta> {
    let mut meta = HashMap::new();
    for item in messages {
        let is_assistant = item.message.role == Role::Assistant;
        for block in &item.message.content {
            if let ContentBlock::ToolUse { id, name, input } = block {
                let raw_path = input
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let raw_hint = match raw_path {
                    Some(path) => format!("{name}({path})"),
                    None => name.clone(),
                };
                let bounded_hint = take_utf8_prefix_within_tokens(&raw_hint, 16);
                let final_hint = if bounded_hint.len() < raw_hint.len() {
                    format!("{bounded_hint}...")
                } else {
                    raw_hint
                };
                let active_load_skill_id = if is_assistant && name == "load_skill" {
                    extract_load_skill_name(input).map(str::to_owned)
                } else {
                    None
                };
                meta.insert(
                    id.clone(),
                    ToolUseMeta {
                        source_hint: final_hint,
                        active_load_skill_id,
                    },
                );
            }
        }
    }
    meta
}

fn count_lines_in_slice(slice: &str) -> usize {
    if slice.is_empty() {
        return 0;
    }
    slice.lines().count().max(1)
}

fn build_middle_notice(
    omitted_lines: usize,
    orig_bytes: usize,
    orig_lines: usize,
    source: &str,
) -> String {
    format!(
        "\n...[{MICRO_PRUNE_NOTICE_MARKER}：略去 {omitted_lines} 行 / 原文 {orig_bytes} 字节 {orig_lines} 行; 来源: {source}; 完整内容仍保存在会话历史与 Trace 中]\n"
    )
}

fn soft_prune_single_text(
    text: &str,
    source_hint: &str,
    config: &ContextManagerConfig,
    token_cap: u64,
    byte_cap: usize,
) -> Option<String> {
    if text.len() <= byte_cap && estimate_text_tokens(text) <= token_cap {
        return None;
    }

    let orig_bytes = text.len();
    let orig_lines = count_lines_in_slice(text);
    let probe_notice = build_middle_notice(orig_lines, orig_bytes, orig_lines, source_hint);
    let notice_tokens = estimate_text_tokens(&probe_notice);
    let content_token_budget = token_cap.saturating_sub(notice_tokens);
    let content_byte_budget = byte_cap.saturating_sub(probe_notice.len());
    if content_token_budget < 8 || content_byte_budget < 16 {
        return None;
    }

    let head_token_budget = content_token_budget / 2;
    let tail_token_budget = content_token_budget.saturating_sub(head_token_budget);
    let head_byte_cap = config
        .micro_prune_keep_head_bytes
        .min(content_byte_budget / 2);
    let tail_byte_cap = config
        .micro_prune_keep_tail_bytes
        .min(content_byte_budget.saturating_sub(head_byte_cap));

    let head_prefix = take_utf8_prefix_within_tokens(text, head_token_budget);
    let head_end = floor_char_boundary(head_prefix, head_byte_cap.min(head_prefix.len()));

    let remainder = &text[head_end..];
    if remainder.is_empty() {
        return None;
    }

    let tail_by_tokens = take_utf8_suffix_within_tokens(remainder, tail_token_budget);
    let tail_byte_limit = tail_byte_cap.min(tail_by_tokens.len());
    let tail_offset_in_rem =
        ceil_char_boundary(remainder, remainder.len().saturating_sub(tail_byte_limit));
    let tail_start = head_end + tail_offset_in_rem;
    if tail_start <= head_end {
        return None;
    }

    let omitted_slice = &text[head_end..tail_start];
    let omitted_lines = count_lines_in_slice(omitted_slice);
    let notice = build_middle_notice(omitted_lines, orig_bytes, orig_lines, source_hint);
    let combined = format!("{}{}{}", &text[..head_end], notice, &text[tail_start..]);

    if combined.len() >= text.len()
        || estimate_text_tokens(&combined) > token_cap
        || combined.len() > byte_cap
    {
        return None;
    }
    Some(combined)
}

/// 第 1 层微裁剪执行结果（区分文本软截断与旧步工具图片折叠，供第 0 层水线精确校准）。
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct MicroPruneOutcome {
    pub(super) applied_text: bool,
    pub(super) pruned_image_seqs: Vec<u64>,
}

impl MicroPruneOutcome {
    pub(super) fn applied(&self) -> bool {
        self.applied_text || !self.pruned_image_seqs.is_empty()
    }
}

/// 计算当前最新一步工具结果的起始消息索引（最后一条 `Assistant` 消息之后）。
pub(super) fn compute_latest_step_start_idx(messages: &[SequencedMessage]) -> usize {
    messages
        .iter()
        .rposition(|m| m.message.role == Role::Assistant)
        .map_or(usize::MAX, |idx| idx + 1)
}

fn format_folded_tool_image_notice(source_hint: &str, detail: &str) -> String {
    format!(
        "[{MICRO_PRUNE_NOTICE_MARKER}：旧步工具图片已折叠（{detail}; 来源: {source_hint}）；如需查看细节请重新调用工具读取]"
    )
}

fn build_pruned_tool_image_notice(source_hint: &str, source: &ImageSource) -> String {
    let detail = match source {
        ImageSource::Base64 { media_type, .. } => media_type.clone(),
        ImageSource::Url { url } => {
            let prefix = take_utf8_prefix_within_tokens(url, 16);
            if prefix.len() < url.len() {
                format!("url: {prefix}...")
            } else {
                format!("url: {url}")
            }
        }
    };
    format_folded_tool_image_notice(source_hint, &detail)
}

fn build_pruned_image_ref_notice(source_hint: &str, img_ref: &ToolImageRef) -> String {
    let detail = format!(
        "{}x{} {}B {}",
        img_ref.width, img_ref.height, img_ref.byte_size, img_ref.media_type
    );
    format_folded_tool_image_notice(source_hint, &detail)
}

/// 扫描全部 `ToolResult`：对超第 1 层软上限的文本执行头尾截断（豁免活跃期 `load_skill` 输出），并对更早步工具图片执行轻量文本占位折叠。
pub(super) fn apply_micro_prune(
    config: &ContextManagerConfig,
    messages: &mut [SequencedMessage],
    input_budget: u64,
    active_skill_ids: &[String],
) -> MicroPruneOutcome {
    let token_cap = config.micro_prune_soft_cap_tokens.min(input_budget / 3);
    let byte_cap = config.micro_prune_soft_cap_bytes;
    // 极端极小预算留给第 3 层确定性兜底处理，避免第 1 层在不足以容纳头尾提示的窗口里误触发。
    if token_cap < 64 || byte_cap < 128 {
        return MicroPruneOutcome::default();
    }

    let tool_meta = collect_tool_use_meta(messages);
    let latest_step_start_idx = compute_latest_step_start_idx(messages);
    let mut outcome = MicroPruneOutcome::default();

    for (msg_idx, item) in messages.iter_mut().enumerate() {
        let is_current_step_result = msg_idx >= latest_step_start_idx;
        let allow_image_prune = !is_current_step_result && item.message.role != Role::User;
        let effective_token_cap = if is_current_step_result {
            // 当前步刚返回的工具结果只要未超 32 KiB / 12k tokens 软上限就不在当步二次暴力裁剪为 4 KiB。
            config.micro_prune_soft_cap_tokens
        } else {
            token_cap
        };
        let mut pruned_image_in_msg = false;
        for block in &mut item.message.content {
            if let ContentBlock::ToolResult {
                tool_use_id,
                is_error,
                content,
            } = block
            {
                let meta = tool_meta.get(tool_use_id);
                let source_hint = meta.map_or("tool_result", |m| m.source_hint.as_str());
                let exempt_active_skill = !*is_error
                    && meta
                        .and_then(|m| m.active_load_skill_id.as_deref())
                        .is_some_and(|skill_id| active_skill_ids.iter().any(|id| id == skill_id));
                for entry in content {
                    match entry {
                        ToolResultContent::Text(text) => {
                            if !exempt_active_skill
                                && let Some(pruned) = soft_prune_single_text(
                                    text,
                                    source_hint,
                                    config,
                                    effective_token_cap,
                                    byte_cap,
                                )
                            {
                                *text = pruned;
                                outcome.applied_text = true;
                            }
                        }
                        ToolResultContent::Image(source) if allow_image_prune => {
                            let notice = build_pruned_tool_image_notice(source_hint, source);
                            *entry = ToolResultContent::Text(notice);
                            pruned_image_in_msg = true;
                        }
                        ToolResultContent::ImageRef(img_ref) if allow_image_prune => {
                            let notice = build_pruned_image_ref_notice(source_hint, img_ref);
                            *entry = ToolResultContent::Text(notice);
                            pruned_image_in_msg = true;
                        }
                        ToolResultContent::Image(_) | ToolResultContent::ImageRef(_) => {}
                    }
                }
            }
        }
        if pruned_image_in_msg && let Some(seq) = item.seq {
            outcome.pruned_image_seqs.push(seq);
        }
    }

    outcome
}
