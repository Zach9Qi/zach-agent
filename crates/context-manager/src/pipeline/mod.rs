//! 四层递进式上下文管理管线入口：组装第 0 层水位、第 1 层微裁剪、第 2 层检查点摘要与第 3 层兜底。

mod active_skills;
mod file_inventory;
mod micro_prune;
mod split;
mod summarize;
mod waterline;

pub use active_skills::{
    ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS, ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS,
};
pub use micro_prune::MICRO_PRUNE_NOTICE_MARKER;
pub(crate) use summarize::compact_context;
pub(crate) use waterline::{observe_post_model_context, prepare_context};
