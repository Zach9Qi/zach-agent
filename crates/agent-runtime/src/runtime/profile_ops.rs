//! 多 Provider 连接配置维护、通用运行偏好与持久化安全策略写盘操作。

use agent_core::{SecretString, UNIVERSAL_REASONING_EFFORTS, ignore_cleanup_err};

use crate::dto::{
    DeleteProviderProfileInput, IpcError, ModelRefDto, PlatformDto, ProviderPresetIdDto,
    ReasoningEffortDto, RevokeWorkspaceTrustInput, RuntimeStatusDto, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SecurityPolicyDto, SetActiveModelInput, SetCompactionSettingsInput,
    SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput, to_ipc_error,
};
use crate::model_overrides::validate_model_override_dtos;
use crate::policy_config::{
    PersistentPolicyConfig, validate_persistent_policy_config, validate_protected_paths,
};
use crate::provider_config::{
    CustomConnectionConfig, ModelRefConfig, ProviderProfileConfig, ProviderStoreConfig,
    extract_normalized_origin, profile_credential_key, record_recent_model,
    validate_max_output_tokens_for_protocol, validate_model, validate_model_list,
    validate_profile_id, validate_profile_name, validate_provider_store_config,
};
use crate::provider_presets::{list_provider_preset_dtos, resolve_connection_spec};
use crate::settings_config::{
    AppSettingsConfig, validate_app_settings_config, validate_auto_compact_threshold_percent,
    validate_max_steps, validate_universal_reasoning_effort,
};

use super::ChatRuntime;

/// 校验对已存在 Profile 的更新安全边界（ADR-0021 第 6 节），在触碰钥匙串与磁盘前执行：
/// 1. 禁止变更 `preset`（改服务商须新建连接配置）；
/// 2. 自定义配置修改归一化源（scheme / host / port）时须传入新 `apiKey` 或 `clearApiKey: true`。
fn validate_profile_update_boundary(
    existing: &ProviderProfileConfig,
    next_profile: &ProviderProfileConfig,
    has_new_api_key: bool,
    clear_api_key: bool,
) -> Result<(), IpcError> {
    if existing.preset != next_profile.preset {
        return Err(IpcError::invalid_input(
            "已有连接配置不允许变更服务商预设，请新建连接配置",
        ));
    }
    if existing.preset == ProviderPresetIdDto::Custom {
        let existing_url = existing
            .custom
            .as_ref()
            .map(|c| c.base_url.as_str())
            .ok_or_else(|| IpcError::internal_error("已存自定义连接缺少 custom 配置"))?;
        let next_url = next_profile
            .custom
            .as_ref()
            .map(|c| c.base_url.as_str())
            .ok_or_else(|| {
                IpcError::invalid_input("preset 为 custom 时必须提供 custom 连接配置")
            })?;
        let existing_origin = extract_normalized_origin(existing_url)?;
        let next_origin = extract_normalized_origin(next_url)?;
        if existing_origin != next_origin && !has_new_api_key && !clear_api_key {
            return Err(IpcError::invalid_input(
                "自定义连接修改协议、主机或端口后须重新输入 API 密钥或显式清除既有密钥，不允许跨源复用已存密钥",
            ));
        }
    }
    Ok(())
}

impl ChatRuntime {
    pub(super) async fn build_runtime_status_dto(
        &self,
        providers: &ProviderStoreConfig,
        settings: &AppSettingsConfig,
    ) -> RuntimeStatusDto {
        let mut profiles = Vec::with_capacity(providers.profiles.len());
        for profile in &providers.profiles {
            let api_key_configured = matches!(
                self.orchestrator
                    .credentials()
                    .get_secret(&profile.credential_key())
                    .await,
                Ok(Some(secret)) if !secret.expose().trim().is_empty()
            );
            profiles.push(profile.to_dto(api_key_configured));
        }
        RuntimeStatusDto {
            platform: PlatformDto::current(),
            active_profile_id: providers.active_profile_id.clone(),
            active_model: providers.active_model.clone(),
            reasoning_effort: settings.reasoning_effort,
            supported_reasoning_efforts: UNIVERSAL_REASONING_EFFORTS
                .iter()
                .copied()
                .map(ReasoningEffortDto::from)
                .collect(),
            profiles,
            provider_presets: list_provider_preset_dtos(),
            favorite_models: providers
                .favorite_models
                .iter()
                .map(ModelRefDto::from)
                .collect(),
            recent_models: providers
                .recent_models
                .iter()
                .map(ModelRefDto::from)
                .collect(),
            max_steps: settings.max_steps,
            auto_compact_enabled: settings.auto_compact_enabled,
            auto_compact_threshold_percent: settings.auto_compact_threshold_percent,
            attachment_retention_days: settings.attachment_retention_days,
        }
    }

    /// 在调用方已持有 `providers_write_lock` 的前提下，将已校验服务商配置原子落盘、刷新内存快照并返回状态摘要。
    pub(super) async fn persist_provider_store(
        &self,
        write_guard: &tokio::sync::MutexGuard<'_, ()>,
        validated_store: ProviderStoreConfig,
    ) -> Result<RuntimeStatusDto, IpcError> {
        self.config
            .persist_providers(write_guard, validated_store.clone())
            .await?;

        let settings = self.config.settings_snapshot();
        Ok(self
            .build_runtime_status_dto(&validated_store, &settings)
            .await)
    }

    /// 读取当前宿主机平台、多 Profile 非敏感连接配置、官方服务商预设、通用运行偏好及各配置凭据状态（绝不含密钥明文）。
    pub async fn get_runtime_status(&self) -> RuntimeStatusDto {
        let providers = self.config.providers_snapshot();
        let settings = self.config.settings_snapshot();
        self.build_runtime_status_dto(&providers, &settings).await
    }

    /// 新增或更新单条连接配置与可选钥匙串凭据变更（契约见 ADR-0013 第 2、4 节与 ADR-0021 第 4～6 节）。
    ///
    /// 全部字段、更新安全边界与跨字段一致性校验完成后才触碰钥匙串或磁盘，非法输入绝不产生副作用。
    pub async fn save_provider_profile(
        &self,
        input: SaveProviderProfileInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let id = validate_profile_id(&input.id)?;
        let name = validate_profile_name(&input.name)?;
        let raw_custom = input.custom.as_ref().map(CustomConnectionConfig::from);
        let (resolved, custom) = resolve_connection_spec(input.preset, raw_custom.as_ref())?;
        let max_output_tokens =
            validate_max_output_tokens_for_protocol(resolved.protocol, input.max_output_tokens)?;
        let synced_models = validate_model_list(&input.synced_models)?;
        let custom_models = validate_model_list(&input.custom_models)?;
        let model_overrides = validate_model_override_dtos(&input.model_overrides)?;

        let next_profile = ProviderProfileConfig {
            id: id.clone(),
            name,
            preset: input.preset,
            custom,
            max_output_tokens,
            synced_models,
            custom_models,
            model_overrides,
        };

        let preferred_model = match input.preferred_model {
            Some(raw) => {
                let normalized = validate_model(&raw)?;
                if !next_profile.contains_model(&normalized) {
                    return Err(IpcError::invalid_input(format!(
                        "首选模型 `{normalized}` 不属于本次配置的可用模型列表"
                    )));
                }
                Some(normalized)
            }
            None => None,
        };

        let secret_to_save = match input.api_key {
            Some(secret) => {
                let raw = secret.expose();
                if raw.chars().any(char::is_control) {
                    return Err(IpcError::invalid_input("API Key 不能包含控制字符"));
                }
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(IpcError::invalid_input("API Key 不能为空或纯空白"));
                }
                if input.clear_api_key {
                    return Err(IpcError::invalid_input(
                        "不能同时传入 apiKey 与 clearApiKey: true",
                    ));
                }
                Some(SecretString::new(trimmed))
            }
            None => None,
        };

        let write_guard = self.config.lock_providers_write().await;

        let mut next_store = self.config.providers_snapshot();
        let editing_same_active = next_store.active_profile_id.as_deref() == Some(id.as_str());
        let should_recompute_active = input.activate == Some(true)
            || next_store.active_profile_id.is_none()
            || editing_same_active;

        let is_new_profile =
            if let Some(existing) = next_store.profiles.iter_mut().find(|p| p.id == id) {
                validate_profile_update_boundary(
                    existing,
                    &next_profile,
                    secret_to_save.is_some(),
                    input.clear_api_key,
                )?;
                *existing = next_profile.clone();
                false
            } else {
                next_store.profiles.push(next_profile.clone());
                true
            };

        if should_recompute_active {
            let resolved_model = preferred_model
                .or_else(|| {
                    if editing_same_active {
                        next_store
                            .active_model
                            .as_deref()
                            .filter(|m| next_profile.contains_model(m))
                            .map(str::to_owned)
                    } else {
                        None
                    }
                })
                .or_else(|| next_profile.first_available_model().map(str::to_owned));
            next_store.active_profile_id = Some(id.clone());
            next_store.active_model = resolved_model;
        }

        let validated_store = validate_provider_store_config(&next_store)?;
        let credential_key = next_profile.credential_key();

        if let Some(secret) = secret_to_save {
            self.orchestrator
                .credentials()
                .set_secret(&credential_key, secret)
                .await
                .map_err(|err| to_ipc_error(&err))?;
        } else if input.clear_api_key || is_new_profile {
            // 新建且未传 apiKey 时先幂等清掉同名旧钥匙串条目，阻断静默继承旧密钥（ADR-0021 第 1 节）。
            self.orchestrator
                .credentials()
                .delete_secret(&credential_key)
                .await
                .map_err(|err| to_ipc_error(&err))?;
        }

        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    /// 删除指定连接配置并清理对应钥匙串凭据（先检存在性再删钥匙串，失败不改盘）。
    pub async fn delete_provider_profile(
        &self,
        input: DeleteProviderProfileInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let profile_id = validate_profile_id(&input.profile_id)?;
        let write_guard = self.config.lock_providers_write().await;

        let mut next_store = self.config.providers_snapshot();
        let Some(pos) = next_store.profiles.iter().position(|p| p.id == profile_id) else {
            return Err(IpcError::invalid_input(format!(
                "连接配置 `{profile_id}` 不存在"
            )));
        };

        next_store.profiles.remove(pos);
        if next_store.active_profile_id.as_deref() == Some(profile_id.as_str()) {
            if let Some(candidate) = next_store
                .profiles
                .iter()
                .find(|p| p.first_available_model().is_some())
            {
                next_store.active_profile_id = Some(candidate.id.clone());
                next_store.active_model = candidate.first_available_model().map(str::to_owned);
            } else if let Some(first) = next_store.profiles.first() {
                next_store.active_profile_id = Some(first.id.clone());
                next_store.active_model = None;
            } else {
                next_store.active_profile_id = None;
                next_store.active_model = None;
            }
        }

        let validated_store = validate_provider_store_config(&next_store)?;

        // 先删除系统钥匙串条目；钥匙串失败时返回 CREDENTIAL_ERROR 且绝不修改磁盘与内存状态。
        self.orchestrator
            .credentials()
            .delete_secret(&profile_credential_key(&profile_id))
            .await
            .map_err(|err| to_ipc_error(&err))?;

        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    /// 切换全局激活的连接配置与模型（须属于目标配置 `syncedModels ∪ customModels`）。
    pub async fn set_active_model(
        &self,
        input: SetActiveModelInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let profile_id = validate_profile_id(&input.profile_id)?;
        let model = validate_model(&input.model)?;
        let write_guard = self.config.lock_providers_write().await;

        let mut next_store = self.config.providers_snapshot();
        let Some(profile) = next_store.find_profile(&profile_id) else {
            return Err(IpcError::invalid_input(format!(
                "连接配置 `{profile_id}` 不存在"
            )));
        };
        if !profile.contains_model(&model) {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 不属于连接配置 `{profile_id}` 的可用模型列表"
            )));
        }

        next_store.active_profile_id = Some(profile_id);
        next_store.active_model = Some(model);
        let validated_store = validate_provider_store_config(&next_store)?;

        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    /// 在实际发起会话轮次后，将 `(profile_id, model)` 置顶记入 `recent_models`（上限 10 个，按最久未用淘汰）。
    ///
    /// 若该模型已位于队首则跳过写盘；若并发修改已移除该配置或模型则直接忽略，避免写入悬空引用。
    pub(super) async fn record_used_model(&self, profile_id: &str, model: &str) {
        let write_guard = self.config.lock_providers_write().await;
        let mut next_store = self.config.providers_snapshot();
        let still_valid = next_store
            .find_profile(profile_id)
            .is_some_and(|p| p.contains_model(model));
        if !still_valid {
            return;
        }
        if next_store
            .recent_models
            .first()
            .is_some_and(|head| head.profile_id == profile_id && head.model == model)
        {
            return;
        }
        record_recent_model(
            &mut next_store.recent_models,
            profile_id.to_owned(),
            model.to_owned(),
        );
        if let Ok(validated_store) = validate_provider_store_config(&next_store) {
            ignore_cleanup_err(
                self.persist_provider_store(&write_guard, validated_store)
                    .await,
            );
        }
    }

    /// 收藏或取消收藏指定连接配置下的可用模型（原子写 `providers.json`）。
    pub async fn set_model_favorite(
        &self,
        input: SetModelFavoriteInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let profile_id = validate_profile_id(&input.profile_id)?;
        let model = validate_model(&input.model)?;
        let write_guard = self.config.lock_providers_write().await;

        let mut next_store = self.config.providers_snapshot();
        let Some(profile) = next_store.find_profile(&profile_id) else {
            return Err(IpcError::invalid_input(format!(
                "连接配置 `{profile_id}` 不存在"
            )));
        };
        if !profile.contains_model(&model) {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 不属于连接配置 `{profile_id}` 的可用模型列表"
            )));
        }

        if input.favorite {
            let exists = next_store
                .favorite_models
                .iter()
                .any(|item| item.profile_id == profile_id && item.model == model);
            if !exists {
                next_store
                    .favorite_models
                    .push(ModelRefConfig { profile_id, model });
            }
        } else {
            next_store
                .favorite_models
                .retain(|item| !(item.profile_id == profile_id && item.model == model));
        }

        let validated_store = validate_provider_store_config(&next_store)?;
        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    pub(super) async fn update_settings_and_status(
        &self,
        mutate: impl FnOnce(&mut AppSettingsConfig),
    ) -> Result<RuntimeStatusDto, IpcError> {
        let write_guard = self.config.lock_settings_write().await;

        let mut next_settings = self.config.settings_snapshot();
        mutate(&mut next_settings);
        let validated = validate_app_settings_config(&next_settings)?;

        self.config
            .persist_settings(&write_guard, validated.clone())
            .await?;
        drop(write_guard);

        let providers = self.config.providers_snapshot();
        Ok(self.build_runtime_status_dto(&providers, &validated).await)
    }

    /// 设置或关闭全局思考推理强度（只写 `settings.json`，`None` 关闭思考开关，非空取跨协议通用档位）。
    pub async fn set_reasoning_effort(
        &self,
        input: SetReasoningEffortInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let effort = validate_universal_reasoning_effort(input.effort)?;
        self.update_settings_and_status(|settings| settings.reasoning_effort = effort)
            .await
    }

    /// 设置或清除全局单轮最大执行步数（只写 `settings.json`，`None` 不设上限，非空须在 `1..=1000`，ADR-0021 第 1 节）。
    pub async fn set_max_steps(
        &self,
        input: SetMaxStepsInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let max_steps = validate_max_steps(input.max_steps)?;
        self.update_settings_and_status(|settings| settings.max_steps = max_steps)
            .await
    }

    /// 设置全局上下文自动压缩开关与触发阈值百分比（只写 `settings.json`，阈值须在 `50..=85`，ADR-0025 第 5 节）。
    pub async fn set_compaction_settings(
        &self,
        input: SetCompactionSettingsInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let threshold =
            validate_auto_compact_threshold_percent(input.auto_compact_threshold_percent)?;
        self.update_settings_and_status(|settings| {
            settings.auto_compact_enabled = input.auto_compact_enabled;
            settings.auto_compact_threshold_percent = threshold;
        })
        .await
    }

    /// 读取当前持久化安全策略配置快照（含只读默认禁用路径基线与强制开启的高危基线状态）。
    #[must_use]
    pub fn get_security_policy(&self) -> SecurityPolicyDto {
        self.config.policy_snapshot().to_dto()
    }

    /// 校验并原子保存持久化安全策略（`policy.json`）：仅更新 `defaultMode` 与 `protectedPaths`，
    /// 在持有 `policy_write_lock` 后读取最新 `workspaceTrust` 合并写盘，避免覆盖并发审批信任写入；
    /// 保存成功后立即清空全部会话内存信任缓存。
    pub async fn save_security_policy(
        &self,
        input: SaveSecurityPolicyInput,
    ) -> Result<SecurityPolicyDto, IpcError> {
        let protected_paths = validate_protected_paths(&input.protected_paths)?;
        let write_guard = self.config.lock_policy_write().await;
        let latest = self.config.policy_snapshot();
        let mut candidate = PersistentPolicyConfig {
            default_mode: input.default_mode,
            protected_paths,
            workspace_trust: latest.workspace_trust,
        };
        candidate.prune_forbidden_extra_dirs();
        let validated = validate_persistent_policy_config(&candidate)?;
        self.config
            .persist_policy(&write_guard, validated.clone())
            .await?;
        self.approvals.clear_all();
        drop(write_guard);

        Ok(validated.to_dto())
    }

    /// 单向收缩或清空指定工作区的持久化信任条目（`policy.json`）。
    pub async fn revoke_workspace_trust(
        &self,
        input: RevokeWorkspaceTrustInput,
    ) -> Result<SecurityPolicyDto, IpcError> {
        let write_guard = self.config.lock_policy_write().await;
        let mut next_policy = self.config.policy_snapshot();
        let changed = next_policy.revoke_workspace_trust(&input.workspace_key, &input.target)?;
        if changed {
            let validated = validate_persistent_policy_config(&next_policy)?;
            self.config
                .persist_policy(&write_guard, validated.clone())
                .await?;
            drop(write_guard);
            return Ok(validated.to_dto());
        }
        drop(write_guard);
        Ok(next_policy.to_dto())
    }
}
