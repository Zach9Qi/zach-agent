//! 结构化 Diff 计算与双轨序列化：`display_text` 输出带真实行号的 JSON hunk，模型侧输出紧凑文本 diff。

use serde::Serialize;
use similar::{ChangeTag, TextDiff};

/// `display_text` 单次 JSON diff 最大保留字节数（防止超大变更膨胀 Trace/历史）。
const MAX_DISPLAY_DIFF_JSON_BYTES: usize = 256 * 1024;
const MODEL_DIFF_CONTEXT_RADIUS: usize = 2;
const UI_DIFF_CONTEXT_RADIUS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiffLineKind {
    Same,
    Del,
    Add,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiffHunk {
    pub old_start: usize,
    pub new_start: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct StructuredDiffPayload {
    hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<DiffHunk>,
}

/// 基于 LF 归一化后的前后文本计算带真实 1-based 行号的 Hunk 列表与增删行数统计。
pub(crate) fn compute_diff(before_lf: &str, after_lf: &str, context_radius: usize) -> DiffSummary {
    let text_diff = TextDiff::from_lines(before_lf, after_lf);
    let mut hunks = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;

    for group in text_diff.grouped_ops(context_radius) {
        let Some(first_op) = group.first() else {
            continue;
        };
        let old_start = first_op.old_range().start + 1;
        let new_start = first_op.new_range().start + 1;
        let mut lines = Vec::new();
        for op in &group {
            for change in text_diff.iter_changes(op) {
                let text = change.value().trim_end_matches('\n').to_owned();
                let kind = match change.tag() {
                    ChangeTag::Equal => DiffLineKind::Same,
                    ChangeTag::Delete => {
                        removed += 1;
                        DiffLineKind::Del
                    }
                    ChangeTag::Insert => {
                        added += 1;
                        DiffLineKind::Add
                    }
                };
                lines.push(DiffLine { kind, text });
            }
        }
        hunks.push(DiffHunk {
            old_start,
            new_start,
            lines,
        });
    }

    DiffSummary {
        added,
        removed,
        hunks,
    }
}

/// 为 `display_text` 生成单行 JSON 结构化 diff（`{ "hunks": [...] }`），无变更或超限时返回 `None`。
///
/// 先对前后完整文本执行跨行脱敏，再按 hunk 切分行数组，防止多行 PEM 私钥或跨行 JSON 凭据绕过 `redact_display_text`。
pub(crate) fn build_display_diff_json(
    before_lf: &str,
    after_lf: &str,
) -> Option<(usize, usize, Option<String>)> {
    let safe_before = security_redact::redact_text(before_lf);
    let safe_after = security_redact::redact_text(after_lf);
    let summary = compute_diff(&safe_before, &safe_after, UI_DIFF_CONTEXT_RADIUS);
    if summary.hunks.is_empty() {
        return Some((0, 0, None));
    }
    let payload = StructuredDiffPayload {
        hunks: summary.hunks,
    };
    let json = serde_json::to_string(&payload).ok()?;
    let display = (json.len() <= MAX_DISPLAY_DIFF_JSON_BYTES).then_some(json);
    Some((summary.added, summary.removed, display))
}

fn hunk_span_counts(hunk: &DiffHunk) -> (usize, usize) {
    let mut old_count = 0usize;
    let mut new_count = 0usize;
    for line in &hunk.lines {
        match line.kind {
            DiffLineKind::Same => {
                old_count += 1;
                new_count += 1;
            }
            DiffLineKind::Del => old_count += 1,
            DiffLineKind::Add => new_count += 1,
        }
    }
    (old_count, new_count)
}

/// 为 `edit` 生成发往模型的紧凑行号 diff（超 `max_bytes` 时降级为纯 Hunk 行号区间摘要）。
pub(crate) fn format_edit_model_output(
    rel_path: &str,
    before_lf: &str,
    after_lf: &str,
    max_bytes: usize,
) -> String {
    let summary = compute_diff(before_lf, after_lf, MODEL_DIFF_CONTEXT_RADIUS);
    let header = format!(
        "edited {rel_path} (+{} -{})",
        summary.added, summary.removed
    );
    if summary.hunks.is_empty() {
        return header;
    }

    let mut full = String::with_capacity(header.len() + 256);
    full.push_str(&header);
    let mut hunk_headers = Vec::with_capacity(summary.hunks.len());

    for hunk in &summary.hunks {
        let (old_count, new_count) = hunk_span_counts(hunk);
        let hunk_header = format!(
            "@@ -{},{} +{},{} @@",
            hunk.old_start, old_count, hunk.new_start, new_count
        );
        full.push('\n');
        full.push_str(&hunk_header);
        hunk_headers.push(hunk_header);

        let mut old_ln = hunk.old_start;
        let mut new_ln = hunk.new_start;
        for line in &hunk.lines {
            full.push('\n');
            match line.kind {
                DiffLineKind::Same => {
                    full.push_str(&format!(" {old_ln}| {}", line.text));
                    old_ln += 1;
                    new_ln += 1;
                }
                DiffLineKind::Del => {
                    full.push_str(&format!("-{old_ln}| {}", line.text));
                    old_ln += 1;
                }
                DiffLineKind::Add => {
                    full.push_str(&format!("+{new_ln}| {}", line.text));
                    new_ln += 1;
                }
            }
        }
    }

    if full.len() <= max_bytes {
        return full;
    }

    let mut compact = format!("{header}\n[diff omitted: exceeds {max_bytes}B; changed hunks:]");
    for h in hunk_headers {
        if compact.len() + h.len() + 1 > max_bytes {
            break;
        }
        compact.push('\n');
        compact.push_str(&h);
    }
    compact
}
