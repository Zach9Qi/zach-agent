//! 压缩重注期活跃技能 LRU 预算裁剪与 `<active_skills>` XML 格式化（ADR-0032）。

use std::collections::{BTreeMap, HashSet};

use agent_core::ActiveSkillReinjection;

use crate::estimate::{estimate_text_tokens, take_utf8_prefix_within_tokens};

/// 压缩重注单技能指令正文的 Token 上限（超长保留前段并标注截断）。
pub const ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS: u64 = 4_000;
/// 压缩重注 `<active_skills>` 块的总 Token 上限（按 LRU 淘汰最久未用技能）。
pub const ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS: u64 = 16_000;

const ACTIVE_SKILL_TRUNCATED_NOTICE: &str =
    "\n...[skill content truncated: exceeded 4,000 token reinjection cap]";

fn escape_xml_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_skill_entry(skill: &ActiveSkillReinjection) -> String {
    let id_attr = escape_xml_attr(&skill.skill_id);
    let name_attr = escape_xml_attr(&skill.display_name);
    let prefix = format!("<skill id=\"{id_attr}\" name=\"{name_attr}\">\n");
    let suffix = "\n</skill>";
    let raw_trimmed = skill.content.trim_end();
    let full = format!("{prefix}{raw_trimmed}{suffix}");
    if estimate_text_tokens(&full) <= ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS {
        return full;
    }

    // 预留 6 tokens 裕量，使 4 份满额技能连同外层 `<active_skills>` 标签仍稳稳落于 16,000 上限内。
    let reserved =
        estimate_text_tokens(&format!("{prefix}{ACTIVE_SKILL_TRUNCATED_NOTICE}{suffix}"))
            .saturating_add(6);
    let mut body_budget = ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS.saturating_sub(reserved);
    loop {
        let head = take_utf8_prefix_within_tokens(raw_trimmed, body_budget).trim_end();
        let candidate = format!("{prefix}{head}{ACTIVE_SKILL_TRUNCATED_NOTICE}{suffix}");
        if estimate_text_tokens(&candidate) <= ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS
            || body_budget == 0
        {
            return candidate;
        }
        body_budget = body_budget.saturating_sub(4);
    }
}

fn format_active_skills_xml(entries: &[String]) -> String {
    format!("<active_skills>\n{}\n</active_skills>", entries.join("\n"))
}

/// 依据活跃技能 LRU（从旧到新）与当前授权技能映射筛选可重注技能，返回 `(保留 ID 列表, <active_skills> 块)`。
#[must_use]
pub(super) fn select_and_format_active_skills(
    active_skill_ids: &[String],
    authorized_skill_contents: &BTreeMap<String, ActiveSkillReinjection>,
) -> (Vec<String>, Option<String>) {
    if active_skill_ids.is_empty() || authorized_skill_contents.is_empty() {
        return (Vec::new(), None);
    }

    // 倒序去重再正序恢复，确保每个已授权技能仅占其最近活跃位置。
    let mut seen = HashSet::new();
    let mut lru_authorized = Vec::new();
    for id in active_skill_ids.iter().rev() {
        let trimmed = id.trim();
        if !trimmed.is_empty()
            && authorized_skill_contents.contains_key(trimmed)
            && seen.insert(trimmed.to_owned())
        {
            lru_authorized.push(trimmed.to_owned());
        }
    }
    lru_authorized.reverse();

    if lru_authorized.is_empty() {
        return (Vec::new(), None);
    }

    let mut kept_reversed: Vec<(String, String)> = Vec::new();
    for id in lru_authorized.into_iter().rev() {
        let Some(skill) = authorized_skill_contents.get(&id) else {
            continue;
        };
        let entry = render_skill_entry(skill);
        let mut candidate_entries: Vec<String> = Vec::with_capacity(kept_reversed.len() + 1);
        candidate_entries.push(entry.clone());
        candidate_entries.extend(kept_reversed.iter().rev().map(|(_, xml)| xml.clone()));
        let candidate_block = format_active_skills_xml(&candidate_entries);
        if estimate_text_tokens(&candidate_block) <= ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS {
            kept_reversed.push((id, entry));
        } else {
            break;
        }
    }

    if kept_reversed.is_empty() {
        return (Vec::new(), None);
    }
    kept_reversed.reverse();
    let kept_ids: Vec<String> = kept_reversed.iter().map(|(id, _)| id.clone()).collect();
    let entries: Vec<String> = kept_reversed.into_iter().map(|(_, xml)| xml).collect();
    (kept_ids, Some(format_active_skills_xml(&entries)))
}
