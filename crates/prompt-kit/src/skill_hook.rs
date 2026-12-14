//! 技能工具收窄 Hook（`SkillToolRestrictionHook`）与运行时工具/Hook 装配包。
//!
//! 位于 `crates/prompt-kit` 以严守 `G-11`（不触碰 `approval-policy`），
//! 在 `agent_core` 的 `Deny > RequireApproval > Allow` 多 Hook 合成语义下仅作只紧不松收窄。

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use agent_core::{BeforeToolCall, BoxFuture, CoreError, Hook, Tool, ToolHookDecision};

use crate::skill_tools::{
    ActiveSkillsTracker, LoadSkillTool, ReadSkillResourceTool, TOOL_LOAD_SKILL,
    TOOL_READ_SKILL_RESOURCE,
};
use crate::types::SkillSpec;

/// 基于当前已激活且获授权技能的 `restrictedTools` 声明取交集收窄工具调用的 Hook。
///
/// 规则：
/// - `load_skill` 与 `read_skill_resource` 始终放行，不受 `restrictedTools` 误锁；
/// - 未声明 `restrictedTools`（或声明为空列表）的技能既不收窄他人亦不放宽他人；
/// - 多个已激活技能均声明非空 `restrictedTools` 时，仅交集内的工具返回 `Allow`（仍交由后续审批 Hook 裁决），其余返回 `Deny`。
#[derive(Debug, Clone)]
pub struct SkillToolRestrictionHook {
    authorized_skills: Arc<BTreeMap<String, SkillSpec>>,
    tracker: Arc<ActiveSkillsTracker>,
}

impl SkillToolRestrictionHook {
    /// 构造绑定单轮授权技能快照与共享活跃追踪器的工具收窄 Hook。
    #[must_use]
    pub fn new(authorized_skills: Vec<SkillSpec>, tracker: Arc<ActiveSkillsTracker>) -> Self {
        let mut map = BTreeMap::new();
        for skill in authorized_skills {
            map.insert(skill.id.clone(), skill);
        }
        Self {
            authorized_skills: Arc::new(map),
            tracker,
        }
    }

    /// 同步评估指定工具名在当前活跃技能交集下是否允许调用。
    #[must_use]
    pub fn evaluate(&self, tool_name: &str) -> ToolHookDecision {
        if tool_name == TOOL_LOAD_SKILL || tool_name == TOOL_READ_SKILL_RESOURCE {
            return ToolHookDecision::Allow;
        }

        let mut denials = Vec::new();
        for active_id in self.tracker.active_ids() {
            let Some(skill) = self.authorized_skills.get(&active_id) else {
                continue;
            };
            let Some(restricted) = skill.restricted_tools.as_deref() else {
                continue;
            };
            if restricted.is_empty() {
                continue;
            }
            if !restricted.iter().any(|allowed| allowed == tool_name) {
                let skill_label = if skill.display_name == skill.id {
                    format!("`{}`", skill.id)
                } else {
                    format!("`{}` ({})", skill.id, skill.display_name)
                };
                denials.push(format!("{skill_label} 仅允许 [{}]", restricted.join(", ")));
            }
        }

        if denials.is_empty() {
            ToolHookDecision::Allow
        } else {
            ToolHookDecision::Deny {
                reason: format!(
                    "活跃技能工具白名单限制拒绝调用 `{tool_name}`：{}",
                    denials.join("；")
                ),
            }
        }
    }
}

impl Hook for SkillToolRestrictionHook {
    fn before_tool<'a>(
        &'a self,
        call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        let decision = self.evaluate(call.tool_name);
        Box::pin(std::future::ready(Ok(decision)))
    }
}

/// 打包共享同一 `ActiveSkillsTracker` 的内置技能工具与收窄 Hook（供 `agent-runtime` 一步装配）。
#[derive(Debug, Clone)]
pub struct SkillRuntimeBundle {
    pub tracker: Arc<ActiveSkillsTracker>,
    pub load_skill_tool: Arc<LoadSkillTool>,
    pub read_skill_resource_tool: Arc<ReadSkillResourceTool>,
    pub restriction_hook: Arc<SkillToolRestrictionHook>,
}

impl SkillRuntimeBundle {
    /// 基于当前授权技能快照、初始历史活跃技能 ID 与本轮显式 `/skill:<id>` 列表构造完整运行包。
    #[must_use]
    pub fn new(
        authorized_skills: Vec<SkillSpec>,
        initial_active_skill_ids: Vec<String>,
        explicit_skills: Vec<String>,
    ) -> Self {
        let authorized_ids: HashSet<String> =
            authorized_skills.iter().map(|s| s.id.clone()).collect();
        let tracker = Arc::new(ActiveSkillsTracker::from_initial(initial_active_skill_ids));
        tracker.retain_authorized(&authorized_ids);

        let load_skill_tool = Arc::new(LoadSkillTool::new(
            authorized_skills.clone(),
            Arc::clone(&tracker),
            explicit_skills,
        ));
        let read_skill_resource_tool = Arc::new(ReadSkillResourceTool::new(
            authorized_skills.clone(),
            Arc::clone(&tracker),
        ));
        let restriction_hook = Arc::new(SkillToolRestrictionHook::new(
            authorized_skills,
            Arc::clone(&tracker),
        ));

        Self {
            tracker,
            load_skill_tool,
            read_skill_resource_tool,
            restriction_hook,
        }
    }

    /// 以 `Arc<dyn Tool>` 列表形式返回 `[load_skill, read_skill_resource]`。
    #[must_use]
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![
            Arc::clone(&self.load_skill_tool) as Arc<dyn Tool>,
            Arc::clone(&self.read_skill_resource_tool) as Arc<dyn Tool>,
        ]
    }

    /// 以 `Arc<dyn Hook>` 形式返回 `SkillToolRestrictionHook`。
    #[must_use]
    pub fn hook(&self) -> Arc<dyn Hook> {
        Arc::clone(&self.restriction_hook) as Arc<dyn Hook>
    }
}
