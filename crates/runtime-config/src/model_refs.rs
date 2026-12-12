//! 收藏与最近使用模型引用（`providers.json` 持久化辅助结构与收敛规则）。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::provider_config::ProviderProfileConfig;
use runtime_dto::ModelRefDto;

/// 最近使用模型保留上限（按实际对话最近使用倒序去重，超出按 LRU 淘汰最久未使用条目）。
pub const MAX_RECENT_MODELS: usize = 10;

/// 落盘至 `providers.json` 的服务商-模型引用条目（用于收藏与最近使用模型）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelRefConfig {
    pub profile_id: String,
    pub model: String,
}

impl From<&ModelRefConfig> for ModelRefDto {
    fn from(value: &ModelRefConfig) -> Self {
        Self {
            profile_id: value.profile_id.clone(),
            model: value.model.clone(),
        }
    }
}

/// 收敛收藏/最近使用模型引用：丢弃已删除服务商或已下线模型条目、保序去重并按上限截断。
#[must_use]
pub fn converge_model_refs(
    profiles: &[ProviderProfileConfig],
    raw: &[ModelRefConfig],
    limit: Option<usize>,
) -> Vec<ModelRefConfig> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in raw {
        if limit.is_some_and(|max| out.len() >= max) {
            break;
        }
        let valid = profiles
            .iter()
            .find(|p| p.id == item.profile_id)
            .is_some_and(|p| p.contains_model(&item.model));
        if valid && seen.insert((item.profile_id.as_str(), item.model.as_str())) {
            out.push(item.clone());
        }
    }
    out
}

/// 将指定 `(profile_id, model)` 置顶记录到最近使用列表（去重并截断至 [`MAX_RECENT_MODELS`]）。
pub fn record_recent_model(recent: &mut Vec<ModelRefConfig>, profile_id: String, model: String) {
    recent.retain(|item| !(item.profile_id == profile_id && item.model == model));
    recent.insert(0, ModelRefConfig { profile_id, model });
    recent.truncate(MAX_RECENT_MODELS);
}
