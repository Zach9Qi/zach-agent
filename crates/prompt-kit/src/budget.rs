//! 逐层规则字节预算裁决与 UTF-8 安全字符边界截断（ADR-0032 第 2 节）。

use crate::types::{PromptDiagnostic, PromptDiagnosticKind, RuleDocument};

/// 经单条与层级预算裁决后的单条规则输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetedRule {
    pub rule: RuleDocument,
    pub kept_body: String,
    pub original_bytes: u64,
    pub kept_bytes: u64,
    pub truncated: bool,
}

/// 按 UTF-8 字符边界安全截断文本，保证返回值字节长度 `<= max_bytes` 且绝不 panic。
#[must_use]
pub fn truncate_utf8_to_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn truncate_rule_body(
    body: &str,
    source_path: &str,
    effective_cap: usize,
    diag_kind: PromptDiagnosticKind,
    layer_label: &str,
) -> (String, u64, u64, bool, Option<PromptDiagnostic>) {
    let original_bytes = u64::try_from(body.len()).unwrap_or(u64::MAX);
    let mut kept = truncate_utf8_to_bytes(body, effective_cap);
    if kept.trim().is_empty() {
        kept = "";
    }
    let kept_bytes = u64::try_from(kept.len()).unwrap_or(u64::MAX);
    let truncated = kept.len() < body.len();
    let diag = if truncated {
        let msg = if kept_bytes == 0 {
            format!(
                "{layer_label}预算不足，已截断省略 `{source_path}`（原 {original_bytes} 字节，保留 0 字节）"
            )
        } else {
            format!(
                "{layer_label} `{source_path}` 超出字节上限，按 UTF-8 边界截断（原 {original_bytes} 字节，保留 {kept_bytes} 字节）"
            )
        };
        Some(PromptDiagnostic::truncation(
            diag_kind,
            msg,
            source_path,
            original_bytes,
            kept_bytes,
        ))
    } else {
        None
    };
    (kept.to_owned(), original_bytes, kept_bytes, truncated, diag)
}

/// 对有序规则列表施加「单条上限 + 层级总上限」双层字节预算，返回保留项与截断诊断。
///
/// 跳过 `enabled == false`、条件规则（`!paths.is_empty()`）与空白正文；
/// 若某条规则因单条上限或层级剩余预算不足发生截断，必产出带 `source_path`/`original_bytes`/`kept_bytes` 的诊断项。
#[must_use]
pub fn apply_rule_layer_budget(
    rules: Vec<RuleDocument>,
    single_cap: usize,
    layer_cap: usize,
    layer_label: &str,
) -> (Vec<BudgetedRule>, Vec<PromptDiagnostic>) {
    let mut remaining = layer_cap;
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();

    for rule in rules {
        if !rule.enabled || rule.is_conditional() || rule.body.trim().is_empty() {
            continue;
        }
        let effective_cap = single_cap.min(remaining);
        let (kept_body, original_bytes, kept_bytes, truncated, diag) = truncate_rule_body(
            &rule.body,
            &rule.source_path,
            effective_cap,
            PromptDiagnosticKind::RuleTruncated,
            layer_label,
        );
        if let Some(d) = diag {
            diagnostics.push(d);
        }
        let kept_len = kept_body.len();
        remaining = remaining.saturating_sub(kept_len);
        if kept_len == 0 || kept_body.trim().is_empty() {
            continue;
        }
        out.push(BudgetedRule {
            rule,
            kept_body,
            original_bytes,
            kept_bytes,
            truncated,
        });
    }

    (out, diagnostics)
}

/// 对个人画像 `profile.md` 施加单文件字节上限截断，返回裁决结果与诊断。
#[must_use]
pub fn apply_profile_budget(
    profile: RuleDocument,
    single_cap: usize,
) -> (Option<BudgetedRule>, Vec<PromptDiagnostic>) {
    if !profile.enabled || profile.body.trim().is_empty() {
        return (None, Vec::new());
    }
    let (kept_body, original_bytes, kept_bytes, truncated, diag) = truncate_rule_body(
        &profile.body,
        &profile.source_path,
        single_cap,
        PromptDiagnosticKind::ProfileTruncated,
        "用户画像",
    );
    let diagnostics = diag.into_iter().collect();
    if kept_body.trim().is_empty() {
        return (None, diagnostics);
    }
    (
        Some(BudgetedRule {
            rule: profile,
            kept_body,
            original_bytes,
            kept_bytes,
            truncated,
        }),
        diagnostics,
    )
}
