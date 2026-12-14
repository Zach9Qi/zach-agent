//! 默认模型策略、持久化默认思考等级、内存运行态思考等级与新建对话重置操作（T-147）。

use crate::default_model::{apply_default_model_to_store, resolve_default_model};
use crate::dto::{
    DefaultModelModeDto, IpcError, RuntimeStatusDto, SetDefaultModelPolicyInput,
    SetDefaultReasoningEffortInput, SetReasoningEffortInput,
};
use crate::provider_config::{
    ModelRefConfig, validate_model, validate_profile_id, validate_provider_store_config,
};
use crate::settings_config::validate_universal_reasoning_effort;

use super::ChatRuntime;

impl ChatRuntime {
    /// 设置或关闭当前运行态思考推理强度（仅更新内存态，不写 `settings.json`，不影响默认思考等级）。
    pub async fn set_reasoning_effort(
        &self,
        input: SetReasoningEffortInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let effort = validate_universal_reasoning_effort(input.effort)?;
        self.config.set_runtime_reasoning_effort(effort);
        Ok(self.get_runtime_status().await)
    }

    /// 设置持久化默认思考推理强度（只写 `settings.json`，不跨写 `providers.json`，不强改进行中会话的当前思考等级）。
    pub async fn set_default_reasoning_effort(
        &self,
        input: SetDefaultReasoningEffortInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let effort = validate_universal_reasoning_effort(input.effort)?;
        self.update_settings_and_status(|settings| settings.default_reasoning_effort = effort)
            .await
    }

    /// 设置持久化默认模型策略（只写 `providers.json`）：
    /// - `manual` 必须附带存在于当前 `profiles` 的有效 `defaultModel`；
    /// - `recent` 禁止附带 `defaultModel`；
    /// - 若当前 `activeProfileId` 或 `activeModel` 为空且新策略可解析出有效模型，顺带补齐活跃模型。
    pub async fn set_default_model_policy(
        &self,
        input: SetDefaultModelPolicyInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let write_guard = self.config.lock_providers_write().await;
        let mut next_store = self.config.providers_snapshot();

        match input.mode {
            DefaultModelModeDto::Recent => {
                if input.default_model.is_some() {
                    return Err(IpcError::invalid_input(
                        "最近使用模式下不得指定 defaultModel",
                    ));
                }
                next_store.default_model_mode = DefaultModelModeDto::Recent;
                next_store.default_model = None;
            }
            DefaultModelModeDto::Manual => {
                let Some(raw_ref) = input.default_model else {
                    return Err(IpcError::invalid_input(
                        "手工指定默认模型时必须提供有效的 defaultModel",
                    ));
                };
                let profile_id = validate_profile_id(&raw_ref.profile_id)?;
                let model = validate_model(&raw_ref.model)?;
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
                next_store.default_model_mode = DefaultModelModeDto::Manual;
                next_store.default_model = Some(ModelRefConfig { profile_id, model });
            }
        }

        if next_store.active_profile_id.is_none() || next_store.active_model.is_none() {
            let (resolved_profile, resolved_model) = resolve_default_model(&next_store);
            if resolved_profile.is_some() && resolved_model.is_some() {
                next_store.active_profile_id = resolved_profile;
                next_store.active_model = resolved_model;
            }
        }

        let validated_store = validate_provider_store_config(&next_store)?;
        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    /// 按当前默认策略重设对话默认模型与内存运行态思考等级（新建对话 / 空草稿态同步调用）。
    ///
    /// 仅当 `providers.json` 的活跃模型槽位实际发生变化时才执行写盘，避免无变更时产生磁盘副作用。
    pub async fn apply_chat_defaults(&self) -> Result<RuntimeStatusDto, IpcError> {
        let write_guard = self.config.lock_providers_write().await;
        let mut next_store = self.config.providers_snapshot();
        let providers_changed = apply_default_model_to_store(&mut next_store);
        let final_store = if providers_changed {
            let validated = validate_provider_store_config(&next_store)?;
            self.config
                .persist_providers(&write_guard, validated.clone())
                .await?;
            validated
        } else {
            next_store
        };
        drop(write_guard);

        let settings = self.config.settings_snapshot();
        self.config
            .set_runtime_reasoning_effort(settings.default_reasoning_effort);
        Ok(self.build_runtime_status_dto(&final_store, &settings).await)
    }
}
