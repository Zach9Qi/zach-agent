//! 默认模型策略校验、磁盘加载清洗、目标解析与服务商变更后活跃槽位收敛（T-147）。

use runtime_dto::{DefaultModelModeDto, IpcError};

use crate::model_refs::{MAX_RECENT_MODELS, ModelRefConfig, converge_model_refs};
use crate::provider_config::{
    ProviderProfileConfig, ProviderStoreConfig, validate_model, validate_profile_id,
};

fn profile_has_model(profiles: &[ProviderProfileConfig], profile_id: &str, model: &str) -> bool {
    profiles
        .iter()
        .find(|p| p.id == profile_id)
        .is_some_and(|p| p.contains_model(model))
}

fn first_available_model_in_profiles(
    profiles: &[ProviderProfileConfig],
) -> (Option<String>, Option<String>) {
    if let Some(profile) = profiles
        .iter()
        .find(|p| p.first_available_model().is_some())
        && let Some(model) = profile.first_available_model()
    {
        return (Some(profile.id.clone()), Some(model.to_owned()));
    }
    (None, None)
}

/// 校验并归一化 `ProviderStoreConfig` 中的 `(default_model_mode, default_model)` 不变量。
///
/// - `recent` 模式下 `default_model` 必须为空；
/// - `manual` 模式下允许 `default_model` 为 `None`（代表原指定目标已失效、等待重新指定），
///   非空时必须指向 `profiles` 中真实存在的 `(profile_id, model)`。
pub fn validate_default_model_in_store(
    mode: DefaultModelModeDto,
    raw_default: Option<&ModelRefConfig>,
    profiles: &[ProviderProfileConfig],
) -> Result<Option<ModelRefConfig>, IpcError> {
    match mode {
        DefaultModelModeDto::Recent => {
            if raw_default.is_some() {
                return Err(IpcError::invalid_input(
                    "最近使用模式下 defaultModel 必须为空",
                ));
            }
            Ok(None)
        }
        DefaultModelModeDto::Manual => match raw_default {
            None => Ok(None),
            Some(raw_ref) => {
                let profile_id = validate_profile_id(&raw_ref.profile_id)?;
                let model = validate_model(&raw_ref.model)?;
                if !profile_has_model(profiles, &profile_id, &model) {
                    return Err(IpcError::invalid_input(format!(
                        "默认模型 `{profile_id}/{model}` 不存在于当前服务商可用模型列表中"
                    )));
                }
                Ok(Some(ModelRefConfig { profile_id, model }))
            }
        },
    }
}

/// 在磁盘加载路径清洗 `manual` 失效默认模型：
/// 若 `defaultModelMode == manual` 且 `defaultModel` 为空或目标 `(profileId, model)` 不存在于当前 `profiles`，
/// 仅将其清洗为 `defaultModel = None`、`activeProfileId = None`、`activeModel = None`，保留有效 `profiles`。
pub(crate) fn sanitize_loaded_default_model(store: &mut ProviderStoreConfig) {
    if store.default_model_mode != DefaultModelModeDto::Manual {
        return;
    }
    let valid_target = store.default_model.as_ref().is_some_and(|raw_ref| {
        let Ok(pid) = validate_profile_id(&raw_ref.profile_id) else {
            return false;
        };
        let Ok(model) = validate_model(&raw_ref.model) else {
            return false;
        };
        store.profiles.iter().any(|p| {
            p.id.trim() == pid
                && (p.synced_models.iter().any(|m| m.trim() == model)
                    || p.custom_models.iter().any(|m| m.trim() == model))
        })
    });
    if !valid_target {
        store.default_model = None;
        store.active_profile_id = None;
        store.active_model = None;
    }
}

/// 按当前默认模型策略解析目标 `(active_profile_id, active_model)`（不产生写盘副作用）：
/// - `recent`：优先取已收敛 `recent_models[0]`；无记录时依次回落当前有效 `(active_profile_id, active_model)`、
///   首个含可用模型的服务商首模型，全库无模型时为 `(None, None)`；
/// - `manual`：目标有效时返回该模型；一旦失效为 `None`，恒返回 `(None, None)`，绝不静默跳选。
#[must_use]
pub fn resolve_default_model(store: &ProviderStoreConfig) -> (Option<String>, Option<String>) {
    match store.default_model_mode {
        DefaultModelModeDto::Recent => {
            let converged_recent = converge_model_refs(
                &store.profiles,
                &store.recent_models,
                Some(MAX_RECENT_MODELS),
            );
            if let Some(head) = converged_recent.first() {
                return (Some(head.profile_id.clone()), Some(head.model.clone()));
            }
            if let (Some(pid), Some(model)) = (&store.active_profile_id, &store.active_model)
                && profile_has_model(&store.profiles, pid, model)
            {
                return (Some(pid.clone()), Some(model.clone()));
            }
            first_available_model_in_profiles(&store.profiles)
        }
        DefaultModelModeDto::Manual => {
            if let Some(target) = &store.default_model
                && profile_has_model(&store.profiles, &target.profile_id, &target.model)
            {
                return (Some(target.profile_id.clone()), Some(target.model.clone()));
            }
            (None, None)
        }
    }
}

/// 将 `resolve_default_model` 的结果套用至 `store.active_profile_id` / `store.active_model`，
/// 返回是否发生了状态变化（用于决定是否需要落盘）。
pub fn apply_default_model_to_store(store: &mut ProviderStoreConfig) -> bool {
    let (next_profile_id, next_model) = resolve_default_model(store);
    if store.active_profile_id == next_profile_id && store.active_model == next_model {
        return false;
    }
    store.active_profile_id = next_profile_id;
    store.active_model = next_model;
    true
}

/// 在编辑、刷新或删除服务商导致 `profiles` 变更后收敛引用并维护活跃槽位（T-147 第 7 节）：
/// 1. 先以最新 `profiles` 收敛 `favorite_models` 与 `recent_models`；
/// 2. 若 `manual` 绑定目标已消失，置 `default_model = None`（保持 `manual`）并清空活跃模型；
/// 3. 保留仍然有效的活跃模型（不抢切）；
/// 4. 若当前无有效活跃模型：
///    - `manual` 模式按 `resolve_default_model` 回填：若 `default_model` 仍有效则恢复为指定默认模型，已失效为 `None` 时保持 `(None, None)` 不静默跳选；
///    - `recent` 模式按 `recent_models[0]` -> 优先同配置/刚更新配置首个模型 -> 任意可用首模型回退，全空时置 `(None, None)`。
pub fn reconcile_store_after_profiles_change(
    store: &mut ProviderStoreConfig,
    touched_profile_id: Option<&str>,
) {
    store.favorite_models = converge_model_refs(&store.profiles, &store.favorite_models, None);
    store.recent_models = converge_model_refs(
        &store.profiles,
        &store.recent_models,
        Some(MAX_RECENT_MODELS),
    );

    if store.default_model_mode == DefaultModelModeDto::Manual
        && let Some(target) = &store.default_model
        && !profile_has_model(&store.profiles, &target.profile_id, &target.model)
    {
        store.default_model = None;
        store.active_profile_id = None;
        store.active_model = None;
        return;
    }

    let active_still_valid = match (&store.active_profile_id, &store.active_model) {
        (Some(pid), Some(model)) => profile_has_model(&store.profiles, pid, model),
        _ => false,
    };
    if active_still_valid {
        return;
    }

    if store.default_model_mode == DefaultModelModeDto::Manual {
        let (next_profile, next_model) = resolve_default_model(store);
        store.active_profile_id = next_profile;
        store.active_model = next_model;
        return;
    }

    // recent 模式：先取已收敛 recent_models[0]。
    if let Some(head) = store.recent_models.first() {
        store.active_profile_id = Some(head.profile_id.clone());
        store.active_model = Some(head.model.clone());
        return;
    }

    // 优先留在原活跃配置（若仍存在且有可用模型），其次使用本次保存/刷新的配置（首次补齐）。
    let previous_active_id = store.active_profile_id.clone();
    for preferred_id in [previous_active_id.as_deref(), touched_profile_id]
        .into_iter()
        .flatten()
    {
        let picked = store.find_profile(preferred_id).and_then(|profile| {
            profile
                .first_available_model()
                .map(|m| (profile.id.clone(), m.to_owned()))
        });
        if let Some((pid, model)) = picked {
            store.active_profile_id = Some(pid);
            store.active_model = Some(model);
            return;
        }
    }

    let (fallback_profile, fallback_model) = first_available_model_in_profiles(&store.profiles);
    store.active_profile_id = fallback_profile;
    store.active_model = fallback_model;
}

#[cfg(test)]
#[path = "tests/default_model.rs"]
mod tests;
