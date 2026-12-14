//! 运行时显式技能校验、会话活跃技能推导与授权指令正文加载（ADR-0032）。

use std::collections::{BTreeMap, HashSet};

use agent_core::{ActiveSkillReinjection, CompactionRecord, StoredMessage, sync_active_skill_ids};
use prompt_kit::{SkillInvocationMode, SkillSpec, read_skill_instructions};

use crate::dto::{EffectiveSkillSummaryDto, IpcError};

use super::prompt_ops::asset_source_to_scope;

const MAX_EXPLICIT_SKILL_ID_LEN: usize = 128;

/// 校验并规范化 `SendMessageInput.explicit_skills`（去首尾空白、去重并拦截非法字符）。
pub(super) fn validate_and_normalize_explicit_skills(
    raw_ids: &[String],
) -> Result<Vec<String>, IpcError> {
    if raw_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(IpcError::invalid_input("explicitSkills 项不能为空或纯空白"));
        }
        if trimmed.len() > MAX_EXPLICIT_SKILL_ID_LEN {
            return Err(IpcError::invalid_input(format!(
                "explicitSkills `{trimmed}` 长度超限"
            )));
        }
        if trimmed.contains('/') || trimmed.contains('\\') || trimmed.chars().any(char::is_control)
        {
            return Err(IpcError::invalid_input(format!(
                "explicitSkills `{trimmed}` 包含非法字符"
            )));
        }
        if seen.insert(trimmed.to_owned()) {
            normalized.push(trimmed.to_owned());
        }
    }
    Ok(normalized)
}

/// 结合最新压缩检查点与 `first_kept_seq` 之后的历史 `load_skill` 成功调用，推导当前已授权活跃技能（LRU 序）。
#[must_use]
pub(super) fn derive_authorized_active_skill_ids(
    authorized_skills: &[SkillSpec],
    latest_compaction: Option<&CompactionRecord>,
    history: &[StoredMessage],
) -> Vec<String> {
    if authorized_skills.is_empty() {
        return Vec::new();
    }
    let authorized_ids: HashSet<&str> = authorized_skills.iter().map(|s| s.id.as_str()).collect();
    let baseline: &[String] = latest_compaction
        .map(|cp| cp.details.active_skill_ids.as_slice())
        .unwrap_or(&[]);
    let min_kept_seq = latest_compaction.map_or(0, |cp| cp.first_kept_seq);
    let kept_tail: Vec<StoredMessage> = history
        .iter()
        .filter(|msg| msg.seq >= min_kept_seq)
        .cloned()
        .collect();
    let mut active = sync_active_skill_ids(baseline, &kept_tail);
    active.retain(|id| authorized_ids.contains(id.as_str()));
    active
}

/// 读取当前已授权技能的 `SKILL.md` 正文快照；传入 `only_ids` 时仅读取目标 ID 列表。
#[must_use]
pub(super) fn collect_authorized_skill_contents(
    authorized_skills: &[SkillSpec],
    only_ids: Option<&[String]>,
) -> BTreeMap<String, ActiveSkillReinjection> {
    let mut out = BTreeMap::new();
    let filter: Option<HashSet<&str>> =
        only_ids.map(|ids| ids.iter().map(String::as_str).collect());
    for skill in authorized_skills {
        if let Some(ref wanted) = filter
            && !wanted.contains(skill.id.as_str())
        {
            continue;
        }
        if let Ok((content, _capped)) = read_skill_instructions(skill) {
            out.insert(
                skill.id.clone(),
                ActiveSkillReinjection {
                    skill_id: skill.id.clone(),
                    display_name: skill.display_name.clone(),
                    content,
                },
            );
        }
    }
    out
}

#[must_use]
pub(super) fn skill_spec_to_summary_dto(skill: &SkillSpec) -> EffectiveSkillSummaryDto {
    EffectiveSkillSummaryDto {
        id: skill.id.clone(),
        display_name: skill.display_name.clone(),
        description: skill.description.clone(),
        scope: asset_source_to_scope(skill.source.clone()),
        manual_only: skill.invocation == SkillInvocationMode::ManualOnly,
    }
}
